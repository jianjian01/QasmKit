use qasmkit_common::Span;
use qasmkit_ir::{
    BinaryOp, ExprNode, GateBodyOp, GateParamId, GateQubitId, GateTarget, IrBuilder, IrProgram, Op,
    Param, QubitId, QubitOperand, StandardGate, VerifyOptions, inline_gates,
};
use qasmkit_qasm3::{
    LiftInput, LiftOptions, LowerOptions, analyze, from_ir_with_options, to_ir_with_options,
};

fn eval_single_param(ir: &qasmkit_ir::VerifiedIr) -> f64 {
    for op in &ir.blocks()[ir.entry().index()].ops {
        if let Op::GateCall { params, .. } = op {
            match params[0] {
                Param::Float(x) => return x,
                Param::Expr(id) => {
                    if let Some(ExprNode::Float(x, _)) =
                        ir.exprs()[id.index()].fold_numeric(&[]).ok().flatten()
                    {
                        return x;
                    }
                }
            }
        }
    }
    panic!("expected a parameterized gate call");
}

#[test]
fn gate_body_duration_is_rejected_with_q3c001() {
    let src = r#"
OPENQASM 3.0;
include "stdgates.inc";
gate timed a { h[20ns] a; }
qubit q;
reset q;
timed q;
"#;
    let out = analyze("timed.qasm", src);
    let verified = out.verified().expect("valid QASM 3 syntax and semantics");
    let err = to_ir_with_options(verified, &LowerOptions::default())
        .expect_err("gate body duration must not be silently dropped");
    assert_eq!(err.code.as_deref(), Some("Q3C001"));
}

