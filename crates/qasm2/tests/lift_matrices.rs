//! Exact full-unitary matrix (including global phase) and round-trip equivalence tests
//! for `to_ir -> from_ir -> emit -> analyze -> to_ir`.

use std::f64::consts::{FRAC_1_SQRT_2, FRAC_PI_2, FRAC_PI_4, FRAC_PI_8, PI};

use qasmkit_common::{NoopIncludeResolver, Span};
use qasmkit_ir::{
    self as ir, GateTarget, IrBuilder, Op, Param, QubitId, QubitOperand, StandardGate,
    VerifyOptions,
};
use qasmkit_qasm2 as q;
use qasmkit_qasm2::{
    FromIrOptions, StdlibRecognition, ToIrOptions, UGateConvention, from_ir, to_ir,
};

#[derive(Clone, Copy, Debug, Default)]
struct C(f64, f64);

impl std::ops::Add for C {
    type Output = Self;
    fn add(self, b: Self) -> Self {
        C(self.0 + b.0, self.1 + b.1)
    }
}
impl std::ops::Mul for C {
    type Output = Self;
    fn mul(self, b: Self) -> Self {
        C(self.0 * b.0 - self.1 * b.1, self.1 * b.0 + self.0 * b.1)
    }
}

fn phase(a: f64) -> C {
    C(a.cos(), a.sin())
}
const ZERO: C = C(0., 0.);
const ONE: C = C(1., 0.);
const X_MATRIX: [C; 4] = [ZERO, ONE, ONE, ZERO];

struct Matrix(Vec<C>);

impl Matrix {
    fn identity(n: usize) -> Self {
        let dim = 1 << n;
        let mut data = vec![ZERO; dim * dim];
        for i in 0..dim {
            data[i * dim + i] = ONE;
        }
        Self(data)
    }

    fn mix(&mut self, controls: usize, flip: usize, [a, b, c, d]: [C; 4]) {
        for i in 0..self.0.len() {
            let j = i ^ flip;
            if i < j && i & controls == controls {
                let (u, v) = (self.0[i], self.0[j]);
                self.0[i] = a * u + b * v;
                self.0[j] = c * u + d * v;
            }
        }
    }

    fn standard(&mut self, gate: StandardGate, p: &[f64], wires: &[usize]) {
        use StandardGate::*;
        match gate {
            GPhase => {
                for x in &mut self.0 {
                    *x = *x * phase(p[0]);
                }
                return;
            }
            Swap | Cswap => {
                let mask = wires[wires.len() - 2] | wires[wires.len() - 1];
                for i in 0..self.0.len() {
                    if i & mask == wires[wires.len() - 1] && (gate == Swap || i & wires[0] != 0) {
                        self.0.swap(i, i ^ mask);
                    }
                }
                return;
            }
            Rxx => {
                let (s, c) = (p[0] / 2.).sin_cos();
                self.mix(
                    0,
                    wires[0] | wires[1],
                    [C(c, 0.), C(0., -s), C(0., -s), C(c, 0.)],
                );
                return;
            }
            Ryy => {
                // exp(-i theta (Y x Y) / 2):
                // |00> <-> |11> has off-diagonal +i sin(theta/2) (since Y|0>=i|1>, YxY|00>=-|11>, -i(-1)=+i)
                // |01> <-> |10> has off-diagonal -i sin(theta/2) (since YxY|01>=+|10>, -i(+1)=-i)
                let (s, c) = (p[0] / 2.).sin_cos();
                let mask = wires[0] | wires[1];
                for i in 0..self.0.len() {
                    let j = i ^ mask;
                    if i < j {
                        let same_parity = (i & wires[0] != 0) == (i & wires[1] != 0);
                        let off = if same_parity { C(0., s) } else { C(0., -s) };
                        let (u, v) = (self.0[i], self.0[j]);
                        self.0[i] = C(c, 0.) * u + off * v;
                        self.0[j] = off * u + C(c, 0.) * v;
                    }
                }
                return;
            }
            Rzz => {
                for (i, x) in self.0.iter_mut().enumerate() {
                    let odd = (i & wires[0] != 0) ^ (i & wires[1] != 0);
                    *x = *x * phase(if odd { p[0] / 2. } else { -p[0] / 2. });
                }
                return;
            }
            _ => {}
        }
        let (&target, controls) = wires.split_last().unwrap();
        let diag = |a, b| [phase(a), ZERO, ZERO, phase(b)];
        let m = match gate {
            Id => diag(0., 0.),
            X | Cx | Ccx => X_MATRIX,
            Y | Cy => [ZERO, C(0., -1.), C(0., 1.), ZERO],
            Z | Cz => diag(0., PI),
            H | Ch => [1., 1., 1., -1.].map(|x| C(x * FRAC_1_SQRT_2, 0.)),
            S => diag(0., PI / 2.),
            Sdg => diag(0., -PI / 2.),
            T => diag(0., PI / 4.),
            Tdg => diag(0., -PI / 4.),
            Sx | Csx | Sxdg => {
                let v = if gate == Sxdg { -0.5 } else { 0.5 };
                [C(0.5, v), C(0.5, -v), C(0.5, -v), C(0.5, v)]
            }
            P | Cp => diag(0., p[0]),
            Rz | Crz => diag(-p[0] / 2., p[0] / 2.),
            Rx | Crx | Ry | Cry => {
                let (s, c) = (p[0] / 2.).sin_cos();
                if matches!(gate, Ry | Cry) {
                    [C(c, 0.), C(-s, 0.), C(s, 0.), C(c, 0.)]
                } else {
                    [C(c, 0.), C(0., -s), C(0., -s), C(c, 0.)]
                }
            }
            U | Cu => {
                let (s, c) = (p[0] / 2.).sin_cos();
                let gamma = if gate == Cu { p[3] } else { 0. };
                [
                    C(c, 0.),
                    C(-s, 0.) * phase(p[2]),
                    C(s, 0.) * phase(p[1]),
                    C(c, 0.) * phase(p[1]) * phase(p[2]),
                ]
                .map(|x| x * phase(gamma))
            }
            _ => panic!("unexpected standard gate {gate:?}"),
        };
        self.mix(controls.iter().sum(), target, m);
    }

