//! Compare full unitaries, including global phase. The reference interpreter
//! follows resolved qelib1 calls down to the two OpenQASM primitives.
use qasmkit_common::NoopIncludeResolver;
use qasmkit_ir as ir;
use qasmkit_qasm2 as q;
use qasmkit_qasm2::{StdlibRecognition, ToIrOptions, UGateConvention, to_ir};
use std::f64::consts::{FRAC_1_SQRT_2, PI};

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

// Each column starts in one computational basis state. Only the low
// (row) bits are addressed by the gates, so columns never mix.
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

    fn source(
        &mut self,
        prog: &q::VerifiedProgram,
        gate: &q::GateSymbol,
        args: &[f64],
        wires: &[usize],
        convention: UGateConvention,
    ) {
        use q::ResolvedGateOp::*;
        let q::GateKind::User { body, .. } = gate.kind() else {
            panic!()
        };
        let eval = |e: &q::GateExpr| e.evaluate(args).unwrap();
        for op in body {
            match op {
                UGate {
                    theta,
                    phi,
                    lambda,
                    target,
                    ..
                } => {
                    let (s, c) = (eval(theta) / 2.).sin_cos();
                    let (p, l) = (eval(phi), eval(lambda));
                    // Evaluate the Euler matrix directly for each convention.
                    let (a, b) = match convention {
                        UGateConvention::Qiskit => (0., l),
                        UGateConvention::SpecSu2 => (-(p + l) / 2., (l - p) / 2.),
                    };
                    self.mix(
                        0,
                        wires[target.index()],
                        [
                            C(c, 0.) * phase(a),
                            C(-s, 0.) * phase(b),
                            C(s, 0.) * phase(p + a),
                            C(c, 0.) * phase(p + b),
                        ],
                    );
                }
                CxGate {
                    control, target, ..
                } => self.mix(wires[control.index()], wires[target.index()], X_MATRIX),
                GateCall {
                    gate,
                    params,
                    qubits,
                    ..
                } => self.source(
                    prog,
                    prog.gate(*gate).unwrap(),
                    &params.iter().map(eval).collect::<Vec<_>>(),
                    &qubits
                        .iter()
                        .map(|id| wires[id.index()])
                        .collect::<Vec<_>>(),
                    convention,
                ),
                _ => panic!("unexpected qelib operation {op:?}"),
            }
        }
    }

    fn standard(&mut self, gate: ir::StandardGate, p: &[f64], wires: &[usize]) {
        use ir::StandardGate::*;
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
                    C(c, 0.) * phase(p[1] + p[2]),
                ]
                .map(|x| x * phase(gamma))
            }
            _ => panic!("unexpected standard gate {gate:?}"),
        };
        self.mix(controls.iter().sum(), target, m);
    }

    fn ir_call(
        &mut self,
        prog: &ir::IrProgram,
        target: ir::GateTarget,
        args: &[f64],
        wires: &[usize],
    ) {
        match target {
            ir::GateTarget::Standard(g) => self.standard(g, args, wires),
            ir::GateTarget::User(id) => {
                let ir::GateDefKind::Composite { body } = &prog.gates[id.index()].kind else {
                    panic!()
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
                        panic!()
                    };
                    assert!(modifiers.is_empty());
                    self.ir_call(
                        prog,
                        *target,
                        &values(prog, params, args),
                        &targets.iter().map(|t| wires[t.index()]).collect::<Vec<_>>(),
                    );
                }
            }
            _ => panic!("unexpected gate target {target:?}"),
        }
    }
}

fn values(prog: &ir::IrProgram, params: &[ir::Param], args: &[f64]) -> Vec<f64> {
    fn eval(prog: &ir::IrProgram, id: ir::ExprId, args: &[f64]) -> f64 {
        use ir::ExprNode::*;
        match &prog.exprs[id.index()] {
            Float(x, _) => *x,
            Int(x, _) => *x as f64,
            UnsignedInt(x, _) => x.to_u64().unwrap() as f64,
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
                    _ => panic!("unexpected operator {op:?}"),
                }
            }
            e => panic!("unexpected expression {e:?}"),
        }
    }
    params
        .iter()
        .map(|p| match p {
            ir::Param::Float(x) => *x,
            ir::Param::Expr(id) => eval(prog, *id, args),
        })
        .collect()
}