#[test]
fn lift_preserves_integer_division_large_int_diff_and_neg_pow_precedence() {
    let verify = VerifyOptions::default();

    // 1) Ry(Int(1) / Int(2)) -> 0.0, not 0.5
    {
        let mut b = IrBuilder::new();
        let qreg = b.add_qreg("q", 1, Span::DUMMY).unwrap();
        let q0 = b.qubit(qreg, 0, Span::DUMMY).unwrap();
        let one = b.expr(ExprNode::Int(1, Span::DUMMY)).unwrap();
        let two = b.expr(ExprNode::Int(2, Span::DUMMY)).unwrap();
        let div = b
            .expr(ExprNode::Binary {
                op: BinaryOp::Div,
                lhs: one,
                rhs: two,
                span: Span::DUMMY,
            })
            .unwrap();
        b.entry().reset(q0, Span::DUMMY).unwrap();
        b.entry()
            .gate(
                GateTarget::Standard(StandardGate::Ry),
                vec![Param::Expr(div)],
                &[q0],
                Span::DUMMY,
            )
            .unwrap();
        let ir = b.build_verified(&verify).unwrap();

        let lifted = from_ir_with_options(&ir, &LiftOptions::default()).unwrap();
        let analyzed = analyze("<lifted>", &lifted);
        let re_ir =
            to_ir_with_options(analyzed.verified().unwrap(), &LowerOptions::default()).unwrap();
        assert_eq!(eval_single_param(&re_ir), 0.0);
    }

    // 2) Ry((2^53 + 1) - 2^53) -> 1.0, not 0.0
    {
        let mut b = IrBuilder::new();
        let qreg = b.add_qreg("q", 1, Span::DUMMY).unwrap();
        let q0 = b.qubit(qreg, 0, Span::DUMMY).unwrap();
        let hi = b
            .expr(ExprNode::Int((1i64 << 53) + 1, Span::DUMMY))
            .unwrap();
        let lo = b.expr(ExprNode::Int(1i64 << 53, Span::DUMMY)).unwrap();
        let diff = b
            .expr(ExprNode::Binary {
                op: BinaryOp::Sub,
                lhs: hi,
                rhs: lo,
                span: Span::DUMMY,
            })
            .unwrap();
        b.entry().reset(q0, Span::DUMMY).unwrap();
        b.entry()
            .gate(
                GateTarget::Standard(StandardGate::Ry),
                vec![Param::Expr(diff)],
                &[q0],
                Span::DUMMY,
            )
            .unwrap();
        let ir = b.build_verified(&verify).unwrap();

        let lifted = from_ir_with_options(&ir, &LiftOptions::default()).unwrap();
        let analyzed = analyze("<lifted>", &lifted);
        let re_ir =
            to_ir_with_options(analyzed.verified().unwrap(), &LowerOptions::default()).unwrap();
        assert_eq!(eval_single_param(&re_ir), 1.0);
    }

    // 3) Ry((-2.0) ** 2.0) -> 4.0, not -4.0
    {
        let mut b = IrBuilder::new();
        let qreg = b.add_qreg("q", 1, Span::DUMMY).unwrap();
        let q0 = b.qubit(qreg, 0, Span::DUMMY).unwrap();
        let base = b.expr(ExprNode::Float(-2.0, Span::DUMMY)).unwrap();
        let exp = b.expr(ExprNode::Float(2.0, Span::DUMMY)).unwrap();
        let pow = b
            .expr(ExprNode::Binary {
                op: BinaryOp::Pow,
                lhs: base,
                rhs: exp,
                span: Span::DUMMY,
            })
            .unwrap();
        b.entry().reset(q0, Span::DUMMY).unwrap();
        b.entry()
            .gate(
                GateTarget::Standard(StandardGate::Ry),
                vec![Param::Expr(pow)],
                &[q0],
                Span::DUMMY,
            )
            .unwrap();
        let ir = b.build_verified(&verify).unwrap();

        let lifted = from_ir_with_options(&ir, &LiftOptions::default()).unwrap();
        let analyzed = analyze("<lifted>", &lifted);
        let re_ir =
            to_ir_with_options(analyzed.verified().unwrap(), &LowerOptions::default()).unwrap();
        assert_eq!(eval_single_param(&re_ir), 4.0);
    }

    // 4) Custom gate with formal parameter: (a0 * ((-2.0) ** 2.0)) + (Int(1) / Int(2))
    {
        let mut b = IrBuilder::new();
        let qreg = b.add_qreg("q", 1, Span::DUMMY).unwrap();
        let q0 = b.qubit(qreg, 0, Span::DUMMY).unwrap();
        let p0 = b
            .expr(ExprNode::GateParam(GateParamId::new(0), Span::DUMMY))
            .unwrap();
        let neg2 = b.expr(ExprNode::Float(-2.0, Span::DUMMY)).unwrap();
        let two_f = b.expr(ExprNode::Float(2.0, Span::DUMMY)).unwrap();
        let pow = b
            .expr(ExprNode::Binary {
                op: BinaryOp::Pow,
                lhs: neg2,
                rhs: two_f,
                span: Span::DUMMY,
            })
            .unwrap();
        let scaled = b
            .expr(ExprNode::Binary {
                op: BinaryOp::Mul,
                lhs: p0,
                rhs: pow,
                span: Span::DUMMY,
            })
            .unwrap();
        let one = b.expr(ExprNode::Int(1, Span::DUMMY)).unwrap();
        let two = b.expr(ExprNode::Int(2, Span::DUMMY)).unwrap();
        let half_int = b
            .expr(ExprNode::Binary {
                op: BinaryOp::Div,
                lhs: one,
                rhs: two,
                span: Span::DUMMY,
            })
            .unwrap();
        let sum = b
            .expr(ExprNode::Binary {
                op: BinaryOp::Add,
                lhs: scaled,
                rhs: half_int,
                span: Span::DUMMY,
            })
            .unwrap();
        let g = b
            .define_composite(
                "my_ry",
                vec!["a".into()],
                vec!["q".into()],
                vec![GateBodyOp::GateCall {
                    target: GateTarget::Standard(StandardGate::Ry),
                    modifiers: Vec::new(),
                    params: vec![Param::Expr(sum)],
                    targets: vec![GateQubitId::new(0)],
                    span: Span::DUMMY,
                }],
                Span::DUMMY,
            )
            .unwrap();
        b.entry().reset(q0, Span::DUMMY).unwrap();
        b.entry()
            .gate(
                GateTarget::User(g),
                vec![Param::Float(0.5)],
                &[q0],
                Span::DUMMY,
            )
            .unwrap();
        let ir = b.build_verified(&verify).unwrap();

        let lifted = from_ir_with_options(&ir, &LiftOptions::default()).unwrap();
        let analyzed = analyze("<lifted>", &lifted);
        let re_ir =
            to_ir_with_options(analyzed.verified().unwrap(), &LowerOptions::default()).unwrap();
        let inlined = inline_gates(&re_ir, &Default::default()).unwrap();
        assert!((eval_single_param(&inlined) - 2.0).abs() < 1e-12);
    }
}