    fn ir_call(&mut self, prog: &ir::IrProgram, target: GateTarget, args: &[f64], wires: &[usize]) {
        match target {
            GateTarget::Standard(g) => self.standard(g, args, wires),
            GateTarget::User(id) => {
                let ir::GateDefKind::Composite { body } = &prog.gates[id.index()].kind else {
                    panic!("expected composite gate")
                };
                for op in body {
                    let ir::GateBodyOp::GateCall {
                        target,
                        params,
                        targets,
                        modifiers,
                        ..
                    } = op
                    else {
                        continue;
                    };
                    assert!(modifiers.is_empty());
                    self.ir_call(
                        prog,
                        *target,
                        &eval_params(prog, params, args),
                        &targets.iter().map(|t| wires[t.index()]).collect::<Vec<_>>(),
                    );
                }
            }
            _ => panic!("unexpected gate target {target:?}"),
        }
    }

    fn from_ir(ir: &ir::VerifiedIr) -> Self {
        let prog = ir.program();
        let n = prog.num_qubits as usize;
        let mut mat = Self::identity(n);
        for op in &prog.blocks[prog.entry.index()].ops {
            let Op::GateCall {
                target,
                modifiers,
                params,
                targets,
                ..
            } = op
            else {
                continue;
            };
            assert!(modifiers.is_empty());
            let wires: Vec<usize> = targets
                .iter()
                .map(|w| match w {
                    QubitOperand::Static(id) => 1 << id.index(),
                    other => panic!("unexpected operand {other:?}"),
                })
                .collect();
            mat.ir_call(prog, *target, &eval_params(prog, params, &[]), &wires);
        }
        mat
    }
}

fn eval_params(prog: &ir::IrProgram, params: &[Param], args: &[f64]) -> Vec<f64> {
    fn eval(prog: &ir::IrProgram, id: ir::ExprId, args: &[f64]) -> f64 {
        use ir::ExprNode::*;
        match &prog.exprs[id.index()] {
            Float(x, _) => *x,
            Int(x, _) => *x as f64,
            UnsignedInt(x, _) => x.as_str().parse::<f64>().unwrap(),
            Pi(_) => PI,
            GateParam(i, _) => args[i.index()],
            Unary {
                op: ir::UnaryOp::Neg,
                operand,
                ..
            } => -eval(prog, *operand, args),
            Binary { op, lhs, rhs, .. } => {
                let a = eval(prog, *lhs, args);
                let b = eval(prog, *rhs, args);
                match op {
                    ir::BinaryOp::Add => a + b,
                    ir::BinaryOp::Sub => a - b,
                    ir::BinaryOp::Mul => a * b,
                    ir::BinaryOp::Div => a / b,
                    ir::BinaryOp::Pow => a.powf(b),
                    other => panic!("unexpected binary op {other:?}"),
                }
            }
            MathCall { func, args: a, .. } => {
                let x = eval(prog, a[0], args);
                match func {
                    ir::MathFunc::Sin => x.sin(),
                    ir::MathFunc::Cos => x.cos(),
                    ir::MathFunc::Tan => x.tan(),
                    ir::MathFunc::Exp => x.exp(),
                    ir::MathFunc::Ln => x.ln(),
                    ir::MathFunc::Sqrt => x.sqrt(),
                    other => panic!("unexpected math func {other:?}"),
                }
            }
            other => panic!("unexpected expr {other:?}"),
        }
    }
    params
        .iter()
        .map(|p| match p {
            Param::Float(x) => *x,
            Param::Expr(id) => eval(prog, *id, args),
        })
        .collect()
}

