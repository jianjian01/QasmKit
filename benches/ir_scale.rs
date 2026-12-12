//! Zero-dependency scale benchmark for `qasmkit-ir` and `qasmkit::qasm2::to_ir`.
//!
//! Run with:
//! `cargo bench --bench ir_scale`
//!
//! Optionally cap maximum scale via `QASMKIT_BENCH_MAX_OPS=100000`.

#![forbid(unsafe_code)]

use std::fmt::Write as _;
use std::hint::black_box;
use std::mem::size_of;
use std::time::{Duration, Instant};

use qasmkit::common::Span;
use qasmkit::ir::{
    BarrierTargets, ClassicalType, ClassicalVar, ClbitRef, Control, ExprNode, GateBodyOp,
    GateTarget, IrBuilder, IrProgram, Modifier, Op, Param, QubitId, QubitOperand, StandardGate,
    VerifyOptions,
};
use qasmkit::qasm2;
use qasmkit::qasm2::{ToIrOptions, to_ir};

const SCALES: [usize; 3] = [10_000, 100_000, 1_000_000];
const S: Span = Span::DUMMY;

fn ms(d: Duration) -> f64 {
    d.as_secs_f64() * 1_000.0
}

fn verify_options(ops: usize) -> VerifyOptions {
    let mut o = VerifyOptions::default();
    o.max_qubits = (ops as u32).max(1_000_000);
    o.max_ops = ops.max(1_000_000);
    o.max_operands = ops.saturating_mul(8).max(4_000_000);
    o.max_work = ops.saturating_mul(32).max(10_000_000);
    o
}

fn estimate_heap_bytes(p: &IrProgram) -> usize {
    let mut bytes = 0usize;
    bytes += p.qregs.capacity() * size_of::<qasmkit::ir::QubitReg>();
    bytes += p.vars.capacity() * size_of::<ClassicalVar>();
    bytes += p.blocks.capacity() * size_of::<qasmkit::ir::Block>();
    bytes += p.exprs.capacity() * size_of::<ExprNode>();
    for blk in &p.blocks {
        bytes += blk.ops.capacity() * size_of::<Op>();
        for op in &blk.ops {
            match op {
                Op::GateCall {
                    modifiers,
                    params,
                    targets,
                    ..
                } => {
                    bytes += modifiers.capacity() * size_of::<Modifier<QubitOperand>>();
                    for m in modifiers {
                        if let Modifier::Controls(group) = m {
                            bytes += group.capacity() * size_of::<Control<QubitOperand>>();
                        }
                    }
                    bytes += params.capacity() * size_of::<Param>();
                    bytes += targets.capacity() * size_of::<QubitOperand>();
                }
                Op::Barrier {
                    targets: BarrierTargets::Qubits(qs),
                    ..
                } => {
                    bytes += qs.capacity() * size_of::<QubitOperand>();
                }
                _ => {}
            }
        }
    }
    bytes
}

fn bench_ir(name: &str, count: usize, build_fn: impl Fn(usize) -> IrProgram) {
    let opts = verify_options(count);

    let t0 = Instant::now();
    let program = build_fn(count);
    let build_time = t0.elapsed();

    let heap_bytes = estimate_heap_bytes(&program);

    let t1 = Instant::now();
    let caps = program.validate(&opts).expect("valid benchmark program");
    let validate_time = t1.elapsed();
    black_box(caps);

    let t2 = Instant::now();
    let verified = program
        .into_verified(&opts)
        .expect("verified benchmark program");
    let verify_time = t2.elapsed();
    black_box(verified.profile());

    let t3 = Instant::now();
    drop(verified);
    let drop_time = t3.elapsed();

    let bytes_per_op = heap_bytes as f64 / count.max(1) as f64;
    let mops_per_sec = (count as f64 / validate_time.as_secs_f64().max(1e-9)) / 1e6;
    println!(
        "{name:<18} n={count:>9} | build={:>7.2}ms  validate={:>7.2}ms ({:>5.2} Mops/s)  into_verified={:>7.2}ms  drop={:>6.2}ms | heap~{:>7.2} MiB ({:>5.1} B/op)",
        ms(build_time),
        ms(validate_time),
        mops_per_sec,
        ms(verify_time),
        ms(drop_time),
        heap_bytes as f64 / (1024.0 * 1024.0),
        bytes_per_op,
    );
}

