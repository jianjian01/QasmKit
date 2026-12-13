//! Run with `cargo bench -p qasmkit-sim --bench optimizations`.
#![forbid(unsafe_code)]

use qasmkit_common::Span;
use qasmkit_ir::{ClbitRef, GateTarget::Standard, IrBuilder, Param, StandardGate::*, VerifiedIr};
use qasmkit_sim::{CompileOptions, ExecutionPlan, OutputKind, RunOptions, Simulator};
use std::hint::black_box;
use std::time::Instant;

#[derive(Clone, Copy, Debug)]
enum Case {
    Rotations,
    Mixed,
    TinyMixed,
    Diagonal,
    TwoQubit,
    ThreeQubit,
    FourQubit,
    Sparse,
    IndependentH,
    BellPairs,
    Connected,
}

use Case::*;

impl Case {
    fn circuit(self) -> (VerifiedIr, OutputKind) {
        let n = if matches!(self, TinyMixed) { 1 } else { 16 };
        let s = Span::DUMMY;
        let mut b = IrBuilder::new();
        let reg = b.add_qreg("q", n, s).unwrap();
        let q: Vec<_> = (0..n).map(|i| b.qubit(reg, i, s).unwrap()).collect();
        let mut gate = |g, angle: Option<f64>, targets: &[usize]| {
            let args = angle.into_iter().map(Param::Float).collect();
            let targets: Vec<_> = targets.iter().map(|&i| q[i]).collect();
            b.entry().gate(Standard(g), args, &targets, s).unwrap();
        };
        let output = match self {
            Rotations | Mixed | TinyMixed | Diagonal | TwoQubit | ThreeQubit | FourQubit => {
                for i in 0..if matches!(self, ThreeQubit | FourQubit) {
                    48
                } else {
                    24
                } {
                    match self {
                        Rotations => gate(Rx, Some(0.23), &[0]),
                        Mixed | TinyMixed if i % 2 == 0 => gate(H, None, &[0]),
                        Mixed | TinyMixed => gate(Ry, Some(0.31), &[0]),
                        Diagonal => gate(Rz, Some(0.17), &[0]),
                        TwoQubit => gate(Rxx, Some(0.29), &[0, 15]),
                        ThreeQubit => gate(Ryy, Some(0.19), &[15, [0, 8][i % 2]]),
                        FourQubit => gate(Rxx, Some(0.21), &[15, [0, 5, 10][i % 3]]),
                        _ => unreachable!(),
                    }
                }
                OutputKind::Statevector
            }
            Sparse | IndependentH | BellPairs | Connected => {
                let active = if matches!(self, Sparse) {
                    vec![0, 5, 10, 15]
                } else {
                    (0..q.len()).collect()
                };
                for &i in &active {
                    match self {
                        BellPairs if i % 2 == 1 => gate(Cx, None, &[i - 1, i]),
                        Connected if i > 0 => gate(Cx, None, &[i - 1, i]),
                        _ => gate(H, None, &[i]),
                    }
                }
                let var = b.add_bit_reg("c", active.len() as u32, s).unwrap();
                for (index, i) in active.into_iter().enumerate() {
                    b.entry()
                        .measure(
                            q[i],
                            Some(ClbitRef {
                                var,
                                index: index as u32,
                            }),
                            s,
                        )
                        .unwrap();
                }
                OutputKind::Samples
            }
        };
        (b.build_verified(&Default::default()).unwrap(), output)
    }

    fn simulator(self, optimized: bool) -> Simulator {
        let mut opts = CompileOptions::default();
        match self {
            Sparse => opts.compress_qubits = optimized,
            IndependentH | BellPairs | Connected => opts.split_components = optimized,
            _ => opts.fusion = optimized,
        }
        Simulator::new(opts, Default::default())
    }
}

// Warm up and calibrate batches for cheap plans. Report median and median
// absolute deviation per invocation, including the cost of dropping results.
fn measure<T>(mut f: impl FnMut() -> T) -> (u128, u128) {
    let mut batch = 1;
    let mut time = |count| {
        let start = Instant::now();
        for _ in 0..count {
            black_box(f());
        }
        start.elapsed().as_nanos() / count
    };
    while time(batch) * batch < 200_000 && batch < 1024 {
        batch *= 2;
    }
    let mut times: [_; 9] = std::array::from_fn(|_| time(batch));
    times.sort_unstable();
    let median = times[4];
    let mut deviations = times.map(|t| t.abs_diff(median));
    deviations.sort_unstable();
    (median, deviations[4])
}