fn assert_matrices_equal(actual: &Matrix, expected: &Matrix, context: &str) {
    assert_eq!(actual.0.len(), expected.0.len(), "{context}");
    let dim = (actual.0.len() as f64).sqrt() as usize;
    for (i, (a, b)) in actual.0.iter().zip(&expected.0).enumerate() {
        let diff = (a.0 - b.0).hypot(a.1 - b.1);
        assert!(
            diff < 1e-12,
            "{context}: row={} col={} got {a:?} expected {b:?} (diff={diff:.3e})",
            i % dim,
            i / dim,
        );
    }
}

fn spec_su2_companion_gphase(gate: StandardGate, args: &[f64]) -> Option<f64> {
    use StandardGate::*;
    match gate {
        U | Cu => unreachable!("multi-term corrections are emitted separately"),
        P => Some(-0.5 * args[0]),
        X | Y | Z | H => Some(-FRAC_PI_2),
        S | Sx | Ch => Some(-FRAC_PI_4),
        Sdg => Some(FRAC_PI_4),
        T => Some(-FRAC_PI_8),
        Tdg => Some(FRAC_PI_8),
        Sxdg => Some(-3.0 * FRAC_PI_4),
        Cz => Some(-PI),
        Ccx | Cswap | Csx => Some(-9.0 * FRAC_PI_8),
        Cp => Some(-0.25 * args[0]),

        GPhase | Id | Rx | Ry | Rz | Cx | Cy | Swap | Crx | Cry | Crz | Rxx | Ryy | Rzz => None,
        _ => None,
    }
}

fn lift_emit_relower(ir: &ir::VerifiedIr, convention: UGateConvention) -> ir::VerifiedIr {
    let mut lift_opts = FromIrOptions::default();
    lift_opts.u_convention = convention;
    let lifted = from_ir(ir, &lift_opts).expect("lossless lift");
    assert!(!lifted.has_phase_loss());
    let emitted = q::emit(&lifted.into_program()).expect("strict emit");
    let re = q::analyze_with_options(
        "roundtrip.qasm",
        &emitted,
        &NoopIncludeResolver,
        &q::AnalyzeOptions::strict(),
    )
    .into_verified()
    .unwrap_or_else(|diags| panic!("re-analyze failed:\n{emitted}\ndiags={diags:?}"));
    let mut lower_opts = ToIrOptions::default();
    lower_opts.u_convention = convention;
    to_ir(&re, &lower_opts).expect("re-lower")
}

#[test]
fn all_32_standard_gates_preserve_exact_unitary_matrix_on_lift_under_both_conventions() {
    let samples: [[f64; 4]; 6] = [
        [0.71, f64::MAX, 1.29, f64::MAX],
        [1e20, 0.17, -1e20, 0.23],
        [0.71, -0.37, 1.29, 0.23],
        [-7.3, 8.65, 2.13, -4.6],
        [0.0, 0.0, 0.0, 0.0],
        [PI, -PI, 2.0 * PI, -2.0 * PI],
    ];

    for gate in StandardGate::ALL {
        if gate == StandardGate::GPhase {
            continue;
        }
        let nq = gate.num_qubits();
        let np = gate.num_params();
        let sample_count = if np == 0 { 1 } else { samples.len() };

        for sample in &samples[..sample_count] {
            let args = &sample[..np];
            for convention in [UGateConvention::Qiskit, UGateConvention::SpecSu2] {
                let mut b = IrBuilder::new();
                let reg = b.add_qreg("q", nq as u32, Span::DUMMY).unwrap();
                let qubits: Vec<QubitId> = (0..nq as u32)
                    .map(|i| b.qubit(reg, i, Span::DUMMY).unwrap())
                    .collect();
                let params: Vec<Param> = args.iter().copied().map(Param::Float).collect();
                b.entry()
                    .gate(GateTarget::Standard(gate), params, &qubits, Span::DUMMY)
                    .unwrap();
                let phases = match (convention, gate) {
                    (UGateConvention::Qiskit, _) => vec![],
                    (_, StandardGate::U) => vec![-0.5 * args[1], -0.5 * args[2]],
                    (_, StandardGate::Cu) => vec![-0.25 * args[1], -0.25 * args[2], -0.5 * args[3]],
                    _ => spec_su2_companion_gphase(gate, args).into_iter().collect(),
                };
                for gp in phases {
                    b.entry()
                        .gate(
                            GateTarget::Standard(StandardGate::GPhase),
                            vec![Param::Float(gp)],
                            &[],
                            Span::DUMMY,
                        )
                        .unwrap();
                }

                let ir1 = b.build_verified(&VerifyOptions::default()).unwrap();
                let ir2 = lift_emit_relower(&ir1, convention);

                let expected = Matrix::from_ir(&ir1);
                let actual = Matrix::from_ir(&ir2);
                assert_matrices_equal(
                    &actual,
                    &expected,
                    &format!("StandardGate::{gate:?}({args:?}) under {convention:?}"),
                );
            }
        }
    }
}