fn build_u_gates(n: usize) -> IrProgram {
    let num_qubits = 64u32;
    let mut b = IrBuilder::new();
    let reg = b.add_qreg("q", num_qubits, S).unwrap();
    let mut entry = b.entry();
    for i in 0..n {
        let q = QubitId::new((i as u32) % num_qubits);
        entry
            .gate(
                GateTarget::Standard(StandardGate::U),
                vec![Param::Float(0.1), Param::Float(0.2), Param::Float(0.3)],
                &[q],
                S,
            )
            .unwrap();
    }
    let _ = reg;
    b.build()
}

fn build_cx_gates(n: usize) -> IrProgram {
    let num_qubits = 64u32;
    let mut b = IrBuilder::new();
    b.add_qreg("q", num_qubits, S).unwrap();
    let mut entry = b.entry();
    for i in 0..n {
        let a = QubitId::new((i as u32) % num_qubits);
        let z = QubitId::new(((i as u32) + 1) % num_qubits);
        entry
            .gate(GateTarget::Standard(StandardGate::Cx), vec![], &[a, z], S)
            .unwrap();
    }
    b.build()
}

fn build_modified_gates(n: usize) -> IrProgram {
    let num_qubits = 64u32;
    let mut b = IrBuilder::new();
    b.add_qreg("q", num_qubits, S).unwrap();
    let mut entry = b.entry();
    for i in 0..n {
        let a = QubitOperand::Static(QubitId::new((i as u32) % num_qubits));
        let c = QubitOperand::Static(QubitId::new(((i as u32) + 1) % num_qubits));
        let modifiers = match i % 3 {
            0 => vec![Modifier::Inv],
            1 => vec![Modifier::Pow(Param::Float(2.0))],
            _ => vec![Modifier::Controls(vec![Control::positive(c)])],
        };
        entry
            .push(Op::GateCall {
                target: GateTarget::Standard(StandardGate::S),
                modifiers,
                params: vec![],
                targets: vec![a],
                span: S,
            })
            .unwrap();
    }
    b.build()
}

fn build_barriers(n: usize) -> IrProgram {
    let num_qubits = 64u32;
    let mut b = IrBuilder::new();
    b.add_qreg("q", num_qubits, S).unwrap();
    let mut entry = b.entry();
    for i in 0..n {
        let targets = match i % 4 {
            0 => BarrierTargets::All,
            1 => BarrierTargets::Prefix(32),
            2 => BarrierTargets::Qubits(vec![
                QubitOperand::Static(QubitId::new((i as u32) % num_qubits)),
                QubitOperand::Static(QubitId::new(((i as u32) + 1) % num_qubits)),
            ]),
            _ => BarrierTargets::Qubits(
                (0..16u32)
                    .map(|k| QubitOperand::Static(QubitId::new((i as u32 + k) % num_qubits)))
                    .collect(),
            ),
        };
        entry.barrier(targets, S).unwrap();
    }
    b.build()
}

fn build_terminal_measures(n: usize) -> IrProgram {
    let width = n as u32;
    let mut b = IrBuilder::new();
    b.add_qreg("q", width, S).unwrap();
    let c = b.add_var(ClassicalVar::bit_reg("c", width, S)).unwrap();
    let mut entry = b.entry();
    for i in 0..width {
        entry
            .measure(QubitId::new(i), Some(ClbitRef::new(c, i)), S)
            .unwrap();
    }
    let p = b.build();
    debug_assert_eq!(p.vars[0].ty, ClassicalType::BitReg(width));
    p
}

