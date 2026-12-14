//! Checked IR export to OpenQASM 3.
use qasmkit_common::{Diagnostic, Span, Version};
use qasmkit_ir::*;
use std::f64::consts::{PI, TAU};
use std::fmt::{Arguments, Write};

/// Execution contract for all input wires.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum LiftInput {
    /// Prove reset on every path before first use and at exit.
    #[default]
    RequireReset,
    /// The caller supplies the input state. Do not add any resets.
    HostPrepared,
    /// The caller requires zero inputs and authorizes explicit resets.
    ResetToZero,
}

/// Target contract and per-stage limits for IR export.
#[derive(Debug, Clone)]
pub struct LiftOptions {
    /// Target version (3.0 by default).
    pub version: Version,
    /// Initial quantum state contract.
    pub input: LiftInput,
    /// Maximum UTF-8 bytes, also bounded by the default parser limits.
    pub max_bytes: usize,
    /// Work limit for IR validation and separately for generation.
    pub max_work: usize,
}
impl Default for LiftOptions {
    fn default() -> Self {
        Self {
            version: Version::new(3, 0),
            input: LiftInput::RequireReset,
            max_bytes: crate::ParseOptions::default().max_bytes,
            max_work: 10_000_000,
        }
    }
}

impl LiftOptions {
    /// Returns options that authorize emitting explicit `reset` statements for uninitialized wires.
    pub fn reset_to_zero() -> Self {
        Self {
            input: LiftInput::ResetToZero,
            ..Self::default()
        }
    }

    /// Returns options assuming the host supplies the initial quantum state without adding resets.
    pub fn host_prepared() -> Self {
        Self {
            input: LiftInput::HostPrepared,
            ..Self::default()
        }
    }

    /// Sets the target OpenQASM 3 version header (e.g., `Version::new(3, 1)`).
    pub fn with_version(mut self, version: Version) -> Self {
        self.version = version;
        self
    }

    /// Sets the initial quantum state contract.
    pub fn with_input(mut self, input: LiftInput) -> Self {
        self.input = input;
        self
    }
}

type Result<T> = std::result::Result<T, Diagnostic>;
fn error(span: Span, code: &'static str, msg: &'static str) -> Diagnostic {
    Diagnostic::error(msg)
        .with_code(code)
        .with_primary_label(span, msg)
}
fn unsupported(s: Span, msg: &'static str) -> Diagnostic {
    error(s, "Q3C001", msg)
}
fn limit(s: Span) -> Diagnostic {
    error(
        s,
        "Q3R001",
        "IR export work, allocation or output limit exceeded",
    )
}
fn copy<T: Copy>(src: &[T], s: Span) -> Result<Vec<T>> {
    let mut v = Vec::new();
    v.try_reserve_exact(src.len()).map_err(|_| limit(s))?;
    v.extend_from_slice(src);
    Ok(v)
}
fn filled<T: Copy>(n: usize, value: T, s: Span) -> Result<Vec<T>> {
    let mut v = Vec::new();
    v.try_reserve_exact(n).map_err(|_| limit(s))?;
    v.resize(n, value);
    Ok(v)
}

fn const_param_f64(ir: &IrProgram, param: Param) -> Option<f64> {
    let node = match param {
        Param::Float(value) => return Some(value),
        Param::Expr(id) => fold_const_node(ir, id, 0)?,
    };
    match node {
        ExprNode::Float(value, _) => Some(value),
        ExprNode::Int(value, _) => Some(value as f64),
        ExprNode::UnsignedInt(value, _) => value.as_str().parse().ok(),
        ExprNode::Pi(_) => Some(PI),
        _ => None,
    }
}

fn fold_const_node(ir: &IrProgram, id: ExprId, depth: usize) -> Option<ExprNode> {
    if depth > 40 {
        return None;
    }
    let node = &ir.exprs[id.index()];
    let folded = match node {
        ExprNode::Float(..) | ExprNode::Int(..) | ExprNode::UnsignedInt(..) | ExprNode::Pi(_) => {
            node.fold_numeric(&[]).ok().flatten()?
        }
        ExprNode::GateParam(..) => return None,
        ExprNode::Unary { operand, .. } => {
            let value = fold_const_node(ir, *operand, depth + 1)?;
            node.fold_numeric(&[Some(&value)]).ok().flatten()?
        }
        ExprNode::Binary { lhs, rhs, .. } => {
            let left = fold_const_node(ir, *lhs, depth + 1)?;
            let right = fold_const_node(ir, *rhs, depth + 1)?;
            node.fold_numeric(&[Some(&left), Some(&right)])
                .ok()
                .flatten()?
        }
        ExprNode::MathCall { args, .. } => match args.as_slice() {
            [arg] => {
                let value = fold_const_node(ir, *arg, depth + 1)?;
                node.fold_numeric(&[Some(&value)]).ok().flatten()?
            }
            [left, right] => {
                let left = fold_const_node(ir, *left, depth + 1)?;
                let right = fold_const_node(ir, *right, depth + 1)?;
                node.fold_numeric(&[Some(&left), Some(&right)])
                    .ok()
                    .flatten()?
            }
            _ => return None,
        },
        _ => return None,
    };
    Some(folded)
}