#[test]
fn qelib1_spec_and_legacy_full_round_trip_preserves_every_matrix_element() {
    let samples = [0.71, -0.37, 1.29, 0.23];
    for library in [q::Qelib1::Spec, q::Qelib1::QiskitLegacy] {
        let opts_q = q::AnalyzeOptions::strict().with_qelib1(library);
        let header = r#"OPENQASM 2.0; include "qelib1.inc";"#;
        let catalog = q::analyze_with_options("cat.qasm", header, &NoopIncludeResolver, &opts_q)
            .into_verified()
            .unwrap();

        for gate in catalog.gates() {
            let n = gate.num_qubits();
            let name = gate.name();
            let targets = (0..n)
                .map(|i| format!("q[{i}]"))
                .collect::<Vec<_>>()
                .join(",");
            let args = &samples[..gate.num_params()];
            let params = if args.is_empty() {
                String::new()
            } else {
                format!(
                    "({})",
                    args.iter()
                        .map(ToString::to_string)
                        .collect::<Vec<_>>()
                        .join(",")
                )
            };
            let src = format!("{header} qreg q[{n}]; {name}{params} {targets};");
            let verified =
                q::analyze_with_options("test.qasm", &src, &NoopIncludeResolver, &opts_q)
                    .into_verified()
                    .unwrap();

            for convention in [UGateConvention::Qiskit, UGateConvention::SpecSu2] {
                // With StdlibRecognition::None, EVERY gate in BOTH headers must round-trip
                // losslessly with exact full-unitary matrix equality under BOTH conventions!
                let mut lower_opts = ToIrOptions::default();
                lower_opts.u_convention = convention;
                lower_opts.recognize_stdlib = StdlibRecognition::None;
                let ir1 = to_ir(&verified, &lower_opts).unwrap();
                let ir2 = lift_emit_relower(&ir1, convention);
                assert_matrices_equal(
                    &Matrix::from_ir(&ir2),
                    &Matrix::from_ir(&ir1),
                    &format!("qelib1({library:?}) {name} None/{convention:?}"),
                );
            }

            // Under SpecSu2 + VerifiedQelib1, all 23 Spec gates and 41/42 Legacy gates
            // round-trip losslessly with exact full-unitary equality; Legacy `rxx` carries
            // an extra -1 (e^{-i pi}) global phase relative to exact StandardGate::Rxx.
            let mut spec_rec = ToIrOptions::default();
            spec_rec.u_convention = UGateConvention::SpecSu2;
            spec_rec.recognize_stdlib = StdlibRecognition::VerifiedQelib1;
            let ir_rec = to_ir(&verified, &spec_rec).unwrap();
            if library == q::Qelib1::QiskitLegacy && name == "rxx" {
                let mut lopts = FromIrOptions::default();
                lopts.u_convention = UGateConvention::SpecSu2;
                assert!(from_ir(&ir_rec, &lopts).is_err());
                lopts.drop_uncontrolled_gphase = true;
                let lossy = from_ir(&ir_rec, &lopts).unwrap();
                assert!(lossy.has_phase_loss());
            } else {
                let ir_rec2 = lift_emit_relower(&ir_rec, UGateConvention::SpecSu2);
                assert_matrices_equal(
                    &Matrix::from_ir(&ir_rec2),
                    &Matrix::from_ir(&ir_rec),
                    &format!("qelib1({library:?}) {name} VerifiedQelib1/SpecSu2"),
                );
            }
        }
    }
}