fn check_gate(
    input: &q::VerifiedProgram,
    name: &str,
    args: &[f64],
    opts: &ToIrOptions,
    library: q::Qelib1,
) {
    let gate = input.gate_by_name(name).unwrap();
    let n = gate.num_qubits();
    let mut expected = Matrix::identity(n);
    let wires: Vec<_> = (0..n).map(|i| 1 << i).collect();
    expected.source(input, gate, args, &wires, opts.u_convention);

    let lowered = to_ir(input, opts).unwrap();
    let prog = lowered.program();
    assert_eq!(prog.num_qubits as usize, n);
    let mut actual = Matrix::identity(n);
    let mut retained = false;
    for op in &prog.blocks[prog.entry.index()].ops {
        let ir::Op::GateCall {
            target,
            modifiers,
            params,
            targets,
            ..
        } = op
        else {
            panic!()
        };
        assert!(modifiers.is_empty());
        if let ir::GateTarget::User(id) = target {
            assert_eq!(prog.gates[id.index()].name, name);
            retained = true;
        }
        let wires: Vec<_> = targets
            .iter()
            .map(|wire| match wire {
                ir::QubitOperand::Static(id) => 1 << id.index(),
                _ => panic!("unexpected operand {wire:?}"),
            })
            .collect();
        actual.ir_call(prog, *target, &values(prog, params, &[]), &wires);
    }
    if opts.recognize_stdlib == StdlibRecognition::None
        || matches!(name, "rccx" | "rc3x" | "c3x" | "c3sqrtx" | "c4x")
    {
        assert!(retained, "{name} should be preserved");
    } else {
        assert!(!retained, "{name} should be recognized");
    }
    for (i, (a, b)) in actual.0.iter().zip(&expected.0).enumerate() {
        assert!(
            (a.0 - b.0).hypot(a.1 - b.1) < 1e-12,
            "{library:?} {name}{args:?} {:?} {:?} row={} column={} got {a:?} expected {b:?}",
            opts.u_convention,
            opts.recognize_stdlib,
            i % (1 << n),
            i >> n
        );
    }
}

#[test]
fn embedded_gates_preserve_every_matrix_element() {
    for (library, count) in [(q::Qelib1::Spec, 23), (q::Qelib1::QiskitLegacy, 42)] {
        let options = q::AnalyzeOptions::strict().with_qelib1(library);
        let analyze = |source: &str| {
            q::analyze_with_options("test.qasm", source, &NoopIncludeResolver, &options)
                .into_verified()
                .unwrap()
        };
        let header = r#"OPENQASM 2.0; include "qelib1.inc";"#;
        let catalog = analyze(header);
        assert_eq!(catalog.gates().len(), count);
        for gate in catalog.gates() {
            let n = gate.num_qubits();
            let name = gate.name();
            let targets = (0..n)
                .map(|i| format!("q[{i}]"))
                .collect::<Vec<_>>()
                .join(",");
            // Include angles outside a principal period to expose phase wrapping.
            for sample in [
                [0.71, -0.37, 1.29, 0.23],
                [-7.3, 8.65, 2.13, -4.6],
                [0., 0., 0., 0.],
                [PI, -PI, 2. * PI, -2. * PI],
            ] {
                let args = &sample[..gate.num_params()];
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
                let input = analyze(&format!("{header} qreg q[{n}]; {name}{params} {targets};"));
                for convention in [UGateConvention::Qiskit, UGateConvention::SpecSu2] {
                    for recognition in [StdlibRecognition::None, StdlibRecognition::VerifiedQelib1]
                    {
                        let mut opts = ToIrOptions::default();
                        opts.u_convention = convention;
                        opts.recognize_stdlib = recognition;
                        check_gate(&input, name, args, &opts, library);
                    }
                }
                if args.is_empty() {
                    break;
                }
            }
        }
    }
}