/// Validate and export a self-initializing IR program to OpenQASM 3.0.
///
/// # Errors
///
/// Returns a [`Diagnostic`] with code `Q3C002` if the IR program does not
/// initialize all wires before use/exit (use [`LiftOptions`] with
/// [`LiftInput::ResetToZero`] or [`LiftInput::HostPrepared`] for other contracts),
/// `Q3C001` for unsupported IR features, or `Q3R001` / `IR001` on budget limits.
pub fn from_ir(ir: &VerifiedIr) -> Result<String> {
    from_ir_with_options(ir, &LiftOptions::default())
}

/// Validate IR, emit OpenQASM 3 source, and reanalyze it.
///
/// Logical wires form register `q`, classical variables are named `vN`, and user
/// gates are named `gateN` by IR index. Physical bindings must follow logical
/// wires in increasing hardware order.
///
/// # Errors
///
/// Returns a [`Diagnostic`] with code `Q3C001` (unsupported target version or IR
/// feature), `Q3C002` (uninitialized wire under [`LiftInput::RequireReset`]), or
/// `Q3R001` / `IR001` when `options.max_work` or `options.max_bytes` is exceeded.
pub fn from_ir_with_options(verified: &VerifiedIr, options: &LiftOptions) -> Result<String> {
    let ir = verified.program();
    let s = Span::DUMMY;
    if options.version.major != 3 || options.version.minor.unwrap_or(0) > 1 {
        return Err(unsupported(s, "expected OpenQASM 3.0 or 3.1"));
    }
    let mut check = VerifyOptions::default();
    check.max_work = options.max_work;
    check.max_block_depth = 32;
    check.max_gate_depth = 32;
    check.max_expr_depth = 40;
    ir.validate(&check).map_err(|errors| {
        errors
            .first()
            .map_or_else(|| limit(s), IrError::to_diagnostic)
    })?;
    let mut out = Export {
        ir,
        text: String::new(),
        bytes: options.max_bytes,
        work: options.max_work,
        span: s,
        used_wires: Vec::new(),
    };
    out.program(options)?;
    let mut recheck = crate::AnalyzeOptions::default();
    recheck.parse.max_bytes = recheck.parse.max_bytes.max(options.max_bytes);
    let scaled_tokens = options.max_bytes.saturating_mul(2).min(options.max_work);
    recheck.parse.max_tokens = recheck.parse.max_tokens.max(scaled_tokens);
    recheck.parse.max_nodes = recheck.parse.max_nodes.max(scaled_tokens);
    recheck.parse.max_steps = recheck.parse.max_steps.max(options.max_work);
    recheck.max_work = recheck.max_work.max(options.max_work);
    let result = crate::analyze_with_options(
        "<ir>",
        &out.text,
        &qasmkit_common::NoopIncludeResolver,
        &recheck,
    );
    if result.verified().is_none() {
        return Err(result
            .diagnostics
            .into_iter()
            .next()
            .map(|d| d.with_note("occurred during IR export self-check analysis"))
            .unwrap_or_else(|| unsupported(s, "generated source failed export self-check")));
    }
    Ok(out.text)
}
struct Export<'a> {
    ir: &'a IrProgram,
    text: String,
    bytes: usize,
    work: usize,
    span: Span,
    used_wires: Vec<bool>,
}
impl Write for Export<'_> {
    fn write_str(&mut self, s: &str) -> std::fmt::Result {
        self.bytes = self.bytes.checked_sub(s.len()).ok_or(std::fmt::Error)?;
        self.text
            .try_reserve(s.len())
            .map_err(|_| std::fmt::Error)?;
        self.text.push_str(s);
        Ok(())
    }
}
macro_rules! emit {
    ($out:expr,$($arg:tt)*) => { $out.append(format_args!($($arg)*))? }
}
impl Export<'_> {
    fn append(&mut self, args: Arguments<'_>) -> Result<()> {
        self.spend(1)?;
        self.write_fmt(args).map_err(|_| limit(self.span))
    }
    fn spend(&mut self, n: usize) -> Result<()> {
        self.work = self.work.checked_sub(n).ok_or_else(|| limit(self.span))?;
        Ok(())
    }
    fn program(&mut self, opt: &LiftOptions) -> Result<()> {
        let p = self.ir;
        let n = p.num_qubits as usize;
        self.spend(n)?;
        self.used_wires = filled(n, false, self.span)?;
        let mut ready = filled(n, opt.input != LiftInput::RequireReset, self.span)?;
        let mut logical = n;
        let mut previous = None;
        for (i, &binding) in p.hardware_qubits.iter().enumerate() {
            match binding {
                Some(id) if previous.is_none_or(|last| last < id) => {
                    logical = logical.min(i);
                    previous = Some(id)
                }
                None if previous.is_none() => {}
                _ => {
                    return Err(unsupported(
                        self.span,
                        "hardware bindings must form an increasing suffix to preserve wire order",
                    ));
                }
            }
        }
        for reg in &p.qregs {
            if reg.len == 0 {
                return Err(unsupported(reg.span, "zero-width quantum register"));
            }
        }
        emit!(
            self,
            "OPENQASM {};\ninclude \"stdgates.inc\";\n",
            opt.version
        );
        // Encapsulate phase corrections inside every modifier, including powers.
        let mut helpers = [false; 5];
        for target in p
            .blocks
            .iter()
            .flat_map(|b| &b.ops)
            .filter_map(|op| match op {
                Op::GateCall { target, .. } => Some(target),
                _ => None,
            })
            .chain(
                p.gates
                    .iter()
                    .filter_map(|g| match &g.kind {
                        GateDefKind::Composite { body } => Some(body),
                        _ => None,
                    })
                    .flatten()
                    .filter_map(|op| match op {
                        GateBodyOp::GateCall { target, .. } => Some(target),
                        _ => None,
                    }),
            )
        {
            use StandardGate::*;
            match target {
                GateTarget::Standard(U) => helpers[0] = true,
                GateTarget::Standard(Cu) => {
                    helpers[0] = true;
                    helpers[1] = true
                }
                GateTarget::Standard(Rzz) => helpers[2] = true,
                GateTarget::Standard(Rxx) => {
                    helpers[2] = true;
                    helpers[3] = true
                }
                GateTarget::Standard(Ryy) => {
                    helpers[2] = true;
                    helpers[4] = true
                }
                _ => {}
            }
        }
        for (needed, def) in helpers.into_iter().zip([
            "gate irU(t0, p0, l0) a { gphase(-t0 / 2.0); U(t0, p0, l0) a; }",
            "gate irCu(t0, p0, l0, g0) a, b { p(g0) a; ctrl @ irU(t0, p0, l0) a, b; }",
            "gate irZZ(t0) a, b { cx a, b; rz(t0) b; cx a, b; }",
            "gate irXX(t0) a, b { h a; h b; irZZ(t0) a, b; h a; h b; }",
            "gate irYY(t0) a, b { sx a; sx b; irZZ(t0) a, b; inv @ sx a; inv @ sx b; }",
        ]) {
            if needed {
                emit!(self, "{def}\n")
            }
        }
        let mut done = filled(p.gates.len(), false, self.span)?;
        for i in 0..done.len() {
            self.gate(i, &mut done)?
        }
        if logical > 0 {
            emit!(self, "qubit[{logical}] q;\n")
        }
        for (i, v) in p.vars.iter().enumerate() {
            self.span = v.span;
            if v.is_const
                || v.init.is_some()
                || v.scope != VarScope::Global
                || v.io != IoKind::Local
            {
                return Err(unsupported(
                    v.span,
                    "expected mutable global bits with implicit zero initialization",
                ));
            }
            match v.ty {
                ClassicalType::Bit => emit!(self, "bit v{i} = 0;\n"),
                ClassicalType::BitReg(w) if w > 0 => {
                    emit!(self, "bit[{w}] v{i} = ");
                    self.bits(w, None)?;
                    emit!(self, ";\n")
                }
                _ => return Err(unsupported(v.span, "expected nonempty bit register")),
            }
        }
        if opt.input == LiftInput::ResetToZero {
            for i in 0..n {
                emit!(self, "reset ");
                self.wire(i)?;
                emit!(self, ";\n")
            }
        }
        self.block(p.entry, &mut ready)?;
        if let Some(i) = ready.iter().position(|b| !*b) {
            return Err(self.uninitialized(i, Span::DUMMY));
        }
        if p.hardware_qubits
            .iter()
            .enumerate()
            .any(|(i, b)| b.is_some() && !self.used_wires.get(i).copied().unwrap_or(false))
        {
            return Err(unsupported(
                Span::DUMMY,
                "unreferenced physical qubit cannot be preserved in OpenQASM 3 output",
            ));
        }
        Ok(())
    }
    fn bits(&mut self, width: u32, digits: Option<&str>) -> Result<()> {
        let n = width as usize;
        self.spend(n)?;
        if n > self.bytes {
            return Err(limit(self.span));
        }
        let mut bits = filled(n, b'0', self.span)?;
        if let Some(digits) = digits {
            // Exact base conversion, charging each visited binary digit.
            for digit in digits.bytes() {
                self.spend(n)?;
                let mut carry = digit - b'0';
                for bit in bits.iter_mut().rev() {
                    carry += (*bit - b'0') * 10;
                    *bit = b'0' + carry % 2;
                    carry /= 2;
                }
                if carry != 0 {
                    return Err(unsupported(self.span, "integer exceeds register width"));
                }
            }
        }
        let bits = std::str::from_utf8(&bits).map_err(|_| limit(self.span))?;
        emit!(self, "\"{bits}\"");
        Ok(())
    }
    fn gate(&mut self, i: usize, done: &mut [bool]) -> Result<()> {
        if done[i] {
            return Ok(());
        }
        let g = &self.ir.gates[i];
        let GateDefKind::Composite { body } = &g.kind else {
            return Err(unsupported(
                g.span,
                "opaque gate has no OpenQASM 3 definition",
            ));
        };
        for op in body {
            if let GateBodyOp::GateCall {
                target: GateTarget::User(id),
                ..
            } = op
            {
                self.gate(id.index(), done)?
            }
        }
        self.span = g.span;
        emit!(self, "gate gate{i}");
        if !g.params.is_empty() {
            emit!(self, "(");
            for j in 0..g.params.len() {
                if j > 0 {
                    emit!(self, ", ")
                }
                emit!(self, "a{j}")
            }
            emit!(self, ")");
        }
        self.formals(g.qubits.len())?;
        emit!(self, " {{\n");
        for op in body {
            self.span = op.span();
            match op {
                GateBodyOp::GateCall {
                    target,
                    modifiers,
                    params,
                    targets,
                    ..
                } => self.call(*target, modifiers, params, targets, &|out, q| {
                    let i = q.index();
                    emit!(out, "b{i}");
                    Ok(())
                })?,
                GateBodyOp::Barrier { targets, .. } => {
                    emit!(self, "barrier");
                    match targets {
                        GateBarrierTargets::AllParams => self.formals(g.qubits.len())?,
                        GateBarrierTargets::Qubits(ids) => {
                            for (j, q) in ids.iter().enumerate() {
                                self.separator(j)?;
                                emit!(self, "b{}", q.index())
                            }
                        }
                        _ => return Err(unsupported(self.span, "unknown gate barrier")),
                    }
                    emit!(self, ";\n");
                }
                _ => return Err(unsupported(self.span, "unknown gate operation")),
            }
        }
        emit!(self, "}}\n");
        done[i] = true;
        Ok(())
    }
    fn separator(&mut self, j: usize) -> Result<()> {
        emit!(self, "{}", if j == 0 { " " } else { ", " });
        Ok(())
    }
    fn formals(&mut self, n: usize) -> Result<()> {
        for j in 0..n {
            self.separator(j)?;
            emit!(self, "b{j}")
        }
        Ok(())
    }
    fn call<Q: Copy>(
        &mut self,
        target: GateTarget,
        mods: &[Modifier<Q>],
        params: &[Param],
        targets: &[Q],
        wire: &impl Fn(&mut Self, Q) -> Result<()>,
    ) -> Result<()> {
        for m in mods {
            match m {
                Modifier::Inv => emit!(self, "inv @ "),
                Modifier::Pow(p) => {
                    emit!(self, "pow(");
                    self.param(*p)?;
                    emit!(self, ") @ ")
                }
                Modifier::Controls(cs) => {
                    for c in cs {
                        emit!(self, "{}ctrl @ ", if c.value { "" } else { "neg" })
                    }
                }
                _ => return Err(unsupported(self.span, "unknown gate modifier")),
            }
        }
        use StandardGate::*;
        match target {
            GateTarget::User(id) => emit!(self, "gate{}", id.index()),
            GateTarget::Standard(g) => emit!(
                self,
                "{}",
                match g {
                    U => "irU",
                    Cu => "irCu",
                    Rxx => "irXX",
                    Ryy => "irYY",
                    Rzz => "irZZ",
                    Sxdg => "inv @ sx",
                    Csx => "ctrl @ sx",
                    _ => g.name(),
                }
            ),
            _ => return Err(unsupported(self.span, "unknown gate target")),
        }
        if !params.is_empty() {
            emit!(self, "(");
            for (j, p) in params.iter().enumerate() {
                if j != 0 {
                    emit!(self, ", ")
                }
                self.param(*p)?
            }
            emit!(self, ")");
        }
        let mut j = 0;
        for m in mods {
            if let Modifier::Controls(cs) = m {
                for c in cs {
                    self.separator(j)?;
                    wire(self, c.qubit)?;
                    j += 1
                }
            }
        }
        for q in targets {
            self.separator(j)?;
            wire(self, *q)?;
            j += 1
        }
        emit!(self, ";\n");
        self.emit_angle_wrap_correction(target, mods, params, targets, wire)
    }

    /// QASM 3 gate parameters are angles. When an IR standard gate carries a
    /// real parameter, the QASM 3 angle conversion reduces it modulo 2π. Add
    /// the corresponding phase correction so the lifted source still
    /// represents the IR gate exactly.
    fn emit_angle_wrap_correction<Q: Copy>(
        &mut self,
        target: GateTarget,
        mods: &[Modifier<Q>],
        params: &[Param],
        targets: &[Q],
        wire: &impl Fn(&mut Self, Q) -> Result<()>,
    ) -> Result<()> {
        let GateTarget::Standard(gate) = target else {
            return Ok(());
        };
        let [param] = params else {
            // Symbolic parameters depend on outer gate parameters; they are
            // handled by the gate argument domain when such a gate is called.
            return Ok(());
        };
        let Some(angle) = const_param_f64(self.ir, *param) else {
            return Ok(());
        };
        if !angle.is_finite() {
            return Ok(());
        }
        let turns = (angle / TAU).floor();
        if turns.rem_euclid(2.0) == 0.0 {
            return Ok(());
        }
        let global_correction = matches!(
            gate,
            StandardGate::Rx
                | StandardGate::Ry
                | StandardGate::Rz
                | StandardGate::Rxx
                | StandardGate::Ryy
                | StandardGate::Rzz
        );
        if global_correction {
            let no_targets: &[Q] = &[];
            return self.call(
                GateTarget::Standard(StandardGate::GPhase),
                mods,
                &[Param::Float(PI)],
                no_targets,
                wire,
            );
        }
        if matches!(
            gate,
            StandardGate::Crx | StandardGate::Cry | StandardGate::Crz
        ) && let Some(&control) = targets.first()
        {
            return self.call(
                GateTarget::Standard(StandardGate::P),
                mods,
                &[Param::Float(PI)],
                &[control],
                wire,
            );
        }
        Ok(())
    }
    fn param(&mut self, p: Param) -> Result<()> {
        match p {
            Param::Float(x) => emit!(self, "{x:?}"),
            Param::Expr(id) => self.expr(id)?,
        }
        Ok(())
    }
    fn fold_const_expr(&mut self, id: ExprId, depth: usize) -> Result<Option<ExprNode>> {
        if depth > 40 {
            return Err(limit(self.ir.exprs[id.index()].span()));
        }
        self.spend(1)?;
        let node = &self.ir.exprs[id.index()];
        match node {
            ExprNode::Float(..)
            | ExprNode::Int(..)
            | ExprNode::UnsignedInt(..)
            | ExprNode::Pi(_) => node.fold_numeric(&[]).map_err(|e| e.to_diagnostic()),
            ExprNode::GateParam(..) => Ok(None),
            ExprNode::Unary { operand, .. } => {
                let Some(val) = self.fold_const_expr(*operand, depth + 1)? else {
                    return Ok(None);
                };
                node.fold_numeric(&[Some(&val)])
                    .map_err(|e| e.to_diagnostic())
            }
            ExprNode::Binary { lhs, rhs, .. } => {
                let left = self.fold_const_expr(*lhs, depth + 1)?;
                let right = self.fold_const_expr(*rhs, depth + 1)?;
                match (left, right) {
                    (Some(l), Some(r)) => node
                        .fold_numeric(&[Some(&l), Some(&r)])
                        .map_err(|e| e.to_diagnostic()),
                    _ => Ok(None),
                }
            }
            ExprNode::MathCall { args, .. } => {
                let mut folded = Vec::new();
                folded
                    .try_reserve_exact(args.len())
                    .map_err(|_| limit(node.span()))?;
                let mut all_const = true;
                for &arg in args {
                    let v = self.fold_const_expr(arg, depth + 1)?;
                    if v.is_none() {
                        all_const = false;
                    }
                    folded.push(v);
                }
                if !all_const {
                    return Ok(None);
                }
                let refs: Vec<Option<&ExprNode>> = folded.iter().map(|v| v.as_ref()).collect();
                node.fold_numeric(&refs).map_err(|e| e.to_diagnostic())
            }
            _ => Err(unsupported(
                node.span(),
                "unsupported gate parameter expression",
            )),
        }
    }
    fn emit_literal(&mut self, node: &ExprNode) -> Result<()> {
        match node {
            ExprNode::Float(x, _) => {
                if !x.is_finite() {
                    return Err(unsupported(node.span(), "non-finite gate parameter"));
                }
                if x.is_sign_negative() {
                    emit!(self, "({x:?})")
                } else {
                    emit!(self, "{x:?}")
                }
            }
            ExprNode::Int(x, _) => {
                if x.unsigned_abs() > (1u64 << 53) {
                    return Err(unsupported(
                        node.span(),
                        "integer gate parameter cannot be represented exactly as float",
                    ));
                }
                let f = *x as f64;
                if f.is_sign_negative() {
                    emit!(self, "({f:?})")
                } else {
                    emit!(self, "{f:?}")
                }
            }
            ExprNode::UnsignedInt(x, _) => emit!(self, "{x}"),
            ExprNode::Pi(_) => emit!(self, "pi"),
            _ => {
                return Err(unsupported(
                    node.span(),
                    "unsupported gate parameter expression",
                ));
            }
        }
        Ok(())
    }
    fn expr(&mut self, id: ExprId) -> Result<()> {
        self.expr_inner(id, 0)
    }
    fn expr_inner(&mut self, id: ExprId, depth: usize) -> Result<()> {
        if depth > 40 {
            return Err(limit(self.ir.exprs[id.index()].span()));
        }
        if let Some(folded) = self.fold_const_expr(id, depth)? {
            return self.emit_literal(&folded);
        }
        use ExprNode::*;
        let node = &self.ir.exprs[id.index()];
        match node {
            Float(..) | Int(..) | UnsignedInt(..) | Pi(_) => self.emit_literal(node)?,
            GateParam(id, _) => emit!(self, "a{}", id.index()),
            Unary {
                op: UnaryOp::Neg,
                operand,
                ..
            } => {
                emit!(self, "(-");
                self.expr_inner(*operand, depth + 1)?;
                emit!(self, ")")
            }
            Binary { op, lhs, rhs, .. } => {
                let op = match op {
                    BinaryOp::Add => "+",
                    BinaryOp::Sub => "-",
                    BinaryOp::Mul => "*",
                    BinaryOp::Div => "/",
                    BinaryOp::Pow => "**",
                    _ => return Err(unsupported(node.span(), "unsupported angle operator")),
                };
                emit!(self, "(");
                self.expr_inner(*lhs, depth + 1)?;
                emit!(self, " {op} ");
                self.expr_inner(*rhs, depth + 1)?;
                emit!(self, ")");
            }
            MathCall { func, args, .. } => {
                if *func == MathFunc::Mod
                    && let [value, modulus] = args.as_slice()
                    && self.is_tau_expr(*modulus)
                    && self.is_qasm3_angle_expr(*value, depth + 1)
                {
                    // QASM 3 angle arithmetic already reduces modulo 2π at
                    // each operation. The IR `mod(..., 2π)` marker is only an
                    // encoding of that rule and must not be emitted as a
                    // built-in `mod` call: QASM 3 `mod` accepts only
                    // integer/float operands.
                    return self.expr_inner(*value, depth + 1);
                }
                if *func == MathFunc::Mod
                    && let [value, _] = args.as_slice()
                    && self.is_qasm3_angle_expr(*value, depth + 1)
                {
                    return Err(unsupported(
                        node.span(),
                        "modulo of an angle-typed gate parameter cannot be represented in OpenQASM 3",
                    ));
                }
                let name = match func {
                    MathFunc::Sin => "sin",
                    MathFunc::Cos => "cos",
                    MathFunc::Tan => "tan",
                    MathFunc::Exp => "exp",
                    MathFunc::Ln => "log",
                    MathFunc::Sqrt => "sqrt",
                    MathFunc::ArcSin => "arcsin",
                    MathFunc::ArcCos => "arccos",
                    MathFunc::ArcTan => "arctan",
                    MathFunc::Ceiling => "ceiling",
                    MathFunc::Floor => "floor",
                    MathFunc::Mod => "mod",
                    _ => return Err(unsupported(node.span(), "unsupported math function")),
                };
                emit!(self, "{name}(");
                for (j, arg) in args.iter().enumerate() {
                    if j > 0 {
                        emit!(self, ", ");
                    }
                    self.expr_inner(*arg, depth + 1)?;
                }
                emit!(self, ")");
            }
            _ => {
                return Err(unsupported(
                    node.span(),
                    "unsupported gate parameter expression",
                ));
            }
        }
        Ok(())
    }

    /// Returns whether an IR gate-parameter expression would be angle-typed
    /// when emitted into an OpenQASM 3 gate definition.
    fn is_qasm3_angle_expr(&self, id: ExprId, depth: usize) -> bool {
        if depth > 40 {
            return false;
        }
        match &self.ir.exprs[id.index()] {
            ExprNode::GateParam(..) => true,
            ExprNode::Unary {
                op: UnaryOp::Neg,
                operand,
                ..
            } => self.is_qasm3_angle_expr(*operand, depth + 1),
            ExprNode::Binary { op, lhs, rhs, .. } => match op {
                BinaryOp::Add | BinaryOp::Sub | BinaryOp::Mul => {
                    self.is_qasm3_angle_expr(*lhs, depth + 1)
                        || self.is_qasm3_angle_expr(*rhs, depth + 1)
                }
                BinaryOp::Div => {
                    let left = self.is_qasm3_angle_expr(*lhs, depth + 1);
                    let right = self.is_qasm3_angle_expr(*rhs, depth + 1);
                    left != right
                }
                _ => false,
            },
            ExprNode::MathCall {
                func: MathFunc::Mod,
                args,
                ..
            } => {
                let [value, modulus] = args.as_slice() else {
                    return false;
                };
                self.is_tau_expr(*modulus) && self.is_qasm3_angle_expr(*value, depth + 1)
            }
            _ => false,
        }
    }

    fn is_tau_expr(&self, id: ExprId) -> bool {
        matches!(
            self.ir.exprs[id.index()],
            ExprNode::Float(x, _) if (x - TAU).abs() == 0.0
        )
    }

    fn condition(&mut self, id: ExprId) -> Result<()> {
        let p = self.ir;
        let node = &p.exprs[id.index()];
        if let ExprNode::Binary {
            op: op @ (BinaryOp::Eq | BinaryOp::Ne),
            lhs,
            rhs,
            ..
        } = node
        {
            for (var, val) in [(lhs, rhs), (rhs, lhs)] {
                if let (ExprNode::Var(v, _), ExprNode::UnsignedInt(value, _)) =
                    (&p.exprs[var.index()], &p.exprs[val.index()])
                {
                    match p.vars[v.index()].ty {
                        ClassicalType::BitReg(width) => {
                            let fits = if width <= 127 {
                                value.to_u128().is_some_and(|n| n < (1u128 << width))
                            } else {
                                !value.exceeds_bit_width(width as usize)
                            };
                            if !fits {
                                emit!(
                                    self,
                                    "{}",
                                    if *op == BinaryOp::Eq { "false" } else { "true" }
                                );
                                return Ok(());
                            }
                            emit!(
                                self,
                                "v{} {} ",
                                v.index(),
                                if *op == BinaryOp::Eq { "==" } else { "!=" }
                            );
                            return self.bits(width, Some(value.as_str()));
                        }
                        ClassicalType::Bit => {
                            let bit = match value.as_str() {
                                "0" => "0",
                                "1" => "1",
                                _ => {
                                    emit!(
                                        self,
                                        "{}",
                                        if *op == BinaryOp::Eq { "false" } else { "true" }
                                    );
                                    return Ok(());
                                }
                            };
                            emit!(
                                self,
                                "v{} {} {bit}",
                                v.index(),
                                if *op == BinaryOp::Eq { "==" } else { "!=" }
                            );
                            return Ok(());
                        }
                        _ => {}
                    }
                }
            }
        }
        Err(unsupported(
            node.span(),
            "expected whole-register equality against an unsigned integer",
        ))
    }
    fn wire(&mut self, i: usize) -> Result<()> {
        if let Some(slot) = self.used_wires.get_mut(i) {
            *slot = true;
        }
        if let Some(Some(id)) = self.ir.hardware_qubits.get(i) {
            emit!(self, "${id}")
        } else {
            emit!(self, "q[{i}]")
        }
        Ok(())
    }
    fn index(&self, q: QubitOperand) -> Result<usize> {
        match q {
            QubitOperand::Static(id) => Ok(id.index()),
            _ => Err(unsupported(self.span, "dynamic qubit operand")),
        }
    }
    fn uninitialized(&self, i: usize, s: Span) -> Diagnostic {
        let d = error(
            s,
            "Q3C002",
            "qubit may be uninitialized before use or at exit",
        );
        if let Some(reg) = self
            .ir
            .qregs
            .iter()
            .find(|r| (r.offset..r.offset + r.len).contains(&(i as u32)))
        {
            d.with_secondary_label(reg.span, "qubit declared here")
        } else {
            d
        }
    }
    fn read(&mut self, q: QubitOperand, ready: &[bool]) -> Result<()> {
        let i = self.index(q)?;
        if !ready[i] {
            return Err(self.uninitialized(i, self.span));
        }
        self.wire(i)
    }
    fn block(&mut self, id: BlockId, ready: &mut [bool]) -> Result<()> {
        for op in &self.ir.blocks[id.index()].ops {
            self.span = op.span();
            match op {
                Op::GateCall {
                    target,
                    modifiers,
                    params,
                    targets,
                    ..
                } => self.call(*target, modifiers, params, targets, &|out, q| {
                    out.read(q, ready)
                })?,
                Op::Reset { qubit, .. } => {
                    let i = self.index(*qubit)?;
                    ready[i] = true;
                    emit!(self, "reset ");
                    self.wire(i)?;
                    emit!(self, ";\n");
                }
                Op::Measure { qubit, target, .. } => {
                    match target {
                        Some(AssignTarget::Var(id)) => emit!(self, "v{} = ", id.index()),
                        Some(AssignTarget::Clbit(c)) => {
                            emit!(self, "v{}", c.var.index());
                            if self.ir.vars[c.var.index()].ty != ClassicalType::Bit {
                                emit!(self, "[{}]", c.index)
                            }
                            emit!(self, " = ");
                        }
                        None => {}
                        _ => return Err(unsupported(self.span, "unsupported measurement target")),
                    }
                    emit!(self, "measure ");
                    self.read(*qubit, ready)?;
                    emit!(self, ";\n");
                }
                Op::Barrier { targets, .. } => match targets {
                    BarrierTargets::Prefix(0) => {}
                    BarrierTargets::All | BarrierTargets::Prefix(_) => {
                        let n = if let BarrierTargets::Prefix(n) = targets {
                            *n as usize
                        } else {
                            ready.len()
                        };
                        if n > 0 {
                            emit!(self, "barrier");
                            for i in 0..n {
                                self.separator(i)?;
                                self.wire(i)?;
                            }
                            emit!(self, ";\n");
                        }
                    }
                    BarrierTargets::Qubits(qs) if !qs.is_empty() => {
                        emit!(self, "barrier");
                        for (j, q) in qs.iter().enumerate() {
                            self.separator(j)?;
                            self.wire(self.index(*q)?)?;
                        }
                        emit!(self, ";\n");
                    }
                    BarrierTargets::Qubits(_) => {}
                    _ => return Err(unsupported(self.span, "unsupported barrier targets")),
                },
                Op::If {
                    condition,
                    then_block,
                    else_block,
                    ..
                } => {
                    self.spend(ready.len() * 2)?;
                    let mut yes = copy(ready, self.span)?;
                    emit!(self, "if (");
                    self.condition(*condition)?;
                    emit!(self, ") {{\n");
                    self.block(*then_block, &mut yes)?;
                    if let Some(no) = else_block {
                        emit!(self, "}} else {{\n");
                        self.block(*no, ready)?;
                    }
                    emit!(self, "}}\n");
                    for (a, b) in ready.iter_mut().zip(yes) {
                        *a &= b
                    }
                }
                _ => return Err(unsupported(self.span, "unknown IR operation")),
            }
        }
        Ok(())
    }
}