#[test]
fn controlled_relative_phase_is_preserved_in_superposition_interference() {
    // H c; Cu(pi, 0, pi, pi/2) c, t; H c;
    // On |00>, H c gives (|00> + |10>)/sqrt(2), Cu applies i*X on |1> -> (|00> + i|11>)/sqrt(2).
    // Dropping gamma would give (|00> + |11>)/sqrt(2), changing observable interference!
    for convention in [UGateConvention::Qiskit, UGateConvention::SpecSu2] {
        let mut b = IrBuilder::new();
        let reg = b.add_qreg("q", 2, Span::DUMMY).unwrap();
        let c = b.qubit(reg, 0, Span::DUMMY).unwrap();
        let t = b.qubit(reg, 1, Span::DUMMY).unwrap();
        b.entry()
            .gate(
                GateTarget::Standard(StandardGate::H),
                vec![],
                &[c],
                Span::DUMMY,
            )
            .unwrap()
            .gate(
                GateTarget::Standard(StandardGate::Cu),
                vec![
                    Param::Float(PI),
                    Param::Float(0.0),
                    Param::Float(PI),
                    Param::Float(FRAC_PI_2),
                ],
                &[c, t],
                Span::DUMMY,
            )
            .unwrap()
            .gate(
                GateTarget::Standard(StandardGate::H),
                vec![],
                &[c],
                Span::DUMMY,
            )
            .unwrap();
        if convention == UGateConvention::SpecSu2 {
            // Compensate the SpecSu2 natural phases of H (2 * -pi/2 = -pi) and Cu (-pi/4 - pi/4 = -pi/2).
            b.entry()
                .gate(
                    GateTarget::Standard(StandardGate::GPhase),
                    vec![Param::Float(-PI - FRAC_PI_2)],
                    &[],
                    Span::DUMMY,
                )
                .unwrap();
        }
        let ir1 = b.build_verified(&VerifyOptions::default()).unwrap();
        let ir2 = lift_emit_relower(&ir1, convention);
        assert_matrices_equal(
            &Matrix::from_ir(&ir2),
            &Matrix::from_ir(&ir1),
            &format!("controlled relative phase interference under {convention:?}"),
        );
    }
}

#[test]
fn symbolic_gate_bodies_cancel_phase_and_round_trip_under_spec_su2() {
    for src in [
        r#"
OPENQASM 2.0;
gate g(t) a { U(sqrt(1/2), sin(t)^2, -cos(t)) a; }
qreg q[1];
g(0.73) q[0];
g(-1.91) q[0];
"#,
        r#"
OPENQASM 2.0;
include "qelib1.inc";
gate wrap(a,b,c) x,y {
    cu3(c,a,b) y,x;
    rz(b) y;
    h x;
    cx x,y;
}
qreg q[2];
wrap(0.41, -1.17, 2.03) q[0], q[1];
"#,
    ] {
        let analyzed = q::analyze_with_options(
            "sym.qasm",
            src,
            &NoopIncludeResolver,
            &q::AnalyzeOptions::strict(),
        )
        .into_verified()
        .unwrap();

        for recognition in [StdlibRecognition::None, StdlibRecognition::VerifiedQelib1] {
            let mut lower_opts = ToIrOptions::default();
            lower_opts.u_convention = UGateConvention::SpecSu2;
            lower_opts.recognize_stdlib = recognition;
            let ir1 = to_ir(&analyzed, &lower_opts).unwrap();
            let ir2 = lift_emit_relower(&ir1, UGateConvention::SpecSu2);
            assert_matrices_equal(
                &Matrix::from_ir(&ir2),
                &Matrix::from_ir(&ir1),
                &format!("symbolic SpecSu2/{recognition:?}"),
            );
        }
    }
}

