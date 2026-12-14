//! Checked lowering of the circuit subset. All quantum outputs and classical
//! storage are observable, so definite initialization is required at exit.
use crate::{ast::*, expand::Item, semantic::*};
use ir::{ExprNode, GateBodyOp, GateTarget, Op, Param, StandardGate};
use qasmkit_common::{Diagnostic, Span, UnsignedInt};
use qasmkit_ir as ir;
use std::collections::{HashMap, HashSet};

mod condition;
mod gates;

/// Resource limits and input contract for conversion.
#[derive(Debug, Clone, Copy)]
pub struct LowerOptions {
    /// The caller guarantees that every logical and physical qubit starts in |0>.
    pub assume_zeroed_qubits: bool,
    /// Aggregate budget including storage, copied operands and branch facts.
    pub max_work: usize,
    /// Combined circuit and gate-body instructions after broadcasting.
    pub max_ops: usize,
}
impl Default for LowerOptions {
    fn default() -> Self {
        Self {
            assume_zeroed_qubits: false,
            max_work: 4_000_000,
            max_ops: 1_000_000,
        }
    }
}

impl LowerOptions {
    /// Returns options where the caller guarantees all qubits start in `|0>`.
    pub fn assume_zeroed() -> Self {
        Self {
            assume_zeroed_qubits: true,
            ..Self::default()
        }
    }

    /// Sets whether the caller guarantees all qubits start in `|0>`.
    pub const fn with_assume_zeroed_qubits(mut self, assume_zeroed_qubits: bool) -> Self {
        self.assume_zeroed_qubits = assume_zeroed_qubits;
        self
    }
}
type Result<T> = std::result::Result<T, Diagnostic>;
fn unsupported(span: Span, msg: &str) -> Diagnostic {
    Diagnostic::error(msg)
        .with_code("Q3C001")
        .with_primary_label(span, "cannot lower to IR")
}
fn limit(span: Span) -> Diagnostic {
    Diagnostic::error("IR lowering work or allocation limit exceeded")
        .with_code("Q3R001")
        .with_primary_label(span, "limit exceeded here")
}
fn uninit(span: Span, decl: Span) -> Diagnostic {
    Diagnostic::error("cannot prove initialization on all paths")
        .with_code("Q3C002")
        .with_primary_label(span, "possibly uninitialized read or output")
        .with_secondary_label(decl, "storage declared or first used here")
}
fn vector<T>(n: usize, span: Span) -> Result<Vec<T>> {
    let mut v = Vec::new();
    v.try_reserve_exact(n).map_err(|_| limit(span))?;
    Ok(v)
}
fn push<T>(v: &mut Vec<T>, item: T, span: Span) -> Result<u32> {
    let i = u32::try_from(v.len()).map_err(|_| limit(span))?;
    v.try_reserve(1).map_err(|_| limit(span))?;
    v.push(item);
    Ok(i)
}
fn copy(text: &str, span: Span) -> Result<String> {
    let mut out = String::new();
    out.try_reserve(text.len()).map_err(|_| limit(span))?;
    out.push_str(text);
    Ok(out)
}

fn verify_options(options: &LowerOptions) -> ir::VerifyOptions {
    let mut verify = ir::VerifyOptions::default();
    verify.max_work = options.max_work;
    verify.max_ops = options.max_ops;
    verify
}

/// Convert a verified program to [`ir::VerifiedIr`], requiring explicit qubit initialization.
///
/// # Errors
///
/// Returns a [`Diagnostic`] with code:
/// - `Q3C001` when the program uses OpenQASM 3 features outside the IR circuit subset;
/// - `Q3C002` when definite initialization cannot be proved on all control-flow paths;
/// - `Q3R001` when default lowering work or operation limits are exceeded.
pub fn to_ir(program: &VerifiedProgram) -> Result<ir::VerifiedIr> {
    to_ir_with_options(program, &LowerOptions::default())
}

impl VerifiedProgram {
    /// Converts this verified program to [`ir::VerifiedIr`] using default [`LowerOptions`].
    ///
    /// # Errors
    ///
    /// Returns the same diagnostics as [`to_ir`].
    pub fn to_ir(&self) -> Result<ir::VerifiedIr> {
        to_ir(self)
    }

    /// Converts this verified program to [`ir::VerifiedIr`] with explicit `options`.
    ///
    /// # Errors
    ///
    /// Returns the same diagnostics as [`to_ir_with_options`].
    pub fn to_ir_with_options(&self, options: &LowerOptions) -> Result<ir::VerifiedIr> {
        to_ir_with_options(self, options)
    }
}

