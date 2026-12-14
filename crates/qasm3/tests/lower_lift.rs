//! Comprehensive IR lowering and lifting tests for OpenQASM 3:
//! - Full standard gate matrix across 3.0 and 3.1 (`QASM3 -> IR -> QASM3 -> IR`)
//!   verified by element-by-element full unitary matrix comparison (including global phase).
//! - Special gate paths (`U`, `cu`, `rxx`, `ryy`, `rzz`, `sxdg`, `csx`), user composite gates,
//!   and symbolic parameter expressions.
//! - Modifier combinations (`ctrl`, `negctrl`, `inv`, `pow`) in varied orders.
//! - Initialization proofs (`Q3C002`) for logical/physical qubits, branches, and partial cregs.
//! - Barrier forms and sparse physical qubit bindings.
//! - All three `LiftInput` contracts (`RequireReset`, `HostPrepared`, `ResetToZero`).
//! - IR rejection matrix (`Q3C001`) with exact diagnostic spans.
//! - Exact budget boundaries (`exact` succeeds, `exact - 1` fails with `Q3R001`).

use std::f64::consts::{FRAC_1_SQRT_2, PI};

use qasmkit_common::{SourceId, Span, Version};
use qasmkit_ir::{
    self as ir, GateTarget, IrBuilder, Modifier, Op, Param, QubitOperand, StandardGate,
    VerifyOptions,
};
use qasmkit_qasm3::{
    LiftInput, LiftOptions, LowerOptions, analyze, from_ir, from_ir_with_options, to_ir,
    to_ir_with_options,
};

// ---------------------------------------------------------------------------
// Exact full-unitary matrix evaluator (including global phase and modifiers)
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, Default)]
struct C(f64, f64);

impl C {
    fn conj(self) -> Self {
        C(self.0, -self.1)
    }
    fn norm2(self) -> f64 {
        self.0 * self.0 + self.1 * self.1
    }
    fn abs(self) -> f64 {
        self.norm2().sqrt()
    }
}