#[test]
fn deterministic_random_small_circuits_round_trip_semantically_and_by_matrix() {
    let mut seed = 0x9e37_79b9_7f4a_7c15u64;
    let mut next_u64 = || {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed
    };

    let fixed_1q = ["h", "x", "y", "z", "s", "sdg", "t", "tdg"];
    let rot_1q = ["rx", "ry", "rz", "u1"];
    let two_q = ["cx", "cz", "cy", "ch"];

    // 1. 40 pure-unitary random circuits (1..=3 qubits): compare full complex unitary matrices!
    for case in 0..40 {
        let nq = (next_u64() % 3 + 1) as usize;
        let ops = (next_u64() % 12 + 4) as usize;
        let mut src = format!(
            "OPENQASM 2.0;\ninclude \"qelib1.inc\";\ngate custom(a) p {{ U(a, a/2, -a/3) p; }}\nqreg q[{nq}];\n"
        );
        for _ in 0..ops {
            let q0 = (next_u64() as usize) % nq;
            let q1 = (q0 + 1) % nq;
            let angle = ((next_u64() % 2000) as f64 - 1000.0) / 317.0;
            match next_u64() % 6 {
                0 => {
                    let g = fixed_1q[(next_u64() as usize) % fixed_1q.len()];
                    src.push_str(&format!("{g} q[{q0}];\n"));
                }
                1 => {
                    let g = rot_1q[(next_u64() as usize) % rot_1q.len()];
                    src.push_str(&format!("{g}({angle}) q[{q0}];\n"));
                }
                2 => {
                    let a = ((next_u64() % 1000) as f64 - 500.0) / 211.0;
                    let b = ((next_u64() % 1000) as f64 - 500.0) / 197.0;
                    src.push_str(&format!("U({angle}, {a}, {b}) q[{q0}];\n"));
                }
                3 => {
                    src.push_str(&format!("custom({angle}) q[{q0}];\n"));
                }
                4 if nq >= 2 => {
                    let g = two_q[(next_u64() as usize) % two_q.len()];
                    src.push_str(&format!("{g} q[{q0}], q[{q1}];\n"));
                }
                _ if nq >= 2 => {
                    src.push_str(&format!("CX q[{q0}], q[{q1}];\n"));
                }
                _ => {
                    src.push_str(&format!("h q[{q0}];\n"));
                }
            }
        }

        let analyzed = q::analyze_with_options(
            "rand.qasm",
            &src,
            &NoopIncludeResolver,
            &q::AnalyzeOptions::strict(),
        )
        .into_verified()
        .unwrap();

        for convention in [UGateConvention::Qiskit, UGateConvention::SpecSu2] {
            let mut lopts = ToIrOptions::default();
            lopts.u_convention = convention;
            let ir1 = to_ir(&analyzed, &lopts).unwrap();
            let ir2 = lift_emit_relower(&ir1, convention);
            assert_matrices_equal(
                &Matrix::from_ir(&ir2),
                &Matrix::from_ir(&ir1),
                &format!("random unitary case={case} {convention:?}"),
            );
        }
    }

    // 2. 20 mixed dynamic circuits (barriers, resets, measurements, conditional ops):
    //    verify capabilities, profile, register layout, and re-lowered op structure match!
    for case in 0..20 {
        let nq = (next_u64() % 3 + 2) as usize;
        let mut src =
            format!("OPENQASM 2.0;\ninclude \"qelib1.inc\";\nqreg q[{nq}];\ncreg c[{nq}];\n");
        for _ in 0..8 {
            let q0 = (next_u64() as usize) % nq;
            let q1 = (q0 + 1) % nq;
            let k = next_u64() % (1u64 << nq);
            match next_u64() % 6 {
                0 => src.push_str(&format!("h q[{q0}];\n")),
                1 => src.push_str(&format!("CX q[{q0}], q[{q1}];\n")),
                2 => src.push_str("barrier q;\n"),
                3 => src.push_str(&format!("reset q[{q0}];\n")),
                4 => src.push_str(&format!("if (c == {k}) x q[{q0}];\n")),
                _ => src.push_str(&format!("if (c == {k}) measure q -> c;\n")),
            }
        }
        src.push_str("measure q -> c;\n");

        let analyzed = q::analyze_with_options(
            "dyn.qasm",
            &src,
            &NoopIncludeResolver,
            &q::AnalyzeOptions::strict(),
        )
        .into_verified()
        .unwrap();

        for convention in [UGateConvention::Qiskit, UGateConvention::SpecSu2] {
            let mut lopts = ToIrOptions::default();
            lopts.u_convention = convention;
            let ir1 = to_ir(&analyzed, &lopts).unwrap();
            let ir2 = lift_emit_relower(&ir1, convention);
            assert_eq!(
                ir1.profile(),
                ir2.profile(),
                "profile mismatch on dynamic case={case} {convention:?}"
            );
            assert_eq!(
                ir1.capabilities(),
                ir2.capabilities(),
                "capabilities mismatch on dynamic case={case} {convention:?}"
            );
            assert_eq!(ir1.num_qubits(), ir2.num_qubits());
            assert_eq!(ir1.vars().len(), ir2.vars().len());
            assert_eq!(
                ir1.block(ir1.entry()).unwrap().ops.len(),
                ir2.block(ir2.entry()).unwrap().ops.len()
            );
        }
    }
}