/// Lower with explicit budgets and host guarantees. The result has passed IR verification.
///
/// # Errors
///
/// Returns a [`Diagnostic`] with code `Q3C001` (unsupported construct), `Q3C002`
/// (unproved initialization), or `Q3R001` (`options.max_work` / `options.max_ops`
/// or allocation limit exceeded).
pub fn to_ir_with_options(
    program: &VerifiedProgram,
    options: &LowerOptions,
) -> Result<ir::VerifiedIr> {
    let e = program.expansion();
    let r = program.resolved();
    if let Some(&sym) = r.inputs.first().or_else(|| r.outputs.first()) {
        let info = &r.symbols[sym.0];
        return Err(e.with_chain(
            unsupported(
                info.span,
                "input/output declarations are not supported in IR",
            ),
            info.instance,
        ));
    }
    if let Some(&sym) = r.subroutines.first() {
        let info = &r.symbols[sym.0];
        return Err(e.with_chain(
            unsupported(info.span, "subroutines are not supported in IR"),
            info.instance,
        ));
    }
    if let Some(&sym) = r.externs.first() {
        let info = &r.symbols[sym.0];
        return Err(e.with_chain(
            unsupported(info.span, "extern functions are not supported in IR"),
            info.instance,
        ));
    }
    if let Some(cal) = r.calibrations.first() {
        return Err(e.with_chain(
            unsupported(
                cal.span,
                "calibration blocks and definitions are not supported in IR",
            ),
            cal.instance,
        ));
    }
    if let Some(dir) = r.directives.first() {
        return Err(e.with_chain(
            unsupported(
                dir.span,
                if dir.is_pragma {
                    "pragma directives are not supported in IR"
                } else {
                    "annotations are not supported in IR"
                },
            ),
            dir.instance,
        ));
    }
    if let Some(rc) = r.runtime_checks.first() {
        let msg = match rc.kind {
            RuntimeCheckKind::DeviceCycle | RuntimeCheckKind::TimingSchedule => {
                "timing constraints are not supported in IR"
            }
            _ => "dynamic indexing is not supported in IR",
        };
        return Err(e.with_chain(unsupported(rc.span, msg), rc.instance));
    }
    let mut l = Lower {
        source: program,
        instance: 0,
        ir: ir::IrProgram::default(),
        work: options.max_work,
        ops: options.max_ops,
        symbols: HashMap::new(),
        calls: HashMap::new(),
        layout: HashMap::new(),
        physical: HashMap::new(),
        facts: Vec::new(),
        unready: 0,
        gates: HashMap::new(),
        standard_aliases: HashMap::new(),
        gate_names: HashSet::new(),
        helpers: Helpers::default(),
        visible: 0,
        formal_params: HashMap::new(),
        formal_qubits: HashMap::new(),
    };
    let root = &e.files[0].program;
    let mut end = root.header.unwrap_or(Span::DUMMY);
    l.spend(r.symbols.len(), end)?;
    l.spend(r.references.len(), end)?;
    l.spend(r.calls.len(), end)?;
    l.symbols
        .try_reserve(r.symbols.len().saturating_add(r.references.len()))
        .map_err(|_| limit(end))?;
    l.calls.try_reserve(r.calls.len()).map_err(|_| limit(end))?;
    for (i, s) in r.symbols.iter().enumerate() {
        l.symbols.insert((s.instance, s.span), SymbolId(i));
    }
    for s in &r.references {
        l.symbols.insert((s.instance, s.span), s.symbol);
    }
    for c in &r.calls {
        l.calls.insert((c.instance, c.stmt), c);
    }
    // Allocate logical storage in declaration order, followed by sparse device labels.
    for item in &e.items {
        if let Item::Statement { instance, stmt } = *item {
            l.instance = instance;
            let node = &l.program().stmts[stmt.0];
            if instance == 0 {
                end = node.span;
            }
            if let Stmt::Declare { name, .. } = &node.kind {
                l.allocate(name, options.assume_zeroed_qubits)?;
            }
        }
    }
    l.hardware(options.assume_zeroed_qubits, end)?;
    for item in &e.items {
        if let Item::Statement { instance, stmt } = *item {
            l.instance = instance;
            l.statement(stmt, l.ir.entry, 0)
                .map_err(|d| e.with_chain(d, instance))?;
        }
    }
    let exit = Span::new(end.source, end.end, end.end);
    if let Some(f) = l.facts.iter().find(|f| !f.ready) {
        return Err(uninit(exit, f.span));
    }
    l.ir.into_verified(&verify_options(options))
        .map_err(|(_, errors)| {
            errors
                .first()
                .map(ir::IrError::to_diagnostic)
                .unwrap_or_else(|| limit(end))
        })
}

