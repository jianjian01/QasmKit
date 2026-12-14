//! Independent trajectories with ordered, bounded result collection.
use crate::{
    Amplitude, ExecutionPlan, ResourceEstimate, RunOptions, SimError, State,
    draw::next_event,
    program::{Instruction, Program},
};
use std::{
    ops::Range,
    sync::mpsc::{Receiver, SyncSender, sync_channel},
    thread,
};

struct Worker {
    submit: SyncSender<(Range<u64>, Vec<u64>)>,
    receive: Receiver<Result<Vec<u64>, SimError>>,
    buffer: Vec<u64>,
    count: usize,
}

fn batch(e: &ResourceEstimate, threads: usize) -> u64 {
    // Keep each buffer within 64 KiB unless a single record is larger.
    (e.shots / threads as u64)
        .min(256)
        .min((65536 / e.classical_bytes.max(1)).max(1))
}

#[derive(Clone, Copy)]
pub(crate) struct SnapshotCost {
    pub repeated: u128,
    pub setup: u128,
    pub init: u128,
}

// Compare the uncached and cached schedules under the same memory ceiling.
// Snapshot construction is serial. Restoring it replaces the per-shot clear,
// but each participating trajectory must still allocate a fresh zero state.
pub(crate) fn configure(
    e: &mut ResourceEstimate,
    total: u128,
    snapshot: Option<SnapshotCost>,
    cap: usize,
) -> Result<(), SimError> {
    let available = u128::from(e.limits.max_bytes.saturating_sub(e.peak_bytes));
    let limit = u128::from(e.limits.max_execution_work);
    let mut best = (total, total);
    let cap = (cap as u128)
        .min(u128::from(e.shots))
        .min(total / 65536)
        .max(1);
    for threads in (1..=cap as usize).rev() {
        let per_worker = u128::from(e.state_bytes)
            + size_of::<Worker>() as u128
            + u128::from(e.classical_bytes) * u128::from(batch(e, threads));
        let bytes = per_worker * (threads - 1) as u128;
        if bytes > available {
            continue;
        }
        let count = threads as u128;
        let mut consider = |cost: u128, serial: u128, prefix: u64| {
            let time = serial + (cost - serial).div_ceil(count);
            // Prefer a feasible schedule, then shorter estimated time. If none
            // fit, report the minimum required work for ResourceEstimate::check.
            let rank = |(work, time): (u128, u128)| {
                if work > limit {
                    (true, work)
                } else {
                    (false, time)
                }
            };
            if rank((cost, time)) < rank(best) {
                best = (cost, time);
                e.threads = threads;
                e.worker_bytes = bytes as u64;
                e.prefix_bytes = prefix;
            }
        };
        consider(total, 0, 0);
        if let Some(SnapshotCost {
            repeated,
            setup,
            init,
        }) = snapshot
            && bytes + u128::from(e.state_bytes) <= available
        {
            let cost = repeated.saturating_add(setup + init * count);
            if cost < total && (threads == 1 || cost >= count * 65536) {
                consider(cost, setup, e.state_bytes);
            }
        }
    }
    e.peak_bytes += e.worker_bytes + e.prefix_bytes;
    e.execution_work = best.0.try_into().map_err(|_| SimError::Overflow)?;
    Ok(())
}

// Before any measurement classical memory is all zero. Follow the same
// forward jumps for estimation and execution, without advancing Philox.
pub(crate) fn prefix(program: &Program, mut gate: impl FnMut(usize)) -> usize {
    let mut pc = 0;
    while let Some(&instruction) = program.code.get(pc) {
        match instruction {
            Instruction::Gate(i) => gate(i),
            Instruction::Branch {
                condition,
                otherwise,
            } if !program.conditions[condition].matches_zero() => {
                pc = otherwise;
                continue;
            }
            Instruction::Jump(dest) => {
                pc = dest;
                continue;
            }
            Instruction::Branch { .. } => (),
            Instruction::Reset(_) | Instruction::Measure { .. } => break,
        }
        pc += 1;
    }
    pc
}

pub(crate) trait Engine: Send + Sync {
    fn restore(&mut self, source: &Self);
    fn clear(&mut self);
    fn gate(&mut self, index: usize);
    fn measure(&mut self, q: usize, threshold: f64) -> Result<bool, SimError>;
    fn reset(&mut self, q: usize, threshold: f64) -> Result<(), SimError>;
    fn finish(&self) -> Result<(), SimError>;
}

struct Dense<'a, A: Amplitude> {
    state: State<A>,
    gates: &'a [crate::kernel::Kernel],
}
impl<A: Amplitude> Engine for Dense<'_, A> {
    fn restore(&mut self, source: &Self) {
        self.state.data.copy_from_slice(&source.state.data);
        self.state.executed = source.state.executed;
    }
    fn clear(&mut self) {
        self.state.clear();
    }
    fn gate(&mut self, index: usize) {
        self.state.execute(&self.gates[index]);
    }
    fn measure(&mut self, q: usize, threshold: f64) -> Result<bool, SimError> {
        self.state.measure(q, threshold)
    }
    fn reset(&mut self, q: usize, threshold: f64) -> Result<(), SimError> {
        self.state.reset(q, threshold)
    }
    fn finish(&self) -> Result<(), SimError> {
        self.state.check_norm(self.state.executed)
    }
}

