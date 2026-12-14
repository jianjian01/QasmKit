use qasmkit::common::Span;
use qasmkit::ir::{
    Control, GateTarget, IrBuilder, Modifier, Op, Param, QubitOperand, StandardGate, VerifyOptions,
};
use qasmkit::qasm3::{
    LiftInput, LiftOptions, LowerOptions, analyze, from_ir_with_options, to_ir_with_options,
};
use qasmkit_sim::{CompileOptions, OutputKind, RunOptions, Simulator};

#[test]
fn prefix_reset_pruning_enables_32_qubit_component_sampling() {
    let src = r#"
OPENQASM 3.0;
include "stdgates.inc";
qubit[32] q;
bit[32] c;
reset q;
x q;
c = measure q;
"#;
    let out = analyze("independent32.qasm", src);
    let ir = to_ir_with_options(out.verified().unwrap(), &LowerOptions::default()).unwrap();
    let mut compile_opts = CompileOptions::default();
    compile_opts.split_components = true;
    let sim = Simulator::new(compile_opts, Default::default());
    let plan = sim
        .compile(&ir, OutputKind::Samples)
        .expect("32 independent qubits with prefix reset must compile via component splitting");
    assert_eq!(plan.execution_width(), 1);
    let mut run = RunOptions::default();
    run.shots = 8;
    run.seed = 42;
    let res = sim.run(&plan, &run).unwrap();
    assert_eq!(res.counts.len(), 1);
    let (bits, count) = res.counts.first().unwrap();
    assert_eq!(*count, 8);
    assert_eq!(bits.to_string(), "1".repeat(32));
}

#[test]
fn mid_circuit_reset_is_not_pruned() {
    let src = r#"
OPENQASM 3.0;
include "stdgates.inc";
qubit q;
bit c;
reset q;
x q;
reset q;
c = measure q;
"#;
    let out = analyze("mid_reset.qasm", src);
    let ir = to_ir_with_options(out.verified().unwrap(), &LowerOptions::default()).unwrap();
    let sim = Simulator::default();
    let plan = sim.compile(&ir, OutputKind::Samples).unwrap();
    let mut run = RunOptions::default();
    run.shots = 16;
    run.seed = 7;
    let res = sim.run(&plan, &run).unwrap();
    assert_eq!(res.counts.len(), 1);
    assert_eq!(res.counts[0].0.to_string(), "0");
    assert_eq!(res.counts[0].1, 16);
}

#[test]
fn scalar_bit_feedback_executes_in_simulator() {
    let src = r#"
OPENQASM 3.0;
include "stdgates.inc";
qubit[2] q;
reset q;
x q[0];
bit c = measure q[0];
if (c) {
    x q[1];
}
bit d = measure q[1];
"#;
    let out = analyze("scalar_fb_sim.qasm", src);
    let ir = to_ir_with_options(out.verified().unwrap(), &LowerOptions::default()).unwrap();
    let sim = Simulator::default();
    let plan = sim.compile(&ir, OutputKind::Samples).unwrap();
    let mut run = RunOptions::default();
    run.shots = 16;
    run.seed = 1;
    let res = sim.run(&plan, &run).unwrap();
    assert_eq!(res.counts.len(), 1);
    let (bits, count) = res.counts.first().unwrap();
    assert_eq!(*count, 16);
    assert_eq!(bits.to_string(), "11");
}

#[test]
fn controlled_u_preserves_exact_complex_amplitudes_across_multiple_roundtrips() {
    let mut b = IrBuilder::new();
    let qreg = b.add_qreg("q", 2, Span::DUMMY).unwrap();
    let q0 = b.qubit(qreg, 0, Span::DUMMY).unwrap();
    let q1 = b.qubit(qreg, 1, Span::DUMMY).unwrap();
    b.entry()
        .gate(
            GateTarget::Standard(StandardGate::H),
            vec![],
            &[q0],
            Span::DUMMY,
        )
        .unwrap();
    b.entry()
        .push(Op::GateCall {
            target: GateTarget::Standard(StandardGate::U),
            modifiers: vec![Modifier::Controls(vec![Control::new(
                QubitOperand::Static(q0),
                true,
            )])],
            params: vec![Param::Float(1.1), Param::Float(0.4), Param::Float(0.9)],
            targets: vec![QubitOperand::Static(q1)],
            span: Span::DUMMY,
        })
        .unwrap();
    let orig_ir = b.build_verified(&VerifyOptions::default()).unwrap();

    let sim = Simulator::default();
    let orig_plan = sim.compile(&orig_ir, OutputKind::Statevector).unwrap();
    let orig_sv = sim.evolve(&orig_plan).unwrap();

    let lift_opts = LiftOptions {
        input: LiftInput::HostPrepared,
        ..Default::default()
    };
    let lower_opts = LowerOptions {
        assume_zeroed_qubits: true,
        ..Default::default()
    };
    let mut ir = orig_ir;
    for _ in 0..5 {
        let lifted = from_ir_with_options(&ir, &lift_opts).unwrap();
        let analyzed = analyze("<ctrl_u_rt>", &lifted);
        ir = to_ir_with_options(analyzed.verified().unwrap(), &lower_opts).unwrap();
    }
    assert_eq!(ir.gates().len(), 0);
    let rt_plan = sim.compile(&ir, OutputKind::Statevector).unwrap();
    let rt_sv = sim.evolve(&rt_plan).unwrap();

    for (a, b) in orig_sv.amplitudes().iter().zip(rt_sv.amplitudes().iter()) {
        assert!(
            (a.re - b.re).abs() < 1e-12 && (a.im - b.im).abs() < 1e-12,
            "controlled U relative phase/amplitude mismatch: orig={a:?}, rt={b:?}"
        );
    }
}
