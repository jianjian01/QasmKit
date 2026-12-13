//! Run with `cargo bench -p qasmkit-sim --bench scaling`.
#![forbid(unsafe_code)]

use qasmkit_common::Span;
use qasmkit_ir::{GateTarget::Standard, IrBuilder, Param, StandardGate::Ry, VerifiedIr};
use qasmkit_sim::{
    CompileOptions, ExecutionPlan, OutputKind, Precision, ResourceLimits, RunOptions, Simulator,
};
use std::hint::black_box;
use std::time::Instant;

const ANGLE: f64 = 0.23;
const ROTATIONS: usize = 8;

fn circuit(width: u32, target: u32, output: OutputKind) -> VerifiedIr {
    let s = Span::DUMMY;
    let mut b = IrBuilder::new();
    let reg = b.add_qreg("q", width, s).unwrap();
    let q = b.qubit(reg, target, s).unwrap();
    for _ in 0..ROTATIONS {
        b.entry()
            .gate(Standard(Ry), vec![Param::Float(ANGLE)], &[q], s)
            .unwrap();
    }
    if output == OutputKind::Samples {
        // Reset forces a trajectory per shot and preserves the recorded bit.
        let c = b.add_bit("c", s).unwrap();
        b.entry().measure_var(q, c, s).unwrap().reset(q, s).unwrap();
    }
    b.build_verified(&Default::default()).unwrap()
}

fn measure(mut execute: impl FnMut()) -> (u128, u128) {
    let mut time = |count| {
        let start = Instant::now();
        for _ in 0..count {
            execute();
        }
        start.elapsed().as_nanos()
    };
    let mut batch = 1;
    while time(batch) < 200_000 && batch < 1024 {
        batch *= 2;
    }
    let mut times: [_; 9] = std::array::from_fn(|_| time(batch) / batch);
    times.sort_unstable();
    let median = times[4];
    let mut deviations = times.map(|t| t.abs_diff(median));
    deviations.sort_unstable();
    (median, deviations[4])
}

fn main() {
    let mut run = RunOptions::default();
    run.shots = 1024;
    run.seed = 42;
    let expected = (ROTATIONS as f64 * ANGLE / 2.0).sin().powi(2);
    println!(
        "CPU {} {} shots={} seed={} timings_ns=median/MAD trials=9 expected_p1={expected}",
        std::env::consts::ARCH,
        std::env::consts::OS,
        run.shots,
        run.seed
    );
    println!(
        "case width target precision limit threads state_B worker_B peak_B abs_p1_error reuse total reuse_speedup"
    );
    for (width, target, output, cache) in [
        (16, 0, OutputKind::Statevector, false),
        (16, 15, OutputKind::Statevector, false),
        (20, 0, OutputKind::Statevector, false),
        (20, 19, OutputKind::Statevector, false),
        (10, 0, OutputKind::Samples, false),
        (10, 0, OutputKind::Samples, true),
    ] {
        let ir = circuit(width, target, output);
        for precision in [Precision::Double, Precision::Single] {
            let mut baseline = None;
            for limit in [1, 4] {
                let mut opts = CompileOptions::default();
                opts.precision = precision;
                opts.cache_prefix = cache;
                let mut limits = ResourceLimits::default();
                limits.max_threads = limit;
                let sim = Simulator::new(opts, limits);
                let compile = || sim.compile(black_box(&ir), output).unwrap();
                let plan = compile();
                let estimate = match output {
                    OutputKind::Samples => sim.estimate_run_resources(&plan, &run),
                    _ => sim.estimate_resources(&plan),
                }
                .unwrap();
                let label =
                    format!("{output:?}(prefix={cache}) {width} {target} {precision:?} {limit}");
                if let Err(err) = estimate.check() {
                    println!(
                        "{label} skipped peak_B={} work={} {err}",
                        estimate.peak_bytes, estimate.execution_work
                    );
                    continue;
                }
                // Keep diagnostic probability extraction outside both timed paths.
                let p1 = if output == OutputKind::Samples {
                    let result = sim.run(&plan, &run).unwrap();
                    assert_eq!(result.metadata.evolutions, run.shots as usize);
                    let ones = result.counts.iter().find(|(bits, _)| bits.words()[0] == 1);
                    ones.map_or(0, |(_, count)| *count) as f64 / run.shots as f64
                } else if precision == Precision::Single {
                    sim.evolve_single(&plan)
                        .unwrap()
                        .probability(1 << target)
                        .unwrap()
                } else {
                    sim.evolve(&plan).unwrap().probability(1 << target).unwrap()
                };
                let execute = |p: &ExecutionPlan| {
                    if output == OutputKind::Samples {
                        black_box(sim.run(p, &run).unwrap());
                    } else if precision == Precision::Single {
                        black_box(sim.evolve_single(p).unwrap());
                    } else {
                        black_box(sim.evolve(p).unwrap());
                    }
                };
                let (r, rd) = measure(|| execute(black_box(&plan)));
                let (t, td) = measure(|| execute(&compile()));
                if limit == 1 {
                    baseline = Some(r);
                }
                let speedup = baseline.map_or(f64::NAN, |base| base as f64 / r as f64);
                println!(
                    "{label} {} {} {} {} {:.3e} {r}/{rd} {t}/{td} {speedup:.2}",
                    estimate.threads,
                    estimate.state_bytes,
                    estimate.worker_bytes,
                    estimate.peak_bytes,
                    (p1 - expected).abs()
                );
            }
        }
    }
}