#[test]
fn exact_integer_pow_rejects_lossy_exponents_and_accepts_exact_ones() {
    let lossy = r#"
OPENQASM 3.0;
include "stdgates.inc";
qubit q;
reset q;
pow(9007199254740993) @ x q;
"#;
    let out = analyze("lossy_pow.qasm", lossy);
    let err = to_ir_with_options(out.verified().unwrap(), &LowerOptions::default())
        .expect_err("2^53 + 1 must not silently round to 2^53");
    assert_eq!(err.code.as_deref(), Some("Q3C001"));

    let lossy_neg = r#"
OPENQASM 3.0;
include "stdgates.inc";
qubit q;
reset q;
pow(-9007199254740993) @ x q;
"#;
    let out = analyze("lossy_neg_pow.qasm", lossy_neg);
    let err = to_ir_with_options(out.verified().unwrap(), &LowerOptions::default())
        .expect_err("-(2^53 + 1) must not silently round");
    assert_eq!(err.code.as_deref(), Some("Q3C001"));

    let exact = r#"
OPENQASM 3.0;
include "stdgates.inc";
qubit q;
reset q;
pow(9007199254740992) @ x q;
pow(0.5) @ x q;
"#;
    let out = analyze("exact_pow.qasm", exact);
    assert!(to_ir_with_options(out.verified().unwrap(), &LowerOptions::default()).is_ok());
}

#[test]
fn host_prepared_rejects_unreferenced_physical_qubits_while_reset_to_zero_preserves_them() {
    let mut program = IrProgram {
        num_qubits: 2,
        hardware_qubits: vec![Some(5), Some(12)],
        ..Default::default()
    };
    program.blocks[0].ops.push(Op::GateCall {
        target: GateTarget::Standard(StandardGate::X),
        modifiers: Vec::new(),
        params: Vec::new(),
        targets: vec![QubitOperand::Static(QubitId::new(1))],
        span: Span::DUMMY,
    });
    let ir = program.verify(&VerifyOptions::default()).unwrap();

    let host_opts = LiftOptions {
        input: LiftInput::HostPrepared,
        ..Default::default()
    };
    let err = from_ir_with_options(&ir, &host_opts)
        .expect_err("HostPrepared must reject unreferenced physical qubit $5");
    assert_eq!(err.code.as_deref(), Some("Q3C001"));

    let reset_opts = LiftOptions {
        input: LiftInput::ResetToZero,
        ..Default::default()
    };
    let lifted = from_ir_with_options(&ir, &reset_opts).unwrap();
    let re_ir = to_ir_with_options(
        analyze("<lifted>", &lifted).verified().unwrap(),
        &LowerOptions::default(),
    )
    .unwrap();
    assert_eq!(re_ir.num_qubits(), 2);
    assert_eq!(re_ir.hardware_qubits(), &[Some(5), Some(12)]);
}

#[test]
fn helper_gate_body_ops_are_charged_once_to_max_ops_budget() {
    let src = r#"
OPENQASM 3.0;
qubit q;
U(0.1, 0.2, 0.3) q;
U(0.4, 0.5, 0.6) q;
"#;
    let out = analyze("helper_budget.qasm", src);
    let verified = out.verified().unwrap();

    // 2 calls + 2 helper_u body ops = 4 total instructions.
    let too_small = LowerOptions {
        assume_zeroed_qubits: true,
        max_ops: 3,
        ..Default::default()
    };
    let err = to_ir_with_options(verified, &too_small).expect_err("must exceed max_ops=3");
    assert_eq!(err.code.as_deref(), Some("Q3R001"));

    let exact = LowerOptions {
        assume_zeroed_qubits: true,
        max_ops: 4,
        ..Default::default()
    };
    assert!(to_ir_with_options(verified, &exact).is_ok());
}

