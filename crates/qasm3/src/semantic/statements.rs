//! Scope, declaration, measurement and gate contracts.
use super::*;

impl Checker<'_> {
    pub(super) fn body(&mut self, body: &Block) {
        for &stmt in &body.stmts {
            if self.halted {
                break;
            }
            self.statement(stmt)
        }
    }
    pub(super) fn block(&mut self, body: &Block) {
        self.scopes.push(HashMap::new());
        self.body(body);
        self.scopes.pop();
    }
    pub(super) fn statement(&mut self, id: StmtId) {
        let node = &self.program.stmts[id.0];
        let span = node.span;
        if !self.spend(span, 1) {
            return;
        }
        if self.gate.is_some()
            && !matches!(
                node.kind,
                Stmt::Call { .. }
                    | Stmt::Alias { .. }
                    | Stmt::Barrier(_)
                    | Stmt::Delay { .. }
                    | Stmt::Annotated { .. }
                    | Stmt::For { .. }
                    | Stmt::While { .. }
                    | Stmt::Block(_)
                    | Stmt::Break
                    | Stmt::Continue
                    | Stmt::Error
            )
        {
            self.issue(
                span,
                "Q3S003",
                "unsupported or non-unitary statement inside a gate",
            );
            return;
        }
        match &node.kind {
            Stmt::Include(_) => self.issue(span, "Q3S003", "include requires global scope"),
            Stmt::Declare {
                ty,
                name,
                constant,
                init,
            } => self.declare_stmt(ty, name, *constant, *init),
            Stmt::Io { input, ty, name } => self.io_stmt(*input, ty, name, span),
            Stmt::Alias { name, parts } => {
                if let Some(v) = self.alias(parts, span) {
                    self.define(name, Binding::Quantum(v));
                }
            }
            Stmt::Gate {
                name,
                params,
                qubits,
                body,
            } => {
                if self.scopes.len() != 1 {
                    self.issue(span, "Q3S003", "gate requires global scope");
                    return;
                }
                let Some(symbol) = self.define(
                    name,
                    Binding::Gate {
                        parameters: params.len(),
                        qubits: qubits.len(),
                    },
                ) else {
                    return;
                };
                // Both lists are independently bounded by the token count.
                if !self.spend(span, params.len()) || !self.spend(span, qubits.len()) {
                    return;
                }
                self.gate = Some(symbol);
                self.scopes.push(HashMap::new());
                for param in params {
                    self.define(
                        param,
                        Binding::Value(Value::Angle {
                            width: None,
                            value: None,
                        }),
                    );
                }
                for q in qubits {
                    self.define(
                        q,
                        Binding::Quantum(View::whole(
                            SymbolId(self.resolved.symbols.len()),
                            1,
                            true,
                        )),
                    );
                }
                self.body(body);
                self.scopes.pop();
                self.gate = None;
            }
            Stmt::Call {
                name,
                modifiers,
                duration,
                args,
                operands,
            } => {
                self.call(id, name, modifiers, *duration, args, operands);
            }
            Stmt::Def {
                name,
                params,
                return_type,
                body,
            } => self.def_stmt(name, params, return_type.as_ref(), body, span),
            Stmt::Extern {
                name,
                params,
                return_type,
            } => self.extern_stmt(name, params, return_type.as_ref(), span),
            Stmt::Return(value) => self.return_stmt(*value, span),
            Stmt::Delay { duration, operands } => self.delay_stmt(*duration, operands, span),
            Stmt::Box { duration, body } => self.box_stmt(*duration, body),
            Stmt::Pragma(_) => self.record_directive(span, true),
            Stmt::Annotated { annotations, stmt } => {
                for ann in annotations {
                    self.record_directive(ann.span, false);
                }
                self.statement(*stmt);
            }
            Stmt::DefcalGrammar(g) => self.defcalgrammar_stmt(g, span),
            Stmt::Cal(_) => self.cal_stmt(span),
            Stmt::Defcal {
                target,
                args,
                operands,
                return_type,
                ..
            } => self.defcal_stmt(target, args, operands, return_type.as_ref(), span),
            Stmt::Reset(target) => {
                self.mark_side_effect();
                self.view(*target, true);
            }
            Stmt::Barrier(args) => {
                self.mark_side_effect();
                for &arg in args {
                    self.view(arg, true);
                }
            }
            Stmt::Measure { source, target } => {
                self.mark_side_effect();
                if let Some(target) = target {
                    self.measure_to_target(*source, *target, span);
                } else {
                    self.view(*source, true);
                }
            }
            Stmt::Assign { target, op, value } => self.assign_stmt(*target, op, *value, span),
            Stmt::If { .. }
            | Stmt::While { .. }
            | Stmt::For { .. }
            | Stmt::Switch { .. }
            | Stmt::Break
            | Stmt::Continue
            | Stmt::End
            | Stmt::Block(_) => self.control(&node.kind, span),
            Stmt::Expr(expr) => {
                self.eval(*expr);
            }
            Stmt::Error => *self.failed = true,
        }
    }
    pub(super) fn record_measurement(&mut self, id: ExprId, source: ExprId) {
        if let Some(ExpressionType::Quantum { width, scalar }) =
            self.resolved.expression_type(self.instance, source)
        {
            self.record_type(id, ExpressionType::Classical(Value::Bits { width, scalar }));
        }
    }
    pub(super) fn measure_to_target(&mut self, source: ExprId, target: ExprId, span: Span) {
        let Some(root_sym) = self.lvalue_root(target) else {
            self.error(
                self.program.exprs[target.0].span,
                "invalid assignment target",
            );
            return;
        };
        if self.immutable.contains(&root_sym) {
            self.error(
                self.program.exprs[target.0].span,
                "cannot assign to const, input, readonly, or stretch variable",
            );
            return;
        }
        if matches!(
            self.resolved.symbols[root_sym.0].kind,
            Binding::Classical(_)
        ) {
            if let Some(v) = self.view(target, false) {
                self.measure(source, &v, span);
            }
            return;
        }
        let target_ty = self.eval(target);
        match target_ty {
            Value::Bits { width, scalar } | Value::BitString { width, scalar, .. } => {
                if let Some(v) = self.view(source, true)
                    && (v.len() != width || v.is_scalar() != scalar)
                {
                    self.error(
                        span,
                        "measurement source and destination must have the same shape",
                    );
                }
            }
            Value::Error => {}
            _ => self.error(
                self.program.exprs[target.0].span,
                "expected writable bit storage",
            ),
        }
    }
    pub(super) fn measure(&mut self, source: ExprId, target: &View, span: Span) {
        if let Some(v) = self.view(source, true)
            && (v.len() != target.len() || v.is_scalar() != target.is_scalar())
        {
            self.error(
                span,
                "measurement source and destination must have the same shape",
            )
        }
    }
    pub(super) fn write(&mut self, target: &View, id: ExprId) {
        let node = &self.program.exprs[id.0];
        if let Expr::Measure(source) = node.kind {
            self.measure(source, target, node.span);
            self.record_measurement(id, source);
        } else {
            match self.eval(id).promoted() {
                Value::Bits { width, scalar } | Value::BitString { width, scalar, .. }
                    if width == target.len() && (scalar == target.is_scalar() || width == 1) => {}
                Value::Int(Some(0 | 1)) | Value::Bool(_) if target.is_scalar() => {}
                Value::Error => {}
                _ => self.error(node.span, "expected a matching bit value"),
            }
        }
    }
    fn numeric(&mut self, id: ExprId) -> Option<()> {
        match self.eval(id).promoted() {
            Value::Int(_) | Value::Real(_) | Value::Angle { .. } => Some(()),
            Value::Error => None,
            _ => {
                self.error(
                    self.program.exprs[id.0].span,
                    "expected numeric gate argument",
                );
                None
            }
        }
    }
    fn call(
        &mut self,
        stmt: StmtId,
        name: &Name,
        modifiers: &[Modifier],
        duration: Option<ExprId>,
        args: &[ExprId],
        operands: &[ExprId],
    ) -> Option<()> {
        let (gate, binding) = self.lookup(&name.text, name.span)?;
        let (parameters, qubits) = match binding {
            Binding::Gate { parameters, qubits } => (parameters, qubits),
            Binding::Standard(g) => (g.parameters, g.qubits),
            Binding::Subroutine(sig) | Binding::Extern(sig) => {
                if self.gate.is_some() {
                    self.issue(
                        name.span,
                        "Q3S003",
                        "cannot call a subroutine or extern inside a gate",
                    );
                    return None;
                }
                if !modifiers.is_empty() {
                    self.error(name.span, "gate modifiers cannot be applied to subroutines");
                    return None;
                }
                if duration.is_some() {
                    self.error(
                        name.span,
                        "duration designator cannot be applied to subroutines",
                    );
                    return None;
                }
                if !operands.is_empty() {
                    self.error(
                        name.span,
                        "subroutine quantum arguments must be passed inside parentheses",
                    );
                    return None;
                }
                self.call_routine_stmt(gate, &sig, args, name.span);
                return Some(());
            }
            _ => {
                self.error(name.span, "expected a gate or subroutine");
                return None;
            }
        };
        if let Some(dur) = duration {
            self.check_duration_arg(dur, true);
        }
        self.mark_side_effect();
        if Some(gate) == self.gate {
            self.issue(name.span, "Q3S004", "recursive gate call");
            return None;
        }
        if args.len() != parameters {
            self.error(name.span, "incorrect number of gate parameters");
            return None;
        }
        for &arg in args {
            self.numeric(arg)?
        }
        let mut bound = Vec::new();
        if !self.spend(name.span, modifiers.len())
            || !self.allocate(name.span, bound.try_reserve(modifiers.len()))
        {
            return None;
        }
        let mut controls = 0usize;
        for m in modifiers {
            let site = m.name.span;

            bound.push(match m.name.text.as_str() {
                "ctrl" | "negctrl" => {
                    let count = match m.arg {
                        Some(id) => self.positive(id)?,
                        None => 1,
                    };
                    let offset = controls;
                    let Some(total) = controls.checked_add(count) else {
                        self.error(site, "control count overflow");
                        return None;
                    };
                    controls = total;
                    BoundModifier::Control {
                        negative: m.name.text == "negctrl",
                        offset,
                        count,
                    }
                }
                "inv" => BoundModifier::Inverse,
                "pow" => {
                    let Some(arg) = m.arg else {
                        self.error(site, "missing exponent");
                        return None;
                    };
                    self.numeric(arg)?;
                    BoundModifier::Power(arg)
                }
                _ => {
                    self.error(site, "unknown gate modifier");
                    return None;
                }
            });
        }
        if controls.checked_add(qubits) != Some(operands.len()) {
            self.error(name.span, "incorrect number of controls and targets");
            return None;
        }
        let plan = self.broadcast(operands, name.span)?;
        let reservation = self.resolved.calls.try_reserve(1);
        if !self.allocate(name.span, reservation) {
            return None;
        }
        self.resolved.calls.push(Call {
            instance: self.instance,
            stmt,
            gate,
            modifiers: bound,
            plan,
        });
        Some(())
    }
}