struct Trajectory<'a, E> {
    program: &'a Program,
    seed: u64,
    state: E,
    fresh: bool,
    snapshot: Option<&'a (E, usize)>,
}
impl<E: Engine> Trajectory<'_, E> {
    fn shot(&mut self, shot: u64, words: &mut [u64]) -> Result<(), SimError> {
        let mut pc = 0;
        if let Some((snapshot, start)) = self.snapshot {
            self.state.restore(snapshot);
            pc = *start;
        } else if !self.fresh {
            self.state.clear();
        }
        self.fresh = false;
        words.fill(0);
        let mut event = 0;
        while let Some(&instruction) = self.program.code.get(pc) {
            pc += 1;
            match instruction {
                Instruction::Gate(i) => self.state.gate(i),
                Instruction::Measure { qubit, target } => {
                    let value = self
                        .state
                        .measure(qubit, next_event(self.seed, shot, &mut event)?)?;
                    if let Some(bit) = target {
                        let mask = 1u64 << (bit % 64);
                        let word = &mut words[bit / 64];
                        *word = (*word & !mask) | (u64::from(value) << (bit % 64));
                    }
                }
                Instruction::Reset(q) => self
                    .state
                    .reset(q, next_event(self.seed, shot, &mut event)?)?,
                Instruction::Branch {
                    condition,
                    otherwise,
                } => {
                    if !self.program.conditions[condition].matches(words) {
                        pc = otherwise;
                    }
                }
                Instruction::Jump(dest) => pc = dest,
            }
        }
        self.state.finish()
    }
}

pub(crate) fn run<A: Amplitude>(
    plan: &ExecutionPlan,
    run: &RunOptions,
    estimate: ResourceEstimate,
    words: &mut [u64],
    record: impl FnMut(&[u64]) -> Result<(), SimError>,
) -> Result<usize, SimError> {
    if let Some(gates) = &plan.stabilizer {
        return run_engine(plan, run, estimate, words, record, || {
            Ok(crate::stabilizer::Stabilizer {
                state: crate::tableau::Tableau::new(plan.execution_width())?,
                gates,
            })
        });
    }
    run_engine(plan, run, estimate, words, record, || {
        Ok(Dense {
            state: State::<A>::allocate_zero(plan.execution_width(), estimate.limits)?,
            gates: &plan.gates,
        })
    })
}

fn run_engine<E: Engine>(
    plan: &ExecutionPlan,
    run: &RunOptions,
    estimate: ResourceEstimate,
    words: &mut [u64],
    mut record: impl FnMut(&[u64]) -> Result<(), SimError>,
    make: impl Fn() -> Result<E, SimError>,
) -> Result<usize, SimError> {
    let program = plan
        .dynamic
        .as_ref()
        .ok_or(SimError::Invalid("missing trajectory program"))?;
    let snapshot = if estimate.prefix_bytes != 0 {
        let mut state = make()?;
        let start = prefix(program, |i| state.gate(i));
        Some((state, start))
    } else {
        None
    };
    let new_trajectory = || -> Result<_, SimError> {
        Ok(Trajectory {
            program,
            seed: run.seed,
            state: make()?,
            fresh: true,
            snapshot: snapshot.as_ref(),
        })
    };
    let mut main = new_trajectory()?;
    if estimate.threads == 1 {
        for shot in 0..run.shots {
            main.shot(shot, words)?;
            record(words)?;
        }
        return Ok(1);
    }
    let width = words.len();
    let size = batch(&estimate, estimate.threads);
    let length = width.checked_mul(size as usize).ok_or(SimError::Overflow)?;
    thread::scope(|scope| {
        // Both endpoints drop before scope joins on every early return,
        // releasing workers waiting to receive work or return a result.
        let mut workers = Vec::new();
        workers.try_reserve_exact(estimate.threads - 1)?;
        for _ in 1..estimate.threads {
            let mut trajectory = new_trajectory()?;
            let mut buffer = Vec::new();
            buffer.try_reserve_exact(length)?;
            buffer.resize(length, 0);
            let (submit, tasks) = sync_channel::<(Range<u64>, Vec<u64>)>(0);
            let (results, receive) = sync_channel(0);
            if thread::Builder::new()
                .stack_size(256 << 10)
                .spawn_scoped(scope, move || {
                    while let Ok((shots, mut buffer)) = tasks.recv() {
                        let result = shots.enumerate().try_for_each(|(i, shot)| {
                            trajectory.shot(shot, &mut buffer[i * width..(i + 1) * width])
                        });
                        if results.send(result.map(|()| buffer)).is_err() {
                            break;
                        }
                    }
                })
                .is_err()
            {
                // The existing workers and caller can finish all remaining batches.
                break;
            }
            workers.push(Worker {
                submit,
                receive,
                buffer,
                count: 0,
            });
        }
        let mut batches = (0..run.shots)
            .step_by(size as usize)
            .map(|start| start..start.saturating_add(size).min(run.shots));
        while let Some(local) = batches.next() {
            let mut active = 0;
            for (worker, shots) in workers.iter_mut().zip(&mut batches) {
                worker.count = (shots.end - shots.start) as usize;
                worker
                    .submit
                    .send((shots, std::mem::take(&mut worker.buffer)))
                    .map_err(|_| SimError::Invalid("trajectory worker stopped"))?;
                active += 1;
            }
            for shot in local {
                main.shot(shot, words)?;
                record(words)?;
            }
            for worker in &mut workers[..active] {
                worker.buffer = worker
                    .receive
                    .recv()
                    .map_err(|_| SimError::Invalid("trajectory worker stopped"))??;
                // Count shots explicitly since a record can have zero words.
                for i in 0..worker.count {
                    record(&worker.buffer[i * width..(i + 1) * width])?;
                }
            }
        }
        Ok(workers.len() + 1)
    })
}