fn universal(ir: &ir::VerifiedIr) -> ir::VerifiedIr {
    let mut options = ir::InlineOptions::default();
    options.basis = ir::InlineBasis::UniversalUCx;
    let result = ir::inline_gates(ir, &options).unwrap();
    assert!(result.gates().is_empty());
    for op in &result.block(result.entry()).unwrap().ops {
        assert!(
            matches!(op, Op::GateCall {
            target: GateTarget::Standard(StandardGate::U | StandardGate::Cx | StandardGate::GPhase),
            modifiers, ..
        } if modifiers.is_empty()),
            "{op:?}"
        );
    }
    result
}

fn check_universal(gate: StandardGate, args: &[f64], controls: &[bool], inverse: bool) {
    let n = gate.num_qubits();
    let width = n + controls.len();
    let mut builder = IrBuilder::new();
    if width > 0 {
        builder.add_qreg("q", width as u32, Span::DUMMY).unwrap();
    }
    let wire = |i: usize| QubitOperand::Static(QubitId::new(i as u32));
    let mut modifiers = Vec::new();
    if !controls.is_empty() {
        modifiers.push(ir::Modifier::Controls(
            controls
                .iter()
                .enumerate()
                .map(|(i, &value)| ir::Control::new(wire(n + i), value))
                .collect(),
        ));
    }
    if inverse {
        modifiers.push(ir::Modifier::Inv);
    }
    builder
        .entry()
        .push(Op::GateCall {
            target: GateTarget::Standard(gate),
            params: args.iter().copied().map(Param::Float).collect(),
            targets: (0..n).map(wire).collect(),
            modifiers,
            span: Span::DUMMY,
        })
        .unwrap();
    let original = builder.build_verified(&VerifyOptions::default()).unwrap();
    let actual = Matrix::from_ir(&universal(&original));

    // Controls occupy the high bits. Replace exactly one diagonal block of
    // the identity with the bare matrix or its conjugate transpose.
    let mut bare = Matrix::identity(n);
    bare.standard(gate, args, &(0..n).map(|i| 1 << i).collect::<Vec<_>>());
    let mut expected = Matrix::identity(width);
    let offset: usize = controls
        .iter()
        .enumerate()
        .map(|(i, &value)| usize::from(value) << (n + i))
        .sum();
    let dim = 1 << n;
    for col in 0..dim {
        for row in 0..dim {
            let z = if inverse {
                let C(re, im) = bare.0[row * dim + col];
                C(re, -im)
            } else {
                bare.0[col * dim + row]
            };
            expected.0[((offset + col) << width) + offset + row] = z;
        }
    }
    assert_matrices_equal(
        &actual,
        &expected,
        &format!("{gate:?}({args:?}) controls={controls:?} inverse={inverse}"),
    );
}

#[test]
fn universal_decomposition_preserves_all_33_gates_and_their_adjoints() {
    use StandardGate::*;
    assert_eq!(StandardGate::ALL.len(), 33);
    for gate in StandardGate::ALL {
        let samples = [
            [0.71, -0.37, 1.29, 0.23],
            [-7.3, 8.65, 2.13, -4.6],
            [0.; 4],
            [PI, -PI, 2. * PI, -2. * PI],
            [2. * PI, 0., 0., 0.],
            [0.71, 1e20, 1.29, 0.23],
            [1e20, -0.37, 1.29, 0.23],
            [-0.53, 0.17, -1e20, 1e20],
        ];
        let count = if gate.num_params() == 0 {
            1
        } else {
            samples.len()
        };
        for sample in &samples[..count] {
            let args = &sample[..gate.num_params()];
            for inverse in [false, true] {
                check_universal(gate, args, &[], inverse);
                if !matches!(gate, Ccx | Cswap) {
                    for positive in [false, true] {
                        check_universal(gate, args, &[positive], inverse);
                    }
                }
                if gate == Id {
                    check_universal(gate, args, &[false, true, false], inverse);
                }
                if matches!(gate, GPhase | Id | X | Y | Z) {
                    for controls in [[false, false], [true, false], [false, true], [true, true]] {
                        check_universal(gate, args, &controls, inverse);
                    }
                }
            }
        }
    }
}