impl std::ops::Add for C {
    type Output = Self;
    fn add(self, b: Self) -> Self {
        C(self.0 + b.0, self.1 + b.1)
    }
}
impl std::ops::Sub for C {
    type Output = Self;
    fn sub(self, b: Self) -> Self {
        C(self.0 - b.0, self.1 - b.1)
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

#[derive(Clone)]
struct Matrix {
    dim: usize,
    data: Vec<C>, // row-major: data[row * dim + col]
}

impl Matrix {
    fn identity(n: usize) -> Self {
        let dim = 1 << n;
        let mut data = vec![ZERO; dim * dim];
        for i in 0..dim {
            data[i * dim + i] = ONE;
        }
        Self { dim, data }
    }

    fn mul_left(&mut self, op: &Matrix) {
        assert_eq!(self.dim, op.dim);
        let d = self.dim;
        let mut out = vec![ZERO; d * d];
        for r in 0..d {
            for k in 0..d {
                let a = op.data[r * d + k];
                if a.norm2() == 0.0 {
                    continue;
                }
                for c in 0..d {
                    out[r * d + c] = out[r * d + c] + a * self.data[k * d + c];
                }
            }
        }
        self.data = out;
    }

    fn adjoint(&self) -> Self {
        let d = self.dim;
        let mut out = vec![ZERO; d * d];
        for r in 0..d {
            for c in 0..d {
                out[r * d + c] = self.data[c * d + r].conj();
            }
        }
        Self { dim: d, data: out }
    }

    fn pow_int(&self, exp: i64) -> Self {
        let mut base = if exp < 0 {
            self.adjoint()
        } else {
            self.clone()
        };
        let mut e = exp.unsigned_abs();
        let n = self.dim.trailing_zeros() as usize;
        let mut acc = Self::identity(n);
        while e > 0 {
            if e & 1 == 1 {
                acc.mul_left(&base);
            }
            e >>= 1;
            if e > 0 {
                let b = base.clone();
                base.mul_left(&b);
            }
        }
        acc
    }

    /// Exact fractional power for 2x2 unitaries (via SU(2) axis-angle) and integer powers for larger.
    fn pow_real(&self, exp: f64) -> Self {
        if (exp - exp.round()).abs() < 1e-12 {
            return self.pow_int(exp.round() as i64);
        }
        if self.dim == 1 {
            let z = self.data[0];
            let angle = z.1.atan2(z.0) * exp;
            return Self {
                dim: 1,
                data: vec![phase(angle)],
            };
        }
        assert_eq!(
            self.dim, 2,
            "fractional power in test evaluator supports 2x2 unitaries"
        );
        let u00 = self.data[0];
        let u01 = self.data[1];
        let u10 = self.data[2];
        let u11 = self.data[3];
        let det = u00 * u11 - u01 * u10;
        let det_angle = det.1.atan2(det.0);
        let global = det_angle / 2.0;
        let inv_global = phase(-global);
        // SU(2) part: V = exp(-i global) * U = [[a, b], [-b*, a*]]
        let a = u00 * inv_global;
        let b = u01 * inv_global;
        let c = u10 * inv_global;
        let d = u11 * inv_global;
        let cos_half = ((a.0 + d.0) * 0.5).clamp(-1.0, 1.0);
        let half = cos_half.acos();
        let new_global = phase(global * exp);
        if half.abs() < 1e-12 {
            let s = new_global;
            return Self {
                dim: 2,
                data: vec![s, ZERO, ZERO, s],
            };
        }
        let sin_half = half.sin();
        // V = cos(half) I + sin(half) * K where K = (V - cos(half) I) / sin(half), K^2 = -I
        let k00 = C((a.0 - cos_half) / sin_half, a.1 / sin_half);
        let k01 = C(b.0 / sin_half, b.1 / sin_half);
        let k10 = C(c.0 / sin_half, c.1 / sin_half);
        let k11 = C((d.0 - cos_half) / sin_half, d.1 / sin_half);
        let (ns, nc) = (half * exp).sin_cos();
        let data = vec![
            (C(nc, 0.) + C(ns, 0.) * k00) * new_global,
            (C(ns, 0.) * k01) * new_global,
            (C(ns, 0.) * k10) * new_global,
            (C(nc, 0.) + C(ns, 0.) * k11) * new_global,
        ];
        Self { dim: 2, data }
    }

    fn mix(&mut self, controls: usize, flip: usize, [a, b, c, d]: [C; 4]) {
        let dim = self.dim;
        for row in 0..dim {
            let row2 = row ^ flip;
            if row < row2 && row & controls == controls {
                for col in 0..dim {
                    let u = self.data[row * dim + col];
                    let v = self.data[row2 * dim + col];
                    self.data[row * dim + col] = a * u + b * v;
                    self.data[row2 * dim + col] = c * u + d * v;
                }
            }
        }
    }

    fn standard(&mut self, gate: StandardGate, p: &[f64], wires: &[usize]) {
        use StandardGate::*;
        let dim = self.dim;
        match gate {
            GPhase => {
                for x in &mut self.data {
                    *x = *x * phase(p[0]);
                }
                return;
            }
            Swap | Cswap => {
                let mask = wires[wires.len() - 2] | wires[wires.len() - 1];
                for row in 0..dim {
                    if row & mask == wires[wires.len() - 1] && (gate == Swap || row & wires[0] != 0)
                    {
                        let row2 = row ^ mask;
                        for col in 0..dim {
                            self.data.swap(row * dim + col, row2 * dim + col);
                        }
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
                let (s, c) = (p[0] / 2.).sin_cos();
                let mask = wires[0] | wires[1];
                for row in 0..dim {
                    let row2 = row ^ mask;
                    if row < row2 {
                        let same_parity = (row & wires[0] != 0) == (row & wires[1] != 0);
                        let off = if same_parity { C(0., s) } else { C(0., -s) };
                        for col in 0..dim {
                            let u = self.data[row * dim + col];
                            let v = self.data[row2 * dim + col];
                            self.data[row * dim + col] = C(c, 0.) * u + off * v;
                            self.data[row2 * dim + col] = off * u + C(c, 0.) * v;
                        }
                    }
                }
                return;
            }
            Rzz => {
                for row in 0..dim {
                    let odd = (row & wires[0] != 0) ^ (row & wires[1] != 0);
                    let ph = phase(if odd { p[0] / 2. } else { -p[0] / 2. });
                    for col in 0..dim {
                        self.data[row * dim + col] = self.data[row * dim + col] * ph;
                    }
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

    fn apply_sub_unitary(
        &mut self,
        sub: &Matrix,
        ctrl_mask: usize,
        ctrl_val: usize,
        target_wires: &[usize],
    ) {
        let k = target_wires.len();
        let sub_dim = 1 << k;
        assert_eq!(sub.dim, sub_dim);
        let dim = self.dim;
        let target_mask: usize = target_wires.iter().copied().sum();
        let mut next = self.data.clone();
        for base in 0..dim {
            if base & target_mask != 0 {
                continue;
            }
            if base & ctrl_mask != ctrl_val {
                continue;
            }
            // Map local index 0..sub_dim to global row index.
            let mut rows = vec![0usize; sub_dim];
            for (local, row_slot) in rows.iter_mut().enumerate() {
                let mut g = base;
                for (bit, &w) in target_wires.iter().enumerate() {
                    if (local >> bit) & 1 != 0 {
                        g |= w;
                    }
                }
                *row_slot = g;
            }
            for col in 0..dim {
                for (r_loc, &r_row) in rows.iter().enumerate() {
                    let mut sum = ZERO;
                    for (k_loc, &k_row) in rows.iter().enumerate() {
                        sum =
                            sum + sub.data[r_loc * sub_dim + k_loc] * self.data[k_row * dim + col];
                    }
                    next[r_row * dim + col] = sum;
                }
            }
        }
        self.data = next;
    }

    fn ir_call_modified<Q: std::fmt::Debug>(
        &mut self,
        prog: &ir::IrProgram,
        target: GateTarget,
        modifiers: &[Modifier<Q>],
        args: &[f64],
        target_wires: &[usize],
        wire_of: &dyn Fn(&Q) -> usize,
    ) {
        if modifiers.is_empty() {
            self.ir_call(prog, target, args, target_wires);
            return;
        }
        // Build the modified operator on the combined set of target + control wires.
        // Modifiers are ordered outermost-first.
        match &modifiers[0] {
            Modifier::Inv => {
                // Build matrix for inner modifiers on the wires involved, then invert.
                let mut all_wires: Vec<usize> = Vec::new();
                collect_modifier_wires(&modifiers[1..], wire_of, &mut all_wires);
                all_wires.extend_from_slice(target_wires);
                let mut sub = Matrix::identity(all_wires.len());
                let idx = |w: usize| all_wires.iter().position(|&x| x == w).unwrap();
                let local_targets: Vec<usize> = target_wires.iter().map(|&w| 1 << idx(w)).collect();
                sub.ir_call_modified(prog, target, &modifiers[1..], args, &local_targets, &|q| {
                    1 << idx(wire_of(q))
                });
                let inv = sub.adjoint();
                self.apply_sub_unitary(&inv, 0, 0, &all_wires);
            }
            Modifier::Pow(param) => {
                let exp = eval_param(prog, *param, args);
                let mut all_wires: Vec<usize> = Vec::new();
                collect_modifier_wires(&modifiers[1..], wire_of, &mut all_wires);
                all_wires.extend_from_slice(target_wires);
                let mut sub = Matrix::identity(all_wires.len());
                let idx = |w: usize| all_wires.iter().position(|&x| x == w).unwrap();
                let local_targets: Vec<usize> = target_wires.iter().map(|&w| 1 << idx(w)).collect();
                sub.ir_call_modified(prog, target, &modifiers[1..], args, &local_targets, &|q| {
                    1 << idx(wire_of(q))
                });
                let powered = sub.pow_real(exp);
                self.apply_sub_unitary(&powered, 0, 0, &all_wires);
            }
            Modifier::Controls(group) => {
                let mut all_inner: Vec<usize> = Vec::new();
                collect_modifier_wires(&modifiers[1..], wire_of, &mut all_inner);
                all_inner.extend_from_slice(target_wires);
                let mut sub = Matrix::identity(all_inner.len());
                let idx = |w: usize| all_inner.iter().position(|&x| x == w).unwrap();
                let local_targets: Vec<usize> = target_wires.iter().map(|&w| 1 << idx(w)).collect();
                sub.ir_call_modified(prog, target, &modifiers[1..], args, &local_targets, &|q| {
                    1 << idx(wire_of(q))
                });
                let mut ctrl_mask = 0usize;
                let mut ctrl_val = 0usize;
                for c in group {
                    let w = wire_of(&c.qubit);
                    ctrl_mask |= w;
                    if c.value {
                        ctrl_val |= w;
                    }
                }
                self.apply_sub_unitary(&sub, ctrl_mask, ctrl_val, &all_inner);
            }
            other => panic!("unexpected IR modifier {other:?}"),
        }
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
                    let body_targets: Vec<usize> =
                        targets.iter().map(|t| wires[t.index()]).collect();
                    self.ir_call_modified(
                        prog,
                        *target,
                        modifiers,
                        &eval_params(prog, params, args),
                        &body_targets,
                        &|q| wires[q.index()],
                    );
                }
            }
            other => panic!("unexpected gate target {other:?}"),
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
            let wires: Vec<usize> = targets
                .iter()
                .map(|w| match w {
                    QubitOperand::Static(id) => 1 << id.index(),
                    other => panic!("unexpected operand {other:?}"),
                })
                .collect();
            mat.ir_call_modified(
                prog,
                *target,
                modifiers,
                &eval_params(prog, params, &[]),
                &wires,
                &|q| match q {
                    QubitOperand::Static(id) => 1 << id.index(),
                    other => panic!("unexpected control operand {other:?}"),
                },
            );
        }
        mat
    }

    fn assert_close(&self, other: &Self, context: &str) {
        assert_eq!(self.dim, other.dim, "{context}: matrix dimension mismatch");
        let mut max_err = 0.0_f64;
        for (a, b) in self.data.iter().zip(&other.data) {
            max_err = max_err.max((*a - *b).abs());
        }
        assert!(
            max_err < 1e-9,
            "{context}: unitary mismatch (max_err={max_err:.3e})"
        );
    }
}

fn collect_modifier_wires<Q>(
    modifiers: &[Modifier<Q>],
    wire_of: &dyn Fn(&Q) -> usize,
    out: &mut Vec<usize>,
) {
    for m in modifiers {
        if let Modifier::Controls(group) = m {
            for c in group {
                out.push(wire_of(&c.qubit));
            }
        }
    }
}

fn eval_param(prog: &ir::IrProgram, param: Param, args: &[f64]) -> f64 {
    match param {
        Param::Float(x) => x,
        Param::Expr(id) => eval_expr(prog, id, args),
    }
}

fn eval_params(prog: &ir::IrProgram, params: &[Param], args: &[f64]) -> Vec<f64> {
    params.iter().map(|&p| eval_param(prog, p, args)).collect()
}

fn eval_expr(prog: &ir::IrProgram, id: ir::ExprId, args: &[f64]) -> f64 {
    use ir::ExprNode::*;
    match &prog.exprs[id.index()] {
        Float(x, _) => *x,
        Int(x, _) => *x as f64,
        UnsignedInt(x, _) => x.as_str().parse::<f64>().unwrap(),
        Pi(_) => PI,
        GateParam(i, _) => args[i.index()],
        Unary { op, operand, .. } => {
            let x = eval_expr(prog, *operand, args);
            match op {
                ir::UnaryOp::Neg => -x,
                other => panic!("unsupported unary op {other:?}"),
            }
        }
        Binary { op, lhs, rhs, .. } => {
            let a = eval_expr(prog, *lhs, args);
            let b = eval_expr(prog, *rhs, args);
            match op {
                ir::BinaryOp::Add => a + b,
                ir::BinaryOp::Sub => a - b,
                ir::BinaryOp::Mul => a * b,
                ir::BinaryOp::Div => a / b,
                ir::BinaryOp::Pow => a.powf(b),
                other => panic!("unsupported binary op {other:?}"),
            }
        }
        MathCall {
            func,
            args: call_args,
            ..
        } => {
            let values: Vec<f64> = call_args
                .iter()
                .map(|arg| eval_expr(prog, *arg, args))
                .collect();
            match func {
                ir::MathFunc::Sin => values[0].sin(),
                ir::MathFunc::Cos => values[0].cos(),
                ir::MathFunc::Tan => values[0].tan(),
                ir::MathFunc::Exp => values[0].exp(),
                ir::MathFunc::Ln => values[0].ln(),
                ir::MathFunc::Sqrt => values[0].sqrt(),
                ir::MathFunc::ArcSin => values[0].asin(),
                ir::MathFunc::ArcCos => values[0].acos(),
                ir::MathFunc::ArcTan => values[0].atan(),
                ir::MathFunc::Abs => values[0].abs(),
                ir::MathFunc::Ceiling => values[0].ceil(),
                ir::MathFunc::Floor => values[0].floor(),
                ir::MathFunc::Mod => values[0].rem_euclid(values[1]),
                other => panic!("unsupported math function {other:?}"),
            }
        }
        other => panic!("unsupported IR expr {other:?}"),
    }
}

fn roundtrip_and_check_unitary(src: &str, version: Version, label: &str) {
    let out1 = analyze("rt1.qasm", src);
    let ver1 = out1
        .verified()
        .unwrap_or_else(|| panic!("{label}: initial analysis failed: {:?}", out1.diagnostics));
    let ir1 = to_ir(ver1).unwrap_or_else(|e| panic!("{label}: initial to_ir failed: {e:?}"));
    let m1 = Matrix::from_ir(&ir1);

    let lifted = from_ir_with_options(
        &ir1,
        &LiftOptions {
            version,
            input: LiftInput::RequireReset,
            ..Default::default()
        },
    )
    .unwrap_or_else(|e| panic!("{label}: from_ir failed: {e:?}"));

    let out2 = analyze("rt2.qasm", &lifted);
    let ver2 = out2.verified().unwrap_or_else(|| {
        panic!(
            "{label}: lifted analysis failed: {:?}\n{lifted}",
            out2.diagnostics
        )
    });
    let ir2 =
        to_ir(ver2).unwrap_or_else(|e| panic!("{label}: second to_ir failed: {e:?}\n{lifted}"));
    let m2 = Matrix::from_ir(&ir2);

    m1.assert_close(&m2, label);
}

fn matrix_of(src: &str) -> Matrix {
    let out = analyze("angle.qasm", src);
    let verified = out
        .verified()
        .unwrap_or_else(|| panic!("analysis failed: {:?}\n{src}", out.diagnostics));
    let ir = to_ir(verified).unwrap_or_else(|e| panic!("to_ir failed: {e:?}\n{src}"));
    Matrix::from_ir(&ir)
}

fn assert_sources_equal(left: &str, right: &str, label: &str) {
    matrix_of(left).assert_close(&matrix_of(right), label);
}

fn assert_ir_lift_roundtrip(
    target: GateTarget,
    params: Vec<Param>,
    modifiers: Vec<Modifier<QubitOperand>>,
    target_ids: &[u32],
    num_qubits: u32,
) {
    let mut b = IrBuilder::new();
    let reg = b.add_qreg("q", num_qubits, Span::DUMMY).unwrap();
    for index in 0..num_qubits {
        let qubit = b.qubit(reg, index, Span::DUMMY).unwrap();
        b.entry().reset(qubit, Span::DUMMY).unwrap();
    }
    let targets: Vec<_> = target_ids
        .iter()
        .map(|&index| QubitOperand::Static(ir::QubitId::new(index)))
        .collect();
    b.entry()
        .push(Op::GateCall {
            target,
            modifiers,
            params,
            targets,
            span: Span::DUMMY,
        })
        .unwrap();
    let ir = b.build_verified(&VerifyOptions::default()).unwrap();
    let original = Matrix::from_ir(&ir);
    let lifted = from_ir(&ir).expect("negative constant parameters are representable");
    let analyzed = analyze("lifted_angle.qasm", &lifted);
    let re_ir = to_ir(analyzed.verified().unwrap()).unwrap();
    Matrix::from_ir(&re_ir).assert_close(&original, "standard gate angle wrap");
}

// ---------------------------------------------------------------------------
// 1. Full standard gate matrix in OpenQASM 3.0 and 3.1
// ---------------------------------------------------------------------------

#[test]
fn all_standard_gates_roundtrip_exact_unitary_in_3_0_and_3_1() {
    let cases: &[(&str, usize, &str)] = &[
        // Builtin gates
        ("U", 1, "U(0.31, -0.73, 1.19) q[0];"),
        ("gphase", 1, "gphase(0.41);"),
        // 1-qubit stdgates.inc
        ("id", 1, "id q[0];"),
        ("x", 1, "x q[0];"),
        ("y", 1, "y q[0];"),
        ("z", 1, "z q[0];"),
        ("h", 1, "h q[0];"),
        ("s", 1, "s q[0];"),
        ("sdg", 1, "sdg q[0];"),
        ("t", 1, "t q[0];"),
        ("tdg", 1, "tdg q[0];"),
        ("sx", 1, "sx q[0];"),
        ("p", 1, "p(0.67) q[0];"),
        ("phase", 1, "phase(0.67) q[0];"),
        ("rx", 1, "rx(0.53) q[0];"),
        ("ry", 1, "ry(-0.81) q[0];"),
        ("rz", 1, "rz(1.13) q[0];"),
        ("u1", 1, "u1(0.47) q[0];"),
        ("u2", 1, "u2(0.29, -0.61) q[0];"),
        ("u3", 1, "u3(0.37, 0.59, -0.83) q[0];"),
        // 2-qubit stdgates.inc
        ("cx", 2, "cx q[0], q[1];"),
        ("CX", 2, "CX q[0], q[1];"),
        ("cy", 2, "cy q[0], q[1];"),
        ("cz", 2, "cz q[0], q[1];"),
        ("ch", 2, "ch q[0], q[1];"),
        ("cp", 2, "cp(0.71) q[0], q[1];"),
        ("cphase", 2, "cphase(0.71) q[0], q[1];"),
        ("crx", 2, "crx(0.43) q[0], q[1];"),
        ("cry", 2, "cry(-0.67) q[0], q[1];"),
        ("crz", 2, "crz(0.89) q[0], q[1];"),
        ("cu", 2, "cu(0.31, -0.52, 0.77, 0.19) q[0], q[1];"),
        ("swap", 2, "swap q[0], q[1];"),
        // 3-qubit stdgates.inc
        ("ccx", 3, "ccx q[0], q[1], q[2];"),
        ("cswap", 3, "cswap q[0], q[1], q[2];"),
    ];

    for (ver_str, ver) in [("3.0", Version::new(3, 0)), ("3.1", Version::new(3, 1))] {
        for &(name, nq, call) in cases {
            let src = format!(
                "OPENQASM {ver_str};\ninclude \"stdgates.inc\";\nqubit[{nq}] q;\nreset q;\n{call}\n"
            );
            roundtrip_and_check_unitary(&src, ver, &format!("{name}@{ver_str}"));
        }
    }
}

#[test]
fn special_ir_gates_sxdg_csx_rxx_ryy_rzz_u_cu_lift_exact_unitary() {
    let cases: &[(&str, StandardGate, usize, &[f64])] = &[
        ("U", StandardGate::U, 1, &[0.31, -0.73, 1.19]),
        ("Cu", StandardGate::Cu, 2, &[0.31, -0.52, 0.77, 0.19]),
        ("Sxdg", StandardGate::Sxdg, 1, &[]),
        ("Csx", StandardGate::Csx, 2, &[]),
        ("Rxx", StandardGate::Rxx, 2, &[0.57]),
        ("Ryy", StandardGate::Ryy, 2, &[-0.63]),
        ("Rzz", StandardGate::Rzz, 2, &[0.91]),
    ];

    for &(name, gate, nq, params) in cases {
        let mut b = IrBuilder::new();
        let reg = b.add_qreg("q", nq as u32, Span::DUMMY).unwrap();
        let qs: Vec<_> = (0..nq as u32)
            .map(|i| b.qubit(reg, i, Span::DUMMY).unwrap())
            .collect();
        for &q in &qs {
            b.entry().reset(q, Span::DUMMY).unwrap();
        }
        b.entry()
            .gate(
                GateTarget::Standard(gate),
                params.iter().map(|&x| Param::Float(x)).collect(),
                &qs,
                Span::DUMMY,
            )
            .unwrap();
        let ir1 = b
            .build_verified(&VerifyOptions::default())
            .unwrap_or_else(|e| panic!("{name}: build_verified failed: {e:?}"));
        let m1 = Matrix::from_ir(&ir1);

        let lifted = from_ir(&ir1).unwrap_or_else(|e| panic!("{name}: from_ir failed: {e:?}"));
        let out = analyze("special.qasm", &lifted);
        let ver = out
            .verified()
            .unwrap_or_else(|| panic!("{name}: analyze failed: {:?}\n{lifted}", out.diagnostics));
        let ir2 = to_ir(ver).unwrap_or_else(|e| panic!("{name}: to_ir failed: {e:?}\n{lifted}"));
        let m2 = Matrix::from_ir(&ir2);
        m1.assert_close(&m2, name);
    }
}

#[test]
fn constant_standard_gate_angles_keep_exact_unitary_across_lift() {
    assert_ir_lift_roundtrip(
        GateTarget::Standard(StandardGate::Ry),
        vec![Param::Float(-0.63)],
        vec![Modifier::Pow(Param::Float(2.0))],
        &[0],
        1,
    );
    assert_ir_lift_roundtrip(
        GateTarget::Standard(StandardGate::Ry),
        vec![Param::Float(-0.63)],
        vec![Modifier::Controls(vec![ir::Control {
            qubit: QubitOperand::Static(ir::QubitId::new(0)),
            value: true,
        }])],
        &[1],
        2,
    );
    assert_ir_lift_roundtrip(
        GateTarget::Standard(StandardGate::Crx),
        vec![Param::Float(-0.5)],
        vec![],
        &[0, 1],
        2,
    );
}

// ---------------------------------------------------------------------------
// 2. User composite gates, symbolic expressions, and modifier combinations
// ---------------------------------------------------------------------------

#[test]
fn user_gates_symbolic_params_and_modifier_combinations_roundtrip() {
    let src = r#"OPENQASM 3.1;
include "stdgates.inc";
gate entangle(a, b) x0, x1 {
    rx(a + b / 2.0) x0;
    ry(2.0 * a - b) x1;
    cx x0, x1;
    rz(a * 0.5) x1;
    cx x0, x1;
    inv @ sx x0;
    ctrl @ sx x0, x1;
}
qubit[4] q;
reset q;
entangle(0.4, -0.7) q[0], q[1];
inv @ entangle(0.2, 0.5) q[1], q[2];
ctrl @ entangle(0.3, -0.1) q[0], q[2], q[3];
negctrl @ ctrl(2) @ x q[0], q[1], q[2], q[3];
ctrl @ inv @ pow(0.5) @ rx(0.8) q[0], q[1];
inv @ ctrl @ negctrl @ pow(-1) @ ry(0.6) q[0], q[1], q[2];
pow(1.25) @ rz(0.9) q[3];
"#;
    roundtrip_and_check_unitary(src, Version::new(3, 1), "user_gates_and_modifiers");
}

#[test]
fn angle_arithmetic_and_gate_arguments_reduce_modulo_one_turn() {
    let direct = |value: &str| {
        format!(
            "OPENQASM 3.1;\ngate direct(a) q {{ U(a, 0.0, 0.0) q; }}\nqubit[2] q;\nreset q;\nctrl @ direct({value}) q[0], q[1];"
        )
    };
    for (label, body, argument, expected) in [
        ("product", "a * 2.0", "4.0", "1.7168146928204138"),
        ("sum", "a + 2.0", "5.0", "0.7168146928204138"),
        ("negation", "-a", "4.0", "2.283185307179586"),
    ] {
        let left = format!(
            "OPENQASM 3.1;\ngate wrapped(a) q {{ U({body}, 0.0, 0.0) q; }}\nqubit[2] q;\nreset q;\nctrl @ wrapped({argument}) q[0], q[1];"
        );
        assert_sources_equal(&left, &direct(expected), label);
    }

    // Gate arguments are angles: real/integer actuals are converted before the
    // formal parameter is used.
    let left = "OPENQASM 3.1;
gate leaf(a) q { U(a, 0.0, 0.0) q; }
qubit[2] q;
reset q;
ctrl @ leaf(8.0) q[0], q[1];";
    assert_sources_equal(left, &direct("1.7168146928204138"), "explicit gate actual");

    // angle / angle has an unsigned-integer result. Its truncation must be
    // preserved when the value enters a real gate argument.
    let ratio = "OPENQASM 3.1;
gate ratio(a, b) q { U((a / b) * 1.0, 0.0, 0.0) q; }
qubit[2] q;
reset q;
ctrl @ ratio(5.0, 2.0) q[0], q[1];";
    assert_sources_equal(ratio, &direct("2.0"), "angle division truncation");

    // Standard gate parameters are angles too, including controlled gates.
    let standard = |call: &str| {
        format!("OPENQASM 3.1;\ninclude \"stdgates.inc\";\nqubit[2] q;\nreset q;\n{call}")
    };
    assert_sources_equal(
        &standard("ctrl @ rx(2.0 * pi) q[0], q[1];"),
        &standard("ctrl @ rx(0.0) q[0], q[1];"),
        "standard gate argument",
    );
    assert_sources_equal(
        &standard("crx(2.0 * pi) q[0], q[1];"),
        &standard("crx(0.0) q[0], q[1];"),
        "controlled standard gate argument",
    );

    // The real `mod` path must use the Euclidean remainder after the gate
    // actual has been converted to an angle.
    let modulo = "OPENQASM 3.1;
gate modded(a) q { U(mod(sin(a), 3.0), 0.0, 0.0) q; }
qubit[2] q;
reset q;
ctrl @ modded(-1.0) q[0], q[1];";
    assert_sources_equal(
        modulo,
        &direct("2.1585290151921033"),
        "Euclidean real mod during lowering",
    );
}

#[test]
fn angle_expression_gate_roundtrips_through_ir() {
    let src = r#"OPENQASM 3.1;
include "stdgates.inc";
gate wrapped(a, b) x {
    U(a * 2.0, 0.0, 0.0) x;
    rz(b / 2.0) x;
    U(mod(sin(a), 3.0), 0.0, 0.0) x;
}
qubit[3] q;
reset q;
ctrl @ wrapped(4.0, -0.7) q[0], q[1];
ctrl @ wrapped(0.3, 1.1) q[2], q[1];
"#;
    roundtrip_and_check_unitary(src, Version::new(3, 1), "angle arithmetic roundtrip");
}

// ---------------------------------------------------------------------------
// 3. Initialization proofs (Q3C002)
// ---------------------------------------------------------------------------

#[test]
fn initialization_proofs_logical_physical_branches_and_partial_creg() {
    // Uninitialized logical qubit read before reset -> Q3C002
    let out = analyze(
        "m.qasm",
        "OPENQASM 3.0; include \"stdgates.inc\"; qubit q; h q;",
    );
    let err = to_ir(out.verified().unwrap()).unwrap_err();
    assert_eq!(err.code.as_deref(), Some("Q3C002"));

    // Uninitialized logical qubit never used (exit check) -> Q3C002
    let out = analyze("m.qasm", "OPENQASM 3.0; qubit q;");
    let err = to_ir(out.verified().unwrap()).unwrap_err();
    assert_eq!(err.code.as_deref(), Some("Q3C002"));

    // Uninitialized physical qubit -> Q3C002
    let out = analyze("m.qasm", "OPENQASM 3.0; include \"stdgates.inc\"; x $5;");
    let err = to_ir(out.verified().unwrap()).unwrap_err();
    assert_eq!(err.code.as_deref(), Some("Q3C002"));

    // Physical qubit with explicit reset -> OK
    let out = analyze(
        "m.qasm",
        "OPENQASM 3.0; include \"stdgates.inc\"; reset $5; x $5;",
    );
    assert!(to_ir(out.verified().unwrap()).is_ok());

    // Only one branch of if/else resets q[1] -> Q3C002
    let out = analyze(
        "m.qasm",
        r#"OPENQASM 3.0;
        include "stdgates.inc";
        qubit[2] q;
        bit[1] c;
        reset q[0];
        c[0] = measure q[0];
        if (bool(c)) { reset q[1]; } else { }
        x q[1];"#,
    );
    let err = to_ir(out.verified().unwrap()).unwrap_err();
    assert_eq!(err.code.as_deref(), Some("Q3C002"));

    // Both branches of if/else reset q[1] -> OK
    let out = analyze(
        "m.qasm",
        r#"OPENQASM 3.0;
        include "stdgates.inc";
        qubit[2] q;
        bit[1] c;
        reset q[0];
        c[0] = measure q[0];
        if (bool(c)) { reset q[1]; } else { reset q[1]; }
        x q[1];"#,
    );
    assert!(to_ir(out.verified().unwrap()).is_ok());

    // Partial creg write leaves c[1] uninitialized at exit -> Q3C002
    let out = analyze(
        "m.qasm",
        r#"OPENQASM 3.0;
        qubit q;
        bit[2] c;
        reset q;
        c[0] = measure q;"#,
    );
    let err = to_ir(out.verified().unwrap()).unwrap_err();
    assert_eq!(err.code.as_deref(), Some("Q3C002"));

    // Zero-initialized creg with partial overwrite -> OK
    let out = analyze(
        "m.qasm",
        r#"OPENQASM 3.0;
        qubit q;
        bit[2] c = "00";
        reset q;
        c[0] = measure q;"#,
    );
    assert!(to_ir(out.verified().unwrap()).is_ok());

    // assume_zeroed_qubits = true allows un-reset qubits, still rejects uninit creg
    let out = analyze(
        "m.qasm",
        "OPENQASM 3.0; include \"stdgates.inc\"; qubit q; h q;",
    );
    assert!(
        to_ir_with_options(
            out.verified().unwrap(),
            &LowerOptions {
                assume_zeroed_qubits: true,
                ..Default::default()
            }
        )
        .is_ok()
    );
    let out = analyze("m.qasm", "OPENQASM 3.0; qubit q; bit c;");
    let err = to_ir_with_options(
        out.verified().unwrap(),
        &LowerOptions {
            assume_zeroed_qubits: true,
            ..Default::default()
        },
    )
    .unwrap_err();
    assert_eq!(err.code.as_deref(), Some("Q3C002"));
}

// ---------------------------------------------------------------------------
// 4. Barrier forms and sparse physical qubits
// ---------------------------------------------------------------------------

#[test]
fn barrier_forms_and_sparse_physical_qubits_roundtrip() {
    // 1) Implicit full barrier on logical-only circuit -> roundtrips cleanly
    let logical_src = r#"OPENQASM 3.0;
include "stdgates.inc";
qubit[2] q;
reset q;
h q[0];
barrier;
barrier q[0:1];
cx q[0], q[1];
"#;
    let out = analyze("bar_log.qasm", logical_src);
    let ir1 = to_ir(out.verified().unwrap()).expect("lower logical barriers");
    let lifted = from_ir(&ir1).expect("lift logical barriers");
    assert!(
        lifted.contains("barrier q[0], q[1];"),
        "expected lifted barrier in:\n{lifted}"
    );
    let out2 = analyze("bar_log2.qasm", &lifted);
    let ir2 = to_ir(out2.verified().unwrap()).expect("re-lower lifted logical barriers");
    Matrix::from_ir(&ir1).assert_close(&Matrix::from_ir(&ir2), "logical barrier roundtrip");

    // 2) Implicit full barrier with physical qubits -> rejected as ambiguous (Q3C001)
    let ambig_src = "OPENQASM 3.0;\nreset $2;\nbarrier;";
    let ambig = analyze("bar_ambig.qasm", ambig_src);
    let err = to_ir(ambig.verified().unwrap()).expect_err("implicit hardware barrier is ambiguous");
    assert_eq!(err.code.as_deref(), Some("Q3C001"));

    // 3) Explicit views and sparse physical qubits -> roundtrip preserving hardware addresses
    let phys_src = r#"OPENQASM 3.0;
include "stdgates.inc";
qubit[2] q;
reset q;
reset $2;
reset $10;
h q[0];
barrier q[0:1];
barrier $2, $10;
cx q[0], q[1];
"#;
    let out = analyze("bar_phys.qasm", phys_src);
    let ir1 = to_ir(out.verified().unwrap()).expect("lower physical barriers");
    assert_eq!(
        ir1.program().hardware_qubits,
        vec![None, None, Some(2), Some(10)]
    );

    let lifted = from_ir(&ir1).expect("lift physical barriers");
    assert!(
        lifted.contains("$2") && lifted.contains("$10"),
        "expected physical qubits in:\n{lifted}"
    );

    let out2 = analyze("bar_phys2.qasm", &lifted);
    let ir2 = to_ir(out2.verified().unwrap()).expect("re-lower lifted physical barriers");
    assert_eq!(ir2.program().hardware_qubits, ir1.program().hardware_qubits);
}

#[test]
fn duplicate_barrier_targets_are_removed_in_first_occurrence_order() {
    let top = analyze(
        "bar_dup.qasm",
        r#"OPENQASM 3.0;
include "stdgates.inc";
qubit[3] q;
let first = q[0:1];
reset q;
barrier q, first, q[2], first[0];
"#,
    );
    let ir = to_ir(top.verified().unwrap()).expect("duplicate barriers are valid QASM 3");
    let entry = ir.program().entry_block().unwrap();
    let Some(ir::Op::Barrier {
        targets: ir::BarrierTargets::Qubits(targets),
        ..
    }) = entry
        .ops
        .iter()
        .find(|op| matches!(op, ir::Op::Barrier { .. }))
    else {
        panic!("expected an explicit barrier, got {:?}", entry.ops);
    };
    assert_eq!(
        targets,
        &[
            QubitOperand::Static(ir::QubitId::new(0)),
            QubitOperand::Static(ir::QubitId::new(1)),
            QubitOperand::Static(ir::QubitId::new(2)),
        ]
    );

    let body = analyze(
        "bar_dup_body.qasm",
        r#"OPENQASM 3.0;
include "stdgates.inc";
gate g x, y { barrier x, y, x; }
qubit[2] q;
reset q;
g q[0], q[1];
"#,
    );
    let ir = to_ir(body.verified().unwrap()).expect("duplicate gate barriers are valid QASM 3");
    let ir::GateDefKind::Composite { body } = &ir.gates()[0].kind else {
        panic!("expected a composite gate");
    };
    let ir::GateBodyOp::Barrier {
        targets: ir::GateBarrierTargets::Qubits(targets),
        ..
    } = &body[0]
    else {
        panic!("expected a gate-body barrier, got {body:?}");
    };
    assert_eq!(targets, &[ir::GateQubitId::new(0), ir::GateQubitId::new(1)]);
}

#[test]
fn constant_bit_conditions_and_wide_zero_initializers_lower() {
    let zeros = "0".repeat(128);
    let src = format!(
        r#"OPENQASM 3.1;
include "stdgates.inc";
const bit[128] zeros_bits = "{zeros}";
bit[130] c = zeros_bits ++ "00";
const bit on = 1;
const bit off = 0;
qubit q;
reset q;
if (on) {{ x q; }}
if (off) {{ reset q; }} else {{ h q; }}
if (c == 0) {{ reset q; }}
"#
    );
    let out = analyze("const_bits.qasm", &src);
    let ir = to_ir(out.verified().unwrap())
        .unwrap_or_else(|e| panic!("wide zero initializer or const bit condition failed: {e:?}"));
    let entry = ir.program().entry_block().unwrap();
    assert_eq!(
        entry
            .ops
            .iter()
            .filter(|op| matches!(op, ir::Op::If { .. }))
            .count(),
        1,
        "the const bit conditions must fold, leaving only `if (c == 0)`"
    );
    assert!(entry.ops.iter().any(|op| matches!(
        op,
        ir::Op::GateCall {
            target: ir::GateTarget::Standard(ir::StandardGate::X),
            ..
        }
    )));
    assert!(entry.ops.iter().any(|op| matches!(
        op,
        ir::Op::GateCall {
            target: ir::GateTarget::Standard(ir::StandardGate::H),
            ..
        }
    )));
}

#[test]
fn out_of_range_register_comparisons_lift_as_constant_conditions() {
    let s = Span::DUMMY;
    let mut p = ir::IrProgram {
        num_qubits: 0,
        vars: vec![ir::ClassicalVar {
            name: "c".into(),
            ty: ir::ClassicalType::BitReg(2),
            scope: ir::VarScope::Global,
            io: ir::IoKind::Local,
            is_const: false,
            init: None,
            span: s,
        }],
        exprs: vec![
            ir::ExprNode::Var(ir::VarId::new(0), s),
            ir::ExprNode::UnsignedInt(qasmkit_common::UnsignedInt::from(5u64), s),
            ir::ExprNode::Binary {
                op: ir::BinaryOp::Eq,
                lhs: ir::ExprId::new(0),
                rhs: ir::ExprId::new(1),
                span: s,
            },
        ],
        ..Default::default()
    };
    p.blocks[0].ops.push(ir::Op::If {
        condition: ir::ExprId::new(2),
        then_block: ir::BlockId::new(1),
        else_block: None,
        span: s,
    });
    p.blocks.push(ir::Block::default());
    let verified = p.verify(&ir::VerifyOptions::default()).unwrap();
    let lifted = from_ir(&verified).expect("an out-of-range equality is a constant false");
    assert!(lifted.contains("if (false)"), "{lifted}");
    let out = analyze("out_of_range.qasm", &lifted);
    let re_ir = to_ir(out.verified().unwrap())
        .unwrap_or_else(|e| panic!("constant condition failed to lower: {e:?}"));
    assert!(
        re_ir.program().entry_block().unwrap().ops.is_empty(),
        "the constant false branch must fold away"
    );
}

// ---------------------------------------------------------------------------
// 5. All three LiftInput contracts
// ---------------------------------------------------------------------------

#[test]
fn lift_input_contracts_require_reset_host_prepared_and_reset_to_zero() {
    // Build an IR program with NO reset on qubit 0 (valid IR, not self-initializing).
    let mut b = IrBuilder::new();
    let reg = b.add_qreg("q", 1, Span::DUMMY).unwrap();
    let q0 = b.qubit(reg, 0, Span::DUMMY).unwrap();
    b.entry()
        .gate(
            GateTarget::Standard(StandardGate::H),
            vec![],
            &[q0],
            Span::DUMMY,
        )
        .unwrap();
    let ir = b
        .build_verified(&VerifyOptions::default())
        .expect("valid IR");

    // 1) RequireReset: rejects uninitialized IR with Q3C002
    let err = from_ir_with_options(
        &ir,
        &LiftOptions {
            input: LiftInput::RequireReset,
            ..Default::default()
        },
    )
    .expect_err("RequireReset must reject uninitialized IR");
    assert_eq!(err.code.as_deref(), Some("Q3C002"));

    // 2) HostPrepared: succeeds and does NOT insert reset
    let host = from_ir_with_options(
        &ir,
        &LiftOptions {
            input: LiftInput::HostPrepared,
            ..Default::default()
        },
    )
    .expect("HostPrepared should accept uninitialized IR");
    assert!(
        !host.contains("reset "),
        "HostPrepared must not insert reset:\n{host}"
    );
    let host_out = analyze("host.qasm", &host);
    // Re-lowering with default assume_zeroed_qubits=false fails Q3C002,
    // while assume_zeroed_qubits=true succeeds.
    assert_eq!(
        to_ir(host_out.verified().unwrap())
            .unwrap_err()
            .code
            .as_deref(),
        Some("Q3C002")
    );
    assert!(
        to_ir_with_options(
            host_out.verified().unwrap(),
            &LowerOptions {
                assume_zeroed_qubits: true,
                ..Default::default()
            }
        )
        .is_ok()
    );

    // 3) ResetToZero: succeeds and DOES insert reset so default to_ir succeeds
    let zeroed = from_ir_with_options(
        &ir,
        &LiftOptions {
            input: LiftInput::ResetToZero,
            ..Default::default()
        },
    )
    .expect("ResetToZero should accept uninitialized IR");
    assert!(
        zeroed.contains("reset "),
        "ResetToZero must insert reset:\n{zeroed}"
    );
    let zeroed_out = analyze("zeroed.qasm", &zeroed);
    let ir2 =
        to_ir(zeroed_out.verified().unwrap()).expect("ResetToZero output must pass default to_ir");
    Matrix::from_ir(&ir).assert_close(&Matrix::from_ir(&ir2), "ResetToZero unitary");

    // Self-initializing IR under RequireReset succeeds without redundant reset
    let mut b2 = IrBuilder::new();
    let reg2 = b2.add_qreg("q", 1, Span::DUMMY).unwrap();
    let q0 = b2.qubit(reg2, 0, Span::DUMMY).unwrap();
    b2.entry()
        .reset(q0, Span::DUMMY)
        .unwrap()
        .gate(
            GateTarget::Standard(StandardGate::X),
            vec![],
            &[q0],
            Span::DUMMY,
        )
        .unwrap();
    let ir_self = b2
        .build_verified(&VerifyOptions::default())
        .expect("valid self-init IR");
    let emitted = from_ir(&ir_self).expect("RequireReset accepts self-init IR");
    assert_eq!(emitted.matches("reset ").count(), 1);
}

// ---------------------------------------------------------------------------
// 6. IR rejection matrix (Q3C001 with accurate spans)
// ---------------------------------------------------------------------------

#[test]
fn ir_rejection_matrix_reports_q3c001_at_offending_construct() {
    let cases = [
        (
            "for_loop",
            "OPENQASM 3.0;\ninclude \"stdgates.inc\";\nqubit q;\nreset q;\nfor int i in [0:1] { x q; }",
            "for int i in [0:1]",
        ),
        (
            "while_loop",
            "OPENQASM 3.0;\ninclude \"stdgates.inc\";\nqubit q;\nreset q;\nwhile (false) { x q; }",
            "while (false)",
        ),
        (
            "switch_31",
            "OPENQASM 3.1;\nqubit q;\nreset q;\nbit c = measure q;\nswitch (int(c)) { case 0 { } default { } }",
            "switch",
        ),
        (
            "input_decl",
            "OPENQASM 3.0;\ninput angle theta;\nqubit q;\nreset q;",
            "theta",
        ),
        (
            "output_decl",
            "OPENQASM 3.0;\noutput bit c;\nqubit q;\nreset q;\nc = measure q;",
            "c",
        ),
        (
            "subroutine",
            "OPENQASM 3.0;\ndef f() { }\nqubit q;\nreset q;",
            "f",
        ),
        (
            "extern_fn",
            "OPENQASM 3.0;\nextern ext(int) -> int;\nqubit q;\nreset q;",
            "ext",
        ),
        (
            "calibration",
            "OPENQASM 3.0;\ndefcalgrammar \"openpulse\";\nqubit q;\nreset q;",
            "defcalgrammar",
        ),
        (
            "pragma",
            "OPENQASM 3.0;\npragma custom hint\nqubit q;\nreset q;",
            "pragma custom hint",
        ),
        (
            "annotation",
            "OPENQASM 3.0;\n@tag info\nqubit q;\nreset q;",
            "@tag info",
        ),
        (
            "local_storage",
            "OPENQASM 3.0;\nqubit q;\nreset q;\nbit[1] c;\nc[0] = measure q;\nif (bool(c)) { bit local = 0; }",
            "bit local = 0;",
        ),
        (
            "classical_assign",
            "OPENQASM 3.0;\nqubit q;\nreset q;\nbit c = 0;\nc = 1;",
            "c = 1;",
        ),
        (
            "nonzero_init",
            "OPENQASM 3.0;\nqubit q;\nreset q;\nbit c = 1;",
            "1",
        ),
        (
            "gate_duration",
            "OPENQASM 3.0;\ninclude \"stdgates.inc\";\nqubit q;\nreset q;\nx[10ns] q;",
            "x[10ns] q;",
        ),
        (
            "delay_stmt",
            "OPENQASM 3.0;\nqubit q;\nreset q;\ndelay[10ns] q;",
            "delay[10ns] q;",
        ),
        (
            "box_stmt",
            "OPENQASM 3.0;\nqubit q;\nreset q;\nbox { }",
            "box { }",
        ),
    ];

    for (name, src, expected_frag) in cases {
        let out = analyze("rej.qasm", src);
        let ver = out
            .verified()
            .unwrap_or_else(|| panic!("{name}: expected valid QASM 3, got {:?}", out.diagnostics));
        let err = to_ir(ver).expect_err(&format!("{name}: expected Q3C001 rejection"));
        assert_eq!(
            err.code.as_deref(),
            Some("Q3C001"),
            "{name}: wrong error code: {err:?}"
        );
        let span = err
            .primary_span()
            .unwrap_or_else(|| panic!("{name}: missing primary span"));
        assert_eq!(span.source, SourceId::ROOT, "{name}: wrong source");
        let slice = &src[span.start as usize..span.end as usize];
        assert!(
            slice.contains(expected_frag) || expected_frag.contains(slice),
            "{name}: expected span covering {expected_frag:?}, got {slice:?} ({span:?})"
        );
    }
}

// ---------------------------------------------------------------------------
// 7. Exact budget boundaries: exact value passes, exact - 1 fails (Q3R001)
// ---------------------------------------------------------------------------

fn find_exact_min_budget<F: Fn(usize) -> Result<(), Option<String>>>(
    hi: usize,
    expected_codes: &[&str],
    run: F,
) -> usize {
    assert!(run(hi).is_ok(), "upper bound {hi} must succeed");
    let zero_code = run(0).unwrap_err();
    assert!(
        zero_code
            .as_deref()
            .is_some_and(|c| expected_codes.contains(&c)),
        "budget 0 must fail with one of {expected_codes:?}, got {zero_code:?}"
    );
    let mut lo = 0usize;
    let mut high = hi;
    while lo + 1 < high {
        let mid = lo + (high - lo) / 2;
        if run(mid).is_ok() {
            high = mid;
        } else {
            lo = mid;
        }
    }
    assert!(run(high).is_ok(), "exact budget {high} must succeed");
    let fail_code = run(high - 1).unwrap_err();
    assert!(
        fail_code
            .as_deref()
            .is_some_and(|c| expected_codes.contains(&c)),
        "exact - 1 ({}) must fail with one of {expected_codes:?}, got {fail_code:?}",
        high - 1
    );
    high
}

#[test]
fn lower_and_lift_exact_budget_boundaries() {
    let src = r#"OPENQASM 3.0;
include "stdgates.inc";
qubit[2] q;
reset q;
h q[0];
cx q[0], q[1];
bit[2] c = measure q;
"#;
    let out = analyze("budget.qasm", src);
    let ver = out.verified().unwrap();

    // LowerOptions::max_ops
    let min_ops = find_exact_min_budget(100, &["Q3R001"], |limit| {
        to_ir_with_options(
            ver,
            &LowerOptions {
                assume_zeroed_qubits: false,
                max_work: 100_000,
                max_ops: limit,
            },
        )
        .map(|_| ())
        .map_err(|e| e.code)
    });
    assert!(min_ops >= 4, "expected at least 4 ops, got {min_ops}");

    // LowerOptions::max_work
    let min_lower_work = find_exact_min_budget(10_000, &["Q3R001"], |limit| {
        to_ir_with_options(
            ver,
            &LowerOptions {
                assume_zeroed_qubits: false,
                max_work: limit,
                max_ops: 1000,
            },
        )
        .map(|_| ())
        .map_err(|e| e.code)
    });
    assert!(min_lower_work >= 1);

    let ir = to_ir(ver).unwrap();
    let baseline = from_ir(&ir).unwrap();

    // LiftOptions::max_bytes: exact byte length passes, len - 1 fails Q3R001
    let exact_bytes = baseline.len();
    assert!(
        from_ir_with_options(
            &ir,
            &LiftOptions {
                max_bytes: exact_bytes,
                ..Default::default()
            }
        )
        .is_ok()
    );
    let err = from_ir_with_options(
        &ir,
        &LiftOptions {
            max_bytes: exact_bytes - 1,
            ..Default::default()
        },
    )
    .unwrap_err();
    assert_eq!(err.code.as_deref(), Some("Q3R001"));

    // LiftOptions::max_work (IR validation stage returns IR001, export stage returns Q3R001)
    let min_lift_work = find_exact_min_budget(10_000, &["Q3R001", "IR001"], |limit| {
        from_ir_with_options(
            &ir,
            &LiftOptions {
                max_work: limit,
                ..Default::default()
            },
        )
        .map(|_| ())
        .map_err(|e| e.code)
    });
    assert!(min_lift_work >= 1);
}