#[cfg(all(test, not(target_family = "wasm")))]
mod tests {
    use super::*;
    use crate::{Complex, OutputKind, Simulator};
    use qasmkit_common::Span;
    use qasmkit_ir::IrBuilder;

    #[test]
    fn snapshot_cost_uses_only_scheduled_threads() {
        let base = ResourceEstimate {
            state_bytes: 4096,
            peak_bytes: 4096,
            shots: 100,
            threads: 1,
            ..Default::default()
        };
        let short = Some(SnapshotCost {
            repeated: 20_000,
            setup: 1024,
            init: 256,
        });
        for cap in [1, 64] {
            let mut e = base;
            configure(&mut e, 22_000, short, cap).unwrap();
            assert_eq!(
                (e.threads, e.prefix_bytes, e.execution_work),
                (1, 4096, 21_280)
            );
        }

        let snapshot = Some(SnapshotCost {
            repeated: 160_000,
            setup: 1024,
            init: 256,
        });
        let mut e = base;
        configure(&mut e, 190_000, snapshot, 64).unwrap();
        assert_eq!(
            (e.threads, e.prefix_bytes, e.execution_work),
            (2, 4096, 161_536)
        );

        // When only one additional state fits, keep the faster parallel
        // schedule unless the work ceiling requires a serial snapshot.
        let mut tight = base;
        tight.limits.max_threads = 64;
        tight.limits.max_bytes = base.peak_bytes + e.worker_bytes;
        let mut parallel = tight;
        configure(&mut parallel, 190_000, snapshot, 64).unwrap();
        assert_eq!((parallel.threads, parallel.prefix_bytes), (2, 0));
        assert_eq!(parallel.peak_bytes, tight.limits.max_bytes);
        parallel.check().unwrap();
        tight.limits.max_execution_work = 161_280;
        configure(&mut tight, 190_000, snapshot, 64).unwrap();
        assert_eq!(
            (tight.threads, tight.prefix_bytes, tight.worker_bytes),
            (1, 4096, 0)
        );
        assert_eq!(tight.execution_work, 161_280);
        tight.check().unwrap();
    }

    #[test]
    fn empty_records_and_early_failure_release_workers() {
        let mut builder = IrBuilder::new();
        let reg = builder.add_qreg("q", 1, Span::DUMMY).unwrap();
        let q = builder.qubit(reg, 0, Span::DUMMY).unwrap();
        builder
            .entry()
            .gate(
                qasmkit_ir::GateTarget::Standard(qasmkit_ir::StandardGate::X),
                vec![],
                &[q],
                Span::DUMMY,
            )
            .unwrap();
        builder.entry().reset(q, Span::DUMMY).unwrap();
        let ir = builder.build_verified(&Default::default()).unwrap();
        let sim = Simulator::default();
        let plan = sim.compile(&ir, OutputKind::Samples).unwrap();
        let opts = RunOptions {
            shots: 1103,
            ..Default::default()
        };
        let mut estimate = sim.estimate_run_resources(&plan, &opts).unwrap();
        // Exercise the scheduler even when CI only reports a single CPU.
        estimate.threads = 3;
        for fail_at in [1, 257, 1104] {
            let mut seen = 0;
            let result = run::<Complex>(&plan, &opts, estimate, &mut [], |words| {
                assert!(words.is_empty());
                seen += 1;
                if seen == fail_at {
                    Err(SimError::Overflow)
                } else {
                    Ok(())
                }
            });
            assert_eq!(seen, fail_at.min(opts.shots));
            if fail_at <= opts.shots {
                assert!(matches!(result, Err(SimError::Overflow)));
            } else {
                assert!((1..=3).contains(&result.unwrap()));
            }
        }
    }
}