#[test]
fn scalar_bit_feedback_lowers_and_roundtrips_while_indexed_bit_stays_rejected() {
    let src = r#"
OPENQASM 3.0;
include "stdgates.inc";
qubit q;
reset q;
x q;
bit c = measure q;
if (c) {
    x q;
}
if (!c) {
    z q;
}
if (c == 1) {
    y q;
}
if (bool(c)) {
    h q;
}
"#;
    let out = analyze("scalar_fb.qasm", src);
    let verified = out.verified().expect("valid QASM 3");
    let ir = to_ir_with_options(verified, &LowerOptions::default()).unwrap();
    assert_eq!(ir.vars()[0].ty, qasmkit_ir::ClassicalType::Bit);

    let lifted = from_ir_with_options(&ir, &LiftOptions::default()).unwrap();
    let re_ir = to_ir_with_options(
        analyze("<lifted>", &lifted).verified().unwrap(),
        &LowerOptions::default(),
    )
    .unwrap();
    assert_eq!(re_ir.vars()[0].ty, qasmkit_ir::ClassicalType::Bit);

    // Indexed bit condition c[0] must NOT be rewritten to whole-register equality.
    let indexed = r#"
OPENQASM 3.0;
include "stdgates.inc";
qubit[2] q;
reset q;
bit[2] c = measure q;
if (c[0]) {
    x q[0];
}
"#;
    let out = analyze("indexed_fb.qasm", indexed);
    let err = to_ir_with_options(out.verified().unwrap(), &LowerOptions::default())
        .expect_err("indexed bit feedback must remain rejected until bit-test IR exists");
    assert_eq!(err.code.as_deref(), Some("Q3C001"));
}

#[test]
fn uint128_and_int128_boundaries_literals_ops_and_conversions() {
    let valid = r#"
OPENQASM 3.0;
const uint[128] u_mid = 170141183460469231731687303715884105728;
const uint[128] u_max = 340282366920938463463374607431768211455;
const uint[128] u_sum = u_mid + 1;
const uint[128] u_zero = 0;
const uint[128] u_not = ~u_zero;
const bool u_eq = (u_not == u_max);
const bool u_gt = (u_max > u_mid);
const int[128] i_min = -170141183460469231731687303715884105728;
const int[128] i_max = 170141183460469231731687303715884105727;
const uint[128] u_from_cast = uint[128](i_min);
"#;
    let out = analyze("u128_ok.qasm", valid);
    assert!(out.verified().is_some(), "{:?}", out.diagnostics);

    for bad in [
        "OPENQASM 3.0; const int[128] x = 170141183460469231731687303715884105728;",
        "OPENQASM 3.0; const uint[127] x = 170141183460469231731687303715884105728;",
        "OPENQASM 3.0; const uint[128] x = 340282366920938463463374607431768211456;",
        "OPENQASM 3.0; const int[128] x = -170141183460469231731687303715884105729;",
    ] {
        assert!(
            analyze("u128_bad.qasm", bad).failed(),
            "expected failure for: {bad}"
        );
    }
}

#[test]
fn measure_into_writable_angle_int_uint_bit_slices() {
    let valid = r#"
OPENQASM 3.0;
qubit[2] q;
angle[4] a;
int[4] si;
uint[4] ui;
measure q -> a[0:1];
si[0:1] = measure q;
measure q[0] -> ui[0];
ui[1] = measure q[1];
"#;
    let out = analyze("measure_slice.qasm", valid);
    assert!(out.verified().is_some(), "{:?}", out.diagnostics);

    // Shape mismatch still rejected
    let bad_shape = r#"
OPENQASM 3.0;
qubit[2] q;
angle[4] a;
measure q -> a[0:2];
"#;
    assert!(analyze("measure_slice_bad.qasm", bad_shape).failed());
}