fn main() {
    sweeps_and_measurements();
    let mut run = RunOptions::default();
    run.shots = 1024;
    run.seed = 42;
    println!(
        "CPU f64 threads=1 sampling_shots={} seed={} timings_ns=median/MAD trials=9",
        run.shots, run.seed
    );
    println!(
        "case optimized logical width gates gate_scans plan_B state_B peak_B work compile reuse total reuse_speedup"
    );
    for case in [
        Rotations,
        Mixed,
        TinyMixed,
        Diagonal,
        TwoQubit,
        ThreeQubit,
        FourQubit,
        Sparse,
        IndependentH,
        BellPairs,
        Connected,
    ] {
        let (ir, output) = case.circuit();
        let mut baseline = None;
        for optimized in [false, true] {
            let sim = case.simulator(optimized);
            let compile = || sim.compile(black_box(&ir), output).unwrap();
            let plan = compile();
            let estimate = if output == OutputKind::Samples {
                sim.estimate_run_resources(&plan, &run)
            } else {
                sim.estimate_resources(&plan)
            }
            .unwrap();
            if let Err(err) = estimate.check() {
                println!(
                    "{case:?} {optimized} skipped peak_B={} work={} {err}",
                    estimate.peak_bytes, estimate.execution_work
                );
                continue;
            }
            let execute = |p: &ExecutionPlan| {
                if output == OutputKind::Samples {
                    black_box(sim.run(p, &run).unwrap());
                } else {
                    black_box(sim.evolve(p).unwrap());
                }
            };
            let (c, cd) = measure(compile);
            let (r, rd) = measure(|| execute(black_box(&plan)));
            let (t, td) = measure(|| execute(&compile()));
            if !optimized {
                baseline = Some(r);
            }
            let speedup = baseline.map_or(f64::NAN, |base| base as f64 / r as f64);
            println!(
                "{case:?} {optimized} {} {} {} {} {} {} {} {} {c}/{cd} {r}/{rd} {t}/{td} {speedup:.2}",
                plan.num_qubits(),
                plan.execution_width(),
                plan.gate_count(),
                plan.kernel_count(),
                estimate.plan_bytes,
                estimate.state_bytes,
                estimate.peak_bytes,
                estimate.execution_work
            );
        }
    }
}

fn sweeps_and_measurements() {
    use qasmkit_sim::{ParameterSlot, Pauli, PauliTerm, ResourceLimits};
    let (ir, kind) = Rotations.circuit();
    let mut binding = [(
        ParameterSlot::Gate {
            block: ir.entry(),
            operation: 0,
            parameter: 0,
        },
        0.34,
    )];
    let sim = Simulator::default();
    let mut sweep = sim.compile_parameterized(&ir, kind).unwrap();
    let fresh = measure(|| sim.compile_bound(&ir, kind, black_box(&binding)).unwrap());
    // Alternate values so this measures a kernel update, not a cache hit.
    let update = measure(|| {
        binding[0].1 = -binding[0].1;
        black_box(sweep.bind(black_box(&binding)).unwrap());
    });
    println!("24 Rx, binding only, ns (median, MAD): compile_bound={fresh:?}, bind={update:?}");
    let terms: Vec<_> = (0..64)
        .map(|i| {
            PauliTerm::new(
                1. / (i + 1) as f64,
                vec![(i % 16, Pauli::Z), ((i + 1) % 16, Pauli::X)],
            )
        })
        .collect();
    let mut limits = ResourceLimits::default();
    limits.max_threads = 4;
    let parallel = Simulator::new(Default::default(), limits);
    let plan = parallel.compile(&ir, kind).unwrap();
    let mut reference = None;
    for runner in [&sim, &parallel] {
        let e = runner
            .estimate_expectation_resources(&plan, &terms)
            .unwrap();
        if let Err(err) = e.check() {
            println!("expectation skipped: {err}");
            continue;
        }
        let value = runner.expectation(&plan, &terms).unwrap();
        assert_eq!(*reference.get_or_insert(value), value);
        println!(
            "16 qubits, evolution + 64 terms, threads={} ns (median, MAD) {:?}",
            e.threads,
            measure(|| runner.expectation(&plan, &terms).unwrap())
        );
        // The batch preflight also checks aggregate work and concurrent states.
        let plans = [&plan; 4];
        match runner.expectation_batch(&plans, &terms) {
            Ok(values) => assert_eq!(values, [value; 4]),
            Err(qasmkit_sim::SimError::Limit { .. }) => {
                println!("expectation_batch skipped due to resource limits");
                continue;
            }
            Err(error) => panic!("expectation_batch failed: {error}"),
        }
        println!(
            "4 plans, 16 qubits, 64 terms, thread limit={} ns (median, MAD) {:?}",
            e.limits.max_threads,
            measure(|| runner.expectation_batch(&plans, &terms).unwrap())
        );
    }
    let (ghz, _) = Connected.circuit();
    let mut run = RunOptions::default();
    run.shots = 1024;
    run.seed = 42;
    let mut counts = None;
    for joint in [false, true] {
        let mut opts = CompileOptions::default();
        opts.stabilizer_joint = joint;
        let runner = Simulator::new(opts, Default::default());
        let plan = runner.compile(&ghz, OutputKind::StabilizerSamples).unwrap();
        let estimate = runner.estimate_run_resources(&plan, &run).unwrap();
        if let Err(err) = estimate.check() {
            println!("GHZ16 joint={joint} skipped: {err}");
            continue;
        }
        let result = runner.run(&plan, &run).unwrap();
        if let Some(expected) = counts.take() {
            assert_eq!(result.counts, expected);
        }
        counts = Some(result.counts);
        println!(
            "GHZ16, 1024 shots, {:?} peak_B={} ns (median, MAD) {:?}",
            result.metadata.algorithm,
            estimate.peak_bytes,
            measure(|| runner.run(&plan, &run).unwrap())
        );
    }
}
