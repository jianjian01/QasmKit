//! Type-check control flow without executing the program or expanding ranges.
use super::*;

impl Checker<'_> {
    pub(super) fn control(&mut self, stmt: &Stmt, span: Span) {
        match stmt {
            Stmt::If {
                condition,
                then_block,
                else_block,
            } => {
                self.condition(*condition);
                self.block(then_block);
                if let Some(other) = else_block {
                    self.block(other);
                }
            }
            Stmt::Block(body) => self.block(body),
            Stmt::While { condition, body } => {
                self.condition(*condition);
                self.loop_depth += 1;
                self.block(body);
                self.loop_depth -= 1;
            }
            Stmt::For {
                ty,
                name,
                iterable,
                body,
            } => {
                let target = self.declared_type(ty);
                if matches!(target, Value::Array { .. }) {
                    self.error(ty.name.span, "loop variable must be scalar");
                }
                self.iterable(iterable, target, span);
                // The variable is a mutable copy local to the body. Its name
                // must not shadow an outer binding in the iterable itself.
                self.scopes.push(HashMap::new());
                self.define(name, Binding::Value(target));
                self.loop_depth += 1;
                self.body(body);
                self.loop_depth -= 1;
                self.scopes.pop();
            }
            Stmt::Switch { value, cases } => self.switch(*value, cases, span),
            Stmt::Break | Stmt::Continue if self.loop_depth == 0 => {
                self.issue(
                    span,
                    "Q3S003",
                    "loop jump requires an enclosing for or while",
                );
            }
            Stmt::End | Stmt::Break | Stmt::Continue => {}
            _ => self.issue(span, "Q3S003", "unsupported control statement"),
        }
    }

    fn condition(&mut self, id: ExprId) {
        let value = self.eval(id);
        self.check_conversion(Value::Bool(None), value, id);
    }

    fn check_conversion(&mut self, target: Value, value: Value, id: ExprId) {
        if let Err(message) = expr::convert(target, value, false) {
            self.error(self.program.exprs[id.0].span, message);
        }
    }

    fn iterable(&mut self, iterable: &Selection, target: Value, span: Span) {
        match iterable {
            Selection::Set(items) => {
                for &id in items {
                    if self.halted {
                        break;
                    }
                    let value = self.eval(id);
                    self.check_conversion(target, value, id);
                }
            }
            Selection::Range { start, step, stop } => {
                if start.is_none() || stop.is_none() {
                    self.error(span, "for range requires both endpoints");
                }
                for id in [*start, *step, *stop].into_iter().flatten() {
                    let location = self.program.exprs[id.0].span;
                    let value = self.eval(id);
                    match value.promoted() {
                        Value::Int(n) if Some(id) == *step => match n {
                            Some(0) => self.error(location, "for range step must be nonzero"),
                            None => self.runtime_check(location, RuntimeCheckKind::NonzeroStep(id)),
                            _ => {}
                        },
                        Value::Int(_) => self.check_conversion(target, value, id),
                        Value::Error => {}
                        _ => self.error(location, "for range requires integer expressions"),
                    }
                }
            }
            Selection::Single(id) => {
                let item = match self.eval(*id) {
                    Value::Array { element, shape } if shape.rank == 1 => element.runtime(),
                    Value::Bits { scalar: false, .. } => Value::Bits {
                        width: 1,
                        scalar: true,
                    },
                    Value::Error => return,
                    _ => {
                        self.error(
                            self.program.exprs[id.0].span,
                            "expected a bit register or one-dimensional array",
                        );
                        return;
                    }
                };
                self.check_conversion(target, item, *id);
            }
        }
    }

    fn switch(&mut self, value: ExprId, cases: &[SwitchCase], span: Span) {
        if !matches!(self.eval(value).promoted(), Value::Int(_) | Value::Error) {
            self.error(
                self.program.exprs[value.0].span,
                "switch requires an integer expression",
            );
        }
        if !cases.iter().any(|case| !case.labels.is_empty()) {
            self.error(span, "switch requires at least one case");
        }
        let mut labels = HashMap::new();
        let mut default_seen = false;
        for case in cases {
            if !self.spend(case.span, 1) {
                return;
            }
            if case.labels.is_empty() {
                if default_seen {
                    self.error(case.span, "duplicate default");
                }
                default_seen = true;
            } else if default_seen {
                self.error(case.span, "case cannot follow default");
            }
            for &id in &case.labels {
                if self.halted {
                    return;
                }
                let Some(n) = self.integer_constant(id) else {
                    continue;
                };
                let location = self.program.exprs[id.0].span;
                if let Some(&first) = labels.get(&n) {
                    self.report(
                        Diagnostic::error("duplicate switch label")
                            .with_code("Q3S001")
                            .with_primary_label(location, "repeated value")
                            .with_secondary_label(first, "first occurrence"),
                    );
                } else if self.allocate(location, labels.try_reserve(1)) {
                    labels.insert(n, location);
                }
            }
            self.block(&case.body);
        }
    }
}