#[test]
fn dynamic_broadcast_plan_lane_never_truncates_operands() {
    let opts = qasmkit_qasm3::AnalyzeOptions {
        dynamic_qubit_indices: true,
        ..Default::default()
    };
    let src = r#"
OPENQASM 3.0;
include "stdgates.inc";
qubit[4] q;
int i = 0;
cx q[i], q[1];
"#;
    let out = qasmkit_qasm3::analyze_with_options(
        "dyn_cx.qasm",
        src,
        &qasmkit_common::NoopIncludeResolver,
        &opts,
    );
    let verified = out.verified().expect("valid with dynamic_qubit_indices");
    let call = verified.resolved().calls.first().expect("expected cx call");
    assert_eq!(call.plan.operands().len(), 2);
    assert!(!call.plan.is_static());
    assert!(
        call.plan.lane(0).is_none(),
        "dynamic broadcast plan must return None rather than a 1-element lane"
    );
}

#[test]
fn dynamic_alias_rejects_physical_qubit_regardless_of_concat_order() {
    let opts = qasmkit_qasm3::AnalyzeOptions {
        dynamic_qubit_indices: true,
        ..Default::default()
    };
    let left_dyn = r#"
OPENQASM 3.0;
qubit[4] q;
int i = 0;
let a = q[i] ++ $2;
"#;
    let right_dyn = r#"
OPENQASM 3.0;
qubit[4] q;
int i = 0;
let a = $2 ++ q[i];
"#;
    assert!(
        qasmkit_qasm3::analyze_with_options(
            "left_dyn.qasm",
            left_dyn,
            &qasmkit_common::NoopIncludeResolver,
            &opts,
        )
        .failed(),
        "q[i] ++ $2 must be rejected just like $2 ++ q[i]"
    );
    assert!(
        qasmkit_qasm3::analyze_with_options(
            "right_dyn.qasm",
            right_dyn,
            &qasmkit_common::NoopIncludeResolver,
            &opts,
        )
        .failed(),
        "$2 ++ q[i] must be rejected"
    );
}

#[test]
fn u_gate_roundtrip_converges_without_wrapper_blowup_and_preserves_user_iru() {
    let mut b = IrBuilder::new();
    let qreg = b.add_qreg("q", 2, Span::DUMMY).unwrap();
    let q0 = b.qubit(qreg, 0, Span::DUMMY).unwrap();
    let q1 = b.qubit(qreg, 1, Span::DUMMY).unwrap();
    b.entry().reset(q0, Span::DUMMY).unwrap();
    b.entry().reset(q1, Span::DUMMY).unwrap();
    b.entry()
        .gate(
            GateTarget::Standard(StandardGate::U),
            vec![Param::Float(0.3), Param::Float(0.5), Param::Float(0.7)],
            &[q0],
            Span::DUMMY,
        )
        .unwrap();
    let mut ir = b.build_verified(&VerifyOptions::default()).unwrap();

    for round in 0..8 {
        let lifted = from_ir_with_options(&ir, &LiftOptions::default()).unwrap();
        let analyzed = analyze("<roundtrip>", &lifted);
        ir = to_ir_with_options(analyzed.verified().unwrap(), &LowerOptions::default()).unwrap();
        assert_eq!(
            ir.gates().len(),
            0,
            "round {round} should normalize irU structurally back to StandardGate::U without wrapper growth"
        );
    }

    // A user-defined gate named `irU` with different body must NOT be hijacked.
    let user_iru = r#"
OPENQASM 3.0;
include "stdgates.inc";
gate irU(a) q { rx(a) q; }
qubit q;
reset q;
irU(0.5) q;
"#;
    let out = analyze("user_iru.qasm", user_iru);
    let user_ir = to_ir_with_options(out.verified().unwrap(), &LowerOptions::default()).unwrap();
    assert_eq!(user_ir.gates().len(), 1);
    assert_eq!(user_ir.gates()[0].name, "irU");
}

#[test]
fn wide_circuit_with_many_initialized_branches_stays_within_default_work_budget() {
    let mut src = String::from(
        "OPENQASM 3.0;\ninclude \"stdgates.inc\";\nqubit[1000] q;\nbit[1] c = \"0\";\nreset q;\n",
    );
    for _ in 0..2000 {
        src.push_str("if (c == \"1\") { x q[0]; }\n");
    }
    let out = analyze("wide_branches.qasm", &src);
    let verified = out.verified().expect("valid QASM 3");
    let ir = to_ir_with_options(verified, &LowerOptions::default())
        .expect("all-ready fast path must keep 1000q x 2000 branches well within default budget");
    assert_eq!(ir.num_qubits(), 1000);
}