fn bench_qasm2_lower(n: usize) {
    let mut src = String::with_capacity(n * 24 + 64);
    src.push_str("OPENQASM 2.0;\nqreg q[64];\ncreg c[64];\n");
    for i in 0..n {
        let a = i % 64;
        let b = (i + 1) % 64;
        if i % 2 == 0 {
            let _ = writeln!(src, "U(0.1,0.2,0.3) q[{a}];");
        } else {
            let _ = writeln!(src, "CX q[{a}],q[{b}];");
        }
    }

    let t0 = Instant::now();
    let analyzed = qasm2::analyze("bench.qasm", &src);
    let analyze_time = t0.elapsed();
    let verified_q2 = analyzed.verified().expect("valid QASM 2 benchmark");

    let mut opts = ToIrOptions::default();
    opts.max_expanded_ops = n.max(1_000_000);
    opts.max_work = n.saturating_mul(64).max(10_000_000);
    opts.verify = verify_options(n);

    let t1 = Instant::now();
    let lowered = to_ir(verified_q2, &opts).expect("lowered benchmark");
    let lower_time = t1.elapsed();
    let heap_bytes = estimate_heap_bytes(lowered.program());
    black_box(lowered.profile());

    let t2 = Instant::now();
    drop(lowered);
    let drop_time = t2.elapsed();

    println!(
        "{:<18} n={n:>9} | analyze={:>7.2}ms  lower+verify={:>7.2}ms ({:>5.2} Mops/s)  drop={:>6.2}ms | heap~{:>7.2} MiB ({:>5.1} B/op)",
        "qasm2_lower",
        ms(analyze_time),
        ms(lower_time),
        (n as f64 / lower_time.as_secs_f64().max(1e-9)) / 1e6,
        ms(drop_time),
        heap_bytes as f64 / (1024.0 * 1024.0),
        heap_bytes as f64 / n.max(1) as f64,
    );
}

// One source-level broadcast over n independent pairs. The expected
// three layers exercise substitution, basis conversion, stats and export.
fn bench_pipeline(n: usize) {
    use qasmkit::ir::{DepthEstimate, InlineBasis, InlineOptions, analyze_stats, inline_gates};
    use qasmkit::qasm2::from_ir;
    let src = format!(
        "OPENQASM 2.0; gate pair(t) a,b {{ U(t/2,0,0) a; CX a,b; U(-t,0,0) b; }} qreg a[{n}]; qreg b[{n}]; pair(0.75) a,b;"
    );
    let input = qasm2::analyze("pairs.qasm", &src);
    let lowered = to_ir(input.verified().unwrap(), &Default::default()).unwrap();
    let mut options = InlineOptions::default();
    options.basis = InlineBasis::UniversalUCx;
    let start = Instant::now();
    let flat = inline_gates(&lowered, &options).unwrap();
    let inline = start.elapsed();
    let start = Instant::now();
    let stats = analyze_stats(&flat, &Default::default()).unwrap();
    let analyze = start.elapsed();
    assert_eq!(stats.total_ops, n * 3);
    assert_eq!(stats.depth, DepthEstimate::Exact(3));
    let start = Instant::now();
    let output = from_ir(&flat, &Default::default()).unwrap();
    let lift = start.elapsed();
    assert!(!output.has_phase_loss());
    black_box(output);
    println!(
        "pair_broadcast     n={n:>9} | inline+verify={:.2}ms  stats={:.2}ms  lift={:.2}ms  ops={}",
        ms(inline),
        ms(analyze),
        ms(lift),
        stats.total_ops
    );
}

fn main() {
    let max_ops: usize = std::env::var("QASMKIT_BENCH_MAX_OPS")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(1_000_000);

    println!("=== QasmKit IR Type Sizes ===");
    println!(
        "Op={}B  GateBodyOp={}B  ExprNode={}B  Param={}B  Modifier<QubitOperand>={}B",
        size_of::<Op>(),
        size_of::<GateBodyOp>(),
        size_of::<ExprNode>(),
        size_of::<Param>(),
        size_of::<Modifier<QubitOperand>>(),
    );
    println!("\n=== QasmKit IR Scale Benchmarks (max_ops={max_ops}) ===");

    for &n in &SCALES {
        if n > max_ops {
            continue;
        }
        bench_ir("u_gates", n, build_u_gates);
        bench_ir("cx_gates", n, build_cx_gates);
        bench_ir("modified_gates", n, build_modified_gates);
        bench_ir("barriers", n, build_barriers);
        bench_ir("terminal_measures", n, build_terminal_measures);
        if n <= 100_000 {
            bench_qasm2_lower(n);
            bench_pipeline(n);
        }
        println!();
    }
}