#[derive(Default)]
struct Helpers {
    u: Option<ir::GateId>,
    u2: Option<ir::GateId>,
    u3: Option<ir::GateId>,
    cu31: Option<ir::GateId>,
}
#[derive(Clone, Copy)]
struct Fact {
    ready: bool,
    span: Span,
}
#[derive(Clone, Copy)]
struct Layout {
    base: usize,
    index: u32,
}
struct Lower<'a> {
    source: &'a VerifiedProgram,
    instance: usize,
    ir: ir::IrProgram,
    work: usize,
    ops: usize,
    symbols: HashMap<(usize, Span), SymbolId>,
    calls: HashMap<(usize, StmtId), &'a Call>,
    layout: HashMap<SymbolId, Layout>,
    physical: HashMap<u64, Layout>,
    facts: Vec<Fact>,
    unready: usize,
    gates: HashMap<SymbolId, ir::GateId>,
    standard_aliases: HashMap<SymbolId, StandardGate>,
    gate_names: HashSet<String>,
    helpers: Helpers,
    visible: u32,
    formal_params: HashMap<SymbolId, ir::GateParamId>,
    formal_qubits: HashMap<SymbolId, ir::GateQubitId>,
}
impl<'a> Lower<'a> {
    fn spend(&mut self, n: usize, s: Span) -> Result<()> {
        self.work = self.work.checked_sub(n).ok_or_else(|| limit(s))?;
        Ok(())
    }
    fn instructions(&mut self, n: usize, s: Span) -> Result<()> {
        self.ops = self.ops.checked_sub(n).ok_or_else(|| {
            Diagnostic::error("lowered instruction limit exceeded")
                .with_code("Q3R001")
                .with_primary_label(s, "operation budget exhausted")
        })?;
        self.spend(n, s)
    }
    fn program(&self) -> &'a Program {
        let e = self.source.expansion();
        &e.files[e.instances[self.instance].file].program
    }
    fn symbol(&self, s: Span) -> Result<SymbolId> {
        self.symbols
            .get(&(self.instance, s))
            .copied()
            .ok_or_else(|| unsupported(s, "missing symbol"))
    }
    fn binding(&self, id: SymbolId) -> &'a Binding {
        &self.source.resolved().symbols[id.0].kind
    }
    fn view(&self, id: ExprId) -> Result<&'a View> {
        self.source.view(self.instance, id).ok_or_else(|| {
            unsupported(
                self.program().exprs[id.0].span,
                "expected a static storage view",
            )
        })
    }
    fn value(&self, id: ExprId) -> Option<Value> {
        self.source.value(self.instance, id)
    }
    fn expr(&mut self, node: ExprNode) -> Result<ir::ExprId> {
        let s = node.span();
        self.spend(1, s)?;
        Ok(ir::ExprId::new(push(&mut self.ir.exprs, node, s)?))
    }
    fn allocate(&mut self, name: &Name, zeroed: bool) -> Result<()> {
        let s = name.span;
        let id = self.symbol(s)?;
        let binding = self.binding(id);
        let (Binding::Quantum(v) | Binding::Classical(v)) = binding else {
            return Ok(());
        };
        let q = matches!(binding, Binding::Quantum(_));
        self.spend(v.len(), s)?;
        self.spend(name.text.len(), s)?;
        let n = u32::try_from(v.len()).map_err(|_| limit(s))?;
        let text = copy(&name.text, s)?;
        let index = if q {
            let start = self.ir.num_qubits;
            self.ir.num_qubits = start.checked_add(n).ok_or_else(|| limit(s))?;
            push(&mut self.ir.qregs, ir::QubitReg::new(text, start, n, s), s)?;
            start
        } else {
            let var = if v.is_scalar() {
                ir::ClassicalVar::bit(text, s)
            } else {
                ir::ClassicalVar::bit_reg(text, n, s)
            };
            push(&mut self.ir.vars, var, s)?
        };
        let base = self.facts.len();
        self.layout.try_reserve(1).map_err(|_| limit(s))?;
        self.layout.insert(id, Layout { base, index });
        self.facts.try_reserve(v.len()).map_err(|_| limit(s))?;
        let ready = q && zeroed;
        if !ready {
            self.unready += v.len();
        }
        self.facts.resize(base + v.len(), Fact { ready, span: s });
        Ok(())
    }
    fn hardware(&mut self, zeroed: bool, s: Span) -> Result<()> {
        let labels = &self.source.resolved().physical_qubits;
        if labels.is_empty() {
            return Ok(());
        }
        self.spend(labels.len(), s)?;
        self.physical
            .try_reserve(labels.len())
            .map_err(|_| limit(s))?;
        let n = self.ir.num_qubits as usize;
        let total = n.checked_add(labels.len()).ok_or_else(|| limit(s))?;
        self.ir.num_qubits = u32::try_from(total).map_err(|_| limit(s))?;
        self.ir.hardware_qubits = vector(total, s)?;
        self.ir.hardware_qubits.resize(n, None);
        for &address in labels {
            let index = self.ir.hardware_qubits.len() as u32;
            let base = self.facts.len();
            if !zeroed {
                self.unready += 1;
            }
            push(
                &mut self.facts,
                Fact {
                    ready: zeroed,
                    span: Span::DUMMY,
                },
                s,
            )?;
            self.physical.insert(address, Layout { index, base });
            self.ir.hardware_qubits.push(u32::try_from(address).ok());
        }
        // Hardware references can first occur inside a branch or an alias.
        for file in &self.source.expansion().files {
            self.spend(file.program.exprs.len(), s)?;
            for node in &file.program.exprs {
                if let Expr::Hardware(raw) = &node.kind
                    && let Ok(a) = raw[1..].parse::<u64>()
                    && let Some(l) = self.physical.get(&a)
                {
                    if a > u32::MAX as u64 {
                        return Err(unsupported(
                            node.span,
                            "hardware label exceeds IR address width",
                        ));
                    }
                    if self.facts[l.base].span.is_dummy() {
                        self.facts[l.base].span = node.span
                    }
                }
            }
        }
        Ok(())
    }
    fn location(&self, p: Place, s: Span) -> Result<(Layout, usize)> {
        match p {
            Place::Local(id, i) => self.layout.get(&id).map(|l| (*l, i)),
            Place::Physical(a) => self.physical.get(&a).map(|l| (*l, 0)),
        }
        .ok_or_else(|| unsupported(s, "unsupported storage scope"))
    }
    fn mark_ready(&mut self, idx: usize) {
        if !self.facts[idx].ready {
            self.facts[idx].ready = true;
            self.unready = self.unready.saturating_sub(1);
        }
    }
    fn qubit(&mut self, p: Place, s: Span, reset: bool) -> Result<ir::QubitOperand> {
        let (l, i) = self.location(p, s)?;
        if reset {
            self.mark_ready(l.base + i);
        } else if !self.facts[l.base + i].ready {
            return Err(uninit(s, self.facts[l.base + i].span));
        }
        Ok(ir::QubitOperand::Static(ir::QubitId::new(
            l.index + i as u32,
        )))
    }
    fn emit(&mut self, b: ir::BlockId, op: Op) -> Result<()> {
        let s = op.span();
        self.instructions(1, s)?;
        push(&mut self.ir.blocks[b.index()].ops, op, s)?;
        Ok(())
    }
    fn measure(
        &mut self,
        source: ExprId,
        target: Option<&View>,
        b: ir::BlockId,
        s: Span,
    ) -> Result<()> {
        let v = self.view(source)?;
        if v.len() > self.ops {
            return Err(Diagnostic::error("lowered instruction limit exceeded")
                .with_code("Q3R001")
                .with_primary_label(s, "operation budget exhausted"));
        }
        for i in 0..v.len() {
            let qubit = self.qubit(place(v, i, s)?, s, false)?;
            let target = if let Some(t) = target {
                let (l, j) = self.location(place(t, i, s)?, s)?;
                self.mark_ready(l.base + j);
                let var = ir::VarId::new(l.index);
                Some(if self.ir.vars[var.index()].ty == ir::ClassicalType::Bit {
                    ir::AssignTarget::Var(var)
                } else {
                    ir::AssignTarget::Clbit(ir::ClbitRef::new(var, j as u32))
                })
            } else {
                None
            };
            self.emit(
                b,
                Op::Measure {
                    qubit,
                    target,
                    span: s,
                },
            )?;
        }
        Ok(())
    }
    fn statement(&mut self, id: StmtId, b: ir::BlockId, depth: usize) -> Result<()> {
        let node = &self.program().stmts[id.0];
        let s = node.span;
        if depth > 48 {
            return Err(limit(s));
        }
        self.spend(1, s)?;
        match &node.kind {
            Stmt::Declare { constant: true, .. } | Stmt::Alias { .. } => {}
            Stmt::Declare { name, init, .. } if depth == 0 => {
                let symbol = self.symbol(name.span)?;
                match self.binding(symbol) {
                    Binding::Quantum(v) => self.visible += v.len() as u32,
                    Binding::Classical(v) => {
                        if let Some(id) = init {
                            if let Expr::Measure(source) = self.program().exprs[id.0].kind {
                                self.measure(source, Some(v), b, s)?
                            } else {
                                self.initialize(symbol, v, *id, s)?
                            }
                        }
                    }
                    _ => return Err(unsupported(s, "unsupported classical storage type")),
                }
            }
            Stmt::Gate {
                name,
                params,
                qubits,
                body,
            } => self.define(name, params, qubits, body)?,
            Stmt::Call { duration, args, .. } => {
                if duration.is_some() {
                    return Err(unsupported(
                        s,
                        "gate duration designators are not supported in IR",
                    ));
                }
                self.call(id, args, s, b, None)?
            }
            Stmt::Delay { .. } | Stmt::Box { .. } => {
                return Err(unsupported(s, "timing statements are not supported in IR"));
            }
            Stmt::Measure { source, target } => {
                self.measure(*source, target.map(|t| self.view(t)).transpose()?, b, s)?
            }
            Stmt::Assign { target, op, value } => {
                if op != "=" {
                    return Err(unsupported(s, "IR has no classical assignment"));
                }
                let Expr::Measure(source) = self.program().exprs[value.0].kind else {
                    return Err(unsupported(s, "IR has no classical assignment"));
                };
                self.measure(source, Some(self.view(*target)?), b, s)?
            }
            Stmt::Reset(target) => {
                let v = self.view(*target)?;
                if v.len() > self.ops {
                    return Err(Diagnostic::error("lowered instruction limit exceeded")
                        .with_code("Q3R001")
                        .with_primary_label(s, "operation budget exhausted"));
                }
                for i in 0..v.len() {
                    let qubit = self.qubit(place(v, i, s)?, s, true)?;
                    self.emit(b, Op::Reset { qubit, span: s })?;
                }
            }
            Stmt::Barrier(args) => {
                let targets = if args.is_empty() {
                    if self.visible == self.ir.num_qubits {
                        ir::BarrierTargets::All
                    } else if self.physical.is_empty() {
                        ir::BarrierTargets::Prefix(self.visible)
                    } else {
                        return Err(unsupported(
                            s,
                            "implicit hardware barrier scope is ambiguous",
                        ));
                    }
                } else {
                    let mut qs = Vec::new();
                    let mut seen = HashSet::new();
                    for &arg in args {
                        let v = self.view(arg)?;
                        self.spend(v.len(), s)?;
                        qs.try_reserve(v.len()).map_err(|_| limit(s))?;
                        for i in 0..v.len() {
                            let (l, j) = self.location(place(v, i, s)?, s)?;
                            let operand =
                                ir::QubitOperand::Static(ir::QubitId::new(l.index + j as u32));
                            if !seen.contains(&operand) {
                                seen.try_reserve(1).map_err(|_| limit(s))?;
                                seen.insert(operand);
                                qs.push(operand);
                            }
                        }
                    }
                    ir::BarrierTargets::Qubits(qs)
                };
                self.emit(b, Op::Barrier { targets, span: s })?;
            }
            Stmt::Block(block) => self.body(block, b, depth + 1)?,
            Stmt::If {
                condition,
                then_block,
                else_block,
            } => self.branch(*condition, then_block, else_block.as_ref(), b, depth + 1, s)?,
            _ => return Err(unsupported(s, "unsupported statement or local storage")),
        }
        Ok(())
    }
    fn body(&mut self, block: &Block, b: ir::BlockId, depth: usize) -> Result<()> {
        for &id in &block.stmts {
            self.statement(id, b, depth)?
        }
        Ok(())
    }
}
fn place(v: &View, i: usize, s: Span) -> Result<Place> {
    v.get(i).ok_or_else(|| unsupported(s, "invalid selection"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lowering_budgets_reach_final_ir_verification() {
        let options = LowerOptions {
            max_work: 1234,
            max_ops: 2_000_000,
            ..LowerOptions::default()
        };
        let verify = verify_options(&options);
        assert_eq!(verify.max_work, 1234);
        assert_eq!(verify.max_ops, 2_000_000);
    }
}