#[test]
fn inline_qasm2_composites_round_trip_and_control_the_full_source_phase() {
    let src = "OPENQASM 2.0;
        gate inner(t,p,l) a { U(t,p,l) a; }
        gate outer(t,p) a { inner(t,p,-t/2) a; }
        qreg q[2];
        U(pi/2,0,0) q[0];
        outer(0.74,-1.17) q[1];
        U(-pi/2,0,0) q[0];";
    let analyzed = q::analyze_with_options(
        "inline.qasm",
        src,
        &NoopIncludeResolver,
        &q::AnalyzeOptions::strict(),
    )
    .into_verified()
    .unwrap();
    for convention in [UGateConvention::Qiskit, UGateConvention::SpecSu2] {
        let mut opts = ToIrOptions::default();
        opts.u_convention = convention;
        let original = to_ir(&analyzed, &opts).unwrap();
        let inlined = universal(&original);
        let roundtrip = lift_emit_relower(&inlined, convention);
        for actual in [&inlined, &roundtrip] {
            assert_matrices_equal(
                &Matrix::from_ir(actual),
                &Matrix::from_ir(&original),
                &format!("inline {convention:?}"),
            );
        }

        let gamma = match convention {
            UGateConvention::Qiskit => 0.,
            UGateConvention::SpecSu2 => -0.5 * (-1.17 - 0.37),
        };
        for positive in [false, true] {
            let mut program = original.program().clone();
            let control = QubitOperand::Static(QubitId::new(0));
            for op in &mut program.blocks[program.entry.index()].ops {
                if let Op::GateCall {
                    target: GateTarget::User(_),
                    modifiers,
                    ..
                } = op
                {
                    modifiers.push(ir::Modifier::Controls(vec![ir::Control::new(
                        control, positive,
                    )]));
                }
            }
            let controlled = program.verify(&VerifyOptions::default()).unwrap();
            let mut expected = Matrix::identity(2);
            expected.standard(StandardGate::Ry, &[FRAC_PI_2], &[1]);
            if !positive {
                expected.standard(StandardGate::X, &[], &[1]);
            }
            expected.standard(StandardGate::Cu, &[0.74, -1.17, -0.37, gamma], &[1, 2]);
            if !positive {
                expected.standard(StandardGate::X, &[], &[1]);
            }
            expected.standard(StandardGate::Ry, &[-FRAC_PI_2], &[1]);
            assert_matrices_equal(
                &Matrix::from_ir(&universal(&controlled)),
                &expected,
                &format!("controlled {convention:?} positive={positive}"),
            );
        }
    }
}

#[test]
fn large_rz_angles_do_not_round_away_the_phase_correction() {
    for angle in [1e20, -1e20] {
        let mut b = IrBuilder::new();
        let reg = b.add_qreg("q", 1, Span::DUMMY).unwrap();
        let q = b.qubit(reg, 0, Span::DUMMY).unwrap();
        b.entry()
            .gate(
                GateTarget::Standard(StandardGate::Rz),
                vec![Param::Float(angle)],
                &[q],
                Span::DUMMY,
            )
            .unwrap();
        let original = b.build_verified(&VerifyOptions::default()).unwrap();
        let expected = Matrix::from_ir(&original);
        for actual in [
            universal(&original),
            lift_emit_relower(&original, UGateConvention::Qiskit),
        ] {
            assert_matrices_equal(&Matrix::from_ir(&actual), &expected, "large Rz");
        }
    }
}

#[test]
fn spec_symbolic_u_keeps_both_half_phases_after_binding() {
    let src = "OPENQASM 2.0; gate g(a,b) q { U(0.71,a,b) q; } qreg q[1]; g(1.0e20,1.29) q;";
    let analyzed = q::analyze_with_options(
        "sym.qasm",
        src,
        &NoopIncludeResolver,
        &q::AnalyzeOptions::strict(),
    )
    .into_verified()
    .unwrap();
    let mut options = ToIrOptions::default();
    options.u_convention = UGateConvention::SpecSu2;
    let ir = to_ir(&analyzed, &options).unwrap();
    let mut expected = Matrix::identity(1);
    expected.standard(StandardGate::U, &[0.71, 1e20, 1.29], &[1]);
    for angle in [-0.5e20, -0.645] {
        expected.standard(StandardGate::GPhase, &[angle], &[]);
    }
    let relowered = lift_emit_relower(&ir, options.u_convention);
    for program in [&ir, &relowered] {
        assert_matrices_equal(&Matrix::from_ir(program), &expected, "symbolic U");
        let flat = ir::inline_gates(program, &ir::InlineOptions::default()).unwrap();
        assert_matrices_equal(&Matrix::from_ir(&flat), &expected, "inlined symbolic U");
    }
}
