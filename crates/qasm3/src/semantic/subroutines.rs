//! Subroutine (`def`), external function (`extern`), `return`, and call validation.
use super::*;

/// Resolved dimension constraint for an array reference parameter.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ResolvedArrayDims {
    /// Fixed compile-time extents.
    Fixed(Shape),
    /// Arbitrary extents with fixed rank (`#dim = N`).
    Rank(usize),
}

/// Resolved formal parameter of a `def` or `extern`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum RoutineParam {
    /// Quantum argument passed by reference (`def` only).
    Quantum {
        /// Width in qubits.
        width: usize,
        /// True for scalar `qubit`, false for register `qubit[n]`.
        scalar: bool,
    },
    /// Classical scalar argument passed by value.
    Scalar(Value),
    /// Qualified array reference argument.
    ArrayRef {
        /// Whether writes are permitted.
        kind: ArrayRefKind,
        /// Scalar element type.
        element: ScalarType,
        /// Fixed shape or rank-only constraint.
        dims: ResolvedArrayDims,
    },
}

/// Checked signature and summary of a `def` or `extern`.
#[derive(Clone, Debug, PartialEq)]
pub struct RoutineSignature {
    /// Parameters in declaration order.
    pub params: Vec<RoutineParam>,
    /// Optional scalar return type (`None` for void).
    pub return_type: Option<Value>,
    /// True for `extern`, false for `def`.
    pub is_extern: bool,
    /// True if a `def` directly calls itself.
    pub recursive: bool,
    /// True if the routine performs quantum operations, measurements, mutable array writes, or calls an extern.
    pub has_side_effects: bool,
}

#[derive(Clone, Copy, Debug)]
pub(super) struct RoutineContext {
    pub(super) symbol: SymbolId,
    pub(super) return_type: Option<Value>,
    pub(super) recursive: bool,
    pub(super) has_side_effects: bool,
}

impl Checker<'_> {
    pub(super) fn def_stmt(
        &mut self,
        name: &Name,
        params: &[Param],
        return_type: Option<&Type>,
        body: &Block,
        span: Span,
    ) {
        if self.scopes.len() != 1 {
            self.issue(span, "Q3S003", "subroutine requires global scope");
            return;
        }
        if !self.spend(span, params.len().saturating_add(1)) {
            return;
        }
        let mut resolved_params = Vec::new();
        if !self.allocate(span, resolved_params.try_reserve(params.len())) {
            return;
        }
        for p in params {
            if let Some(rp) = self.resolve_param_type(&p.ty, true, p.span) {
                resolved_params.push(rp);
            } else {
                return;
            }
        }
        let ret = match return_type {
            Some(ty) => match self.resolve_return_type(ty) {
                Some(v) => Some(v),
                None => return,
            },
            None => None,
        };
        let initial_side_effects = resolved_params.iter().any(|p| {
            matches!(
                p,
                RoutineParam::Quantum { .. }
                    | RoutineParam::ArrayRef {
                        kind: ArrayRefKind::Mutable,
                        ..
                    }
            )
        });
        let sig = RoutineSignature {
            params: resolved_params.clone(),
            return_type: ret,
            is_extern: false,
            recursive: false,
            has_side_effects: initial_side_effects,
        };
        let Some(symbol) = self.define(name, Binding::Subroutine(sig)) else {
            return;
        };
        let r = self.resolved.subroutines.try_reserve(1);
        if self.allocate(span, r) {
            self.resolved.subroutines.push(symbol);
        }

        self.scopes.push(HashMap::new());
        let saved_routine = self.routine.replace(RoutineContext {
            symbol,
            return_type: ret,
            recursive: false,
            has_side_effects: initial_side_effects,
        });
        let saved_loop = self.loop_depth;
        self.loop_depth = 0;

        for (p, rp) in params.iter().zip(&resolved_params) {
            match *rp {
                RoutineParam::Quantum { width, scalar } => {
                    let view = View::whole(SymbolId(self.resolved.symbols.len()), width, scalar);
                    self.define(&p.name, Binding::Quantum(view));
                }
                RoutineParam::Scalar(Value::Bits { width, scalar }) => {
                    let view = View::whole(SymbolId(self.resolved.symbols.len()), width, scalar);
                    self.define(&p.name, Binding::Classical(view));
                }
                RoutineParam::Scalar(val) => {
                    self.define(&p.name, Binding::Value(val));
                }
                RoutineParam::ArrayRef {
                    kind,
                    element,
                    dims,
                } => {
                    let shape = match dims {
                        ResolvedArrayDims::Fixed(s) => s,
                        ResolvedArrayDims::Rank(rank) => Shape { dims: [0; 7], rank },
                    };
                    if let Some(id) =
                        self.define(&p.name, Binding::Value(Value::Array { element, shape }))
                        && kind == ArrayRefKind::Readonly
                    {
                        let r1 = self.immutable.try_reserve(1);
                        if self.allocate(p.span, r1) {
                            self.immutable.insert(id);
                        }
                        let r2 = self.readonly_arrays.try_reserve(1);
                        if self.allocate(p.span, r2) {
                            self.readonly_arrays.insert(id);
                        }
                    }
                }
            }
        }

        self.body(body);

        let ctx = self.routine.take();
        self.routine = saved_routine;
        self.loop_depth = saved_loop;
        self.scopes.pop();

        if let Some(ctx) = ctx {
            if let Binding::Subroutine(sig) = &mut self.resolved.symbols[symbol.0].kind {
                sig.recursive = ctx.recursive;
                sig.has_side_effects = ctx.has_side_effects;
            }
            if ctx.recursive {
                let r = self.resolved.recursive_subroutines.try_reserve(1);
                if self.allocate(span, r) {
                    self.resolved.recursive_subroutines.push(symbol);
                }
            }
        }

        if ret.is_some() && !self.block_exits(body) {
            self.issue(
                span,
                "Q3S005",
                "non-void subroutine may exit without returning a value",
            );
        }
    }

    pub(super) fn extern_stmt(
        &mut self,
        name: &Name,
        params: &[ParamType],
        return_type: Option<&Type>,
        span: Span,
    ) {
        if self.scopes.len() != 1 {
            self.issue(span, "Q3S003", "extern requires global scope");
            return;
        }
        if !self.spend(span, params.len().saturating_add(1)) {
            return;
        }
        let mut resolved_params = Vec::new();
        if !self.allocate(span, resolved_params.try_reserve(params.len())) {
            return;
        }
        for ty in params {
            if let Some(rp) = self.resolve_param_type(ty, false, span) {
                resolved_params.push(rp);
            } else {
                return;
            }
        }
        let ret = match return_type {
            Some(ty) => match self.resolve_return_type(ty) {
                Some(v) => Some(v),
                None => return,
            },
            None => None,
        };
        let sig = RoutineSignature {
            params: resolved_params,
            return_type: ret,
            is_extern: true,
            recursive: false,
            has_side_effects: true,
        };
        if let Some(symbol) = self.define(name, Binding::Extern(sig)) {
            let r = self.resolved.externs.try_reserve(1);
            if self.allocate(span, r) {
                self.resolved.externs.push(symbol);
            }
        }
    }

    pub(super) fn return_stmt(&mut self, value: Option<ExprId>, span: Span) {
        if self.in_durationof {
            self.issue(span, "Q3S003", "return is not allowed inside durationof");
            return;
        }
        let Some(ctx) = self.routine else {
            self.issue(span, "Q3S003", "return requires an enclosing subroutine");
            return;
        };
        match (ctx.return_type, value) {
            (None, None) => {}
            (None, Some(id)) => {
                self.error(
                    self.program.exprs[id.0].span,
                    "void subroutine cannot return a value",
                );
            }
            (Some(_), None) => {
                self.error(span, "non-void subroutine must return a value");
            }
            (Some(ret_ty), Some(id)) => {
                let expr_span = self.program.exprs[id.0].span;
                if let Expr::Measure(src) = self.program.exprs[id.0].kind {
                    self.mark_side_effect();
                    let Value::Bits { width, scalar } = ret_ty else {
                        self.error(
                            expr_span,
                            "measurement return requires a bit or bit register return type",
                        );
                        return;
                    };
                    if let Some(v) = self.view(src, true)
                        && (v.len() != width || v.is_scalar() != scalar)
                    {
                        self.error(
                            expr_span,
                            "measurement source and return type must have the same shape",
                        );
                    }
                    self.record_measurement(id, src);
                } else {
                    let val = self.eval(id);
                    if let Err(msg) = expr::convert(ret_ty, val, false) {
                        self.error(expr_span, msg);
                    }
                }
            }
        }
    }

    pub(super) fn mark_side_effect(&mut self) {
        if let Some(ctx) = &mut self.routine {
            ctx.has_side_effects = true;
        }
    }

    pub(super) fn call_routine_stmt(
        &mut self,
        symbol: SymbolId,
        sig: &RoutineSignature,
        args: &[ExprId],
        span: Span,
    ) {
        let _ = self.check_routine_call(symbol, sig, args, span, false);
    }

    pub(super) fn call_routine_expr(&mut self, name: &Name, args: &[ExprId]) -> Option<Value> {
        let (symbol, binding) = self.lookup(&name.text, name.span)?;
        let sig = match binding {
            Binding::Subroutine(s) | Binding::Extern(s) => s,
            _ => {
                self.error(name.span, "expected a callable function or subroutine");
                return Some(Value::Error);
            }
        };
        Some(self.check_routine_call(symbol, &sig, args, name.span, true))
    }

    fn check_routine_call(
        &mut self,
        symbol: SymbolId,
        sig: &RoutineSignature,
        args: &[ExprId],
        span: Span,
        value_context: bool,
    ) -> Value {
        if value_context && sig.return_type.is_none() {
            self.error(span, "void subroutine or extern cannot be used as a value");
            return Value::Error;
        }
        if let Some(ctx) = &mut self.routine {
            if ctx.symbol == symbol {
                ctx.recursive = true;
            }
            if sig.is_extern || sig.has_side_effects {
                ctx.has_side_effects = true;
            }
        }
        if args.len() != sig.params.len() {
            self.error(span, "incorrect number of call arguments");
            return Value::Error;
        }

        let mut q_args = Vec::new();
        let mut array_args: Vec<(SymbolId, ArrayRefKind, Span)> = Vec::new();

        for (&arg_id, param) in args.iter().zip(&sig.params) {
            let arg_span = self.program.exprs[arg_id.0].span;
            if matches!(
                &self.program.exprs[arg_id.0].kind,
                Expr::Binary { op, .. } if op == "++"
            ) {
                self.error(
                    arg_span,
                    "array concatenation cannot be passed directly as a call argument",
                );
                continue;
            }
            match *param {
                RoutineParam::Quantum { width, scalar } => {
                    self.mark_side_effect();
                    if let Some(view) = self.view(arg_id, true) {
                        if view.len() != width || view.is_scalar() != scalar {
                            self.error(arg_span, "quantum argument shape mismatch");
                        }
                        if self.allocate(arg_span, q_args.try_reserve(1)) {
                            q_args.push((arg_span, view));
                        }
                    }
                }
                RoutineParam::Scalar(expected) => {
                    let val = self.eval(arg_id);
                    if let Err(msg) = expr::convert(expected, val, false) {
                        self.error(arg_span, msg);
                    }
                }
                RoutineParam::ArrayRef {
                    kind,
                    element,
                    dims,
                } => {
                    let val = self.eval(arg_id);
                    match val {
                        Value::Error => continue,
                        Value::Array {
                            element: actual_elem,
                            shape: actual_shape,
                        } => {
                            if actual_elem != element {
                                self.error(arg_span, "array argument element type mismatch");
                                continue;
                            }
                            let shape_ok = match dims {
                                ResolvedArrayDims::Rank(r) => actual_shape.rank == r,
                                ResolvedArrayDims::Fixed(expected_shape) => {
                                    actual_shape.rank == expected_shape.rank
                                        && actual_shape.dims[..actual_shape.rank]
                                            .iter()
                                            .zip(&expected_shape.dims[..expected_shape.rank])
                                            .all(|(&a, &e)| a == e || a == 0 || e == 0)
                                }
                            };
                            if !shape_ok {
                                self.error(arg_span, "array argument shape mismatch");
                                continue;
                            }
                        }
                        _ => {
                            self.error(arg_span, "expected an array argument");
                            continue;
                        }
                    }
                    let root_sym = self.root_symbol(arg_id);
                    if kind == ArrayRefKind::Mutable {
                        self.mark_side_effect();
                        match root_sym {
                            Some(sym)
                                if self.immutable.contains(&sym)
                                    || self.readonly_arrays.contains(&sym) =>
                            {
                                self.error(
                                    arg_span,
                                    "cannot pass readonly or immutable array to mutable parameter",
                                );
                            }
                            None => {
                                self.error(
                                    arg_span,
                                    "mutable array parameter requires a writable array place",
                                );
                            }
                            Some(_) => {}
                        }
                    }
                    if let Some(sym) = root_sym
                        && self.allocate(arg_span, array_args.try_reserve(1))
                    {
                        array_args.push((sym, kind, arg_span));
                    }
                }
            }
        }

        // Check aliasing among quantum arguments in O(total width).
        let mut seen_qubits: HashMap<Place, Span> = HashMap::new();
        let mut any_dynamic_q = false;
        for &(arg_span, ref view) in &q_args {
            if !self.spend(arg_span, 1) {
                return Value::Error;
            }
            if view.is_dynamic() {
                any_dynamic_q = true;
                continue;
            }
            let mut reported = false;
            for k in 0..view.len() {
                if !self.spend(arg_span, 1) {
                    return Value::Error;
                }
                if let Some(p) = view.get(k) {
                    if let Some(&first_span) = seen_qubits.get(&p) {
                        if !reported {
                            self.report(
                                Diagnostic::error(
                                    "overlapping quantum arguments in subroutine call",
                                )
                                .with_code("Q3B001")
                                .with_primary_label(arg_span, "overlaps an earlier argument")
                                .with_secondary_label(first_span, "earlier argument"),
                            );
                            reported = true;
                        }
                    } else {
                        if !self.allocate(arg_span, seen_qubits.try_reserve(1)) {
                            return Value::Error;
                        }
                        seen_qubits.insert(p, arg_span);
                    }
                }
            }
        }
        if any_dynamic_q && q_args.len() > 1 {
            self.runtime_check(span, RuntimeCheckKind::Distinct);
        }

        // Check mutable aliasing among array reference arguments in O(N).
        let mut seen_arrays: HashMap<SymbolId, (ArrayRefKind, Span)> = HashMap::new();
        for &(sym, kind, arg_span) in &array_args {
            if !self.spend(arg_span, 1) {
                return Value::Error;
            }
            if let Some(&(prev_kind, prev_span)) = seen_arrays.get(&sym) {
                if prev_kind == ArrayRefKind::Mutable || kind == ArrayRefKind::Mutable {
                    self.report(
                        Diagnostic::error("mutable array argument aliases another argument")
                            .with_code("Q3B001")
                            .with_primary_label(arg_span, "aliases an earlier array")
                            .with_secondary_label(prev_span, "earlier array argument"),
                    );
                }
                if kind == ArrayRefKind::Mutable && prev_kind != ArrayRefKind::Mutable {
                    seen_arrays.insert(sym, (kind, arg_span));
                }
            } else {
                if !self.allocate(arg_span, seen_arrays.try_reserve(1)) {
                    return Value::Error;
                }
                seen_arrays.insert(sym, (kind, arg_span));
            }
        }

        // Subroutine and extern calls never yield compile-time constants.
        sig.return_type
            .map(Value::runtime_only)
            .unwrap_or(Value::Error)
    }

    fn resolve_param_type(
        &mut self,
        ty: &ParamType,
        allow_quantum: bool,
        span: Span,
    ) -> Option<RoutineParam> {
        match ty {
            ParamType::Scalar(t) => {
                let kw = t.name.text.as_str();
                if matches!(kw, "qubit" | "qreg") {
                    if !allow_quantum {
                        self.error(
                            t.name.span,
                            "extern functions cannot accept quantum parameters",
                        );
                        return None;
                    }
                    let width = match t.width {
                        Some(id) => self.positive(id)?,
                        None => 1,
                    };
                    if width > self.options.max_width {
                        self.issue(span, "Q3R001", "parameter width limit exceeded");
                        return None;
                    }
                    return Some(RoutineParam::Quantum {
                        width,
                        scalar: t.width.is_none(),
                    });
                }
                if kw == "stretch" {
                    self.error(t.name.span, "stretch cannot be used as a parameter type");
                    return None;
                }
                if kw == "array" {
                    self.error(
                        t.name.span,
                        "array parameter must be qualified with readonly or mutable",
                    );
                    return None;
                }
                let val = self.declared_type(t);
                if val == Value::Error {
                    None
                } else {
                    Some(RoutineParam::Scalar(val))
                }
            }
            ParamType::ArrayRef {
                kind,
                element,
                dimensions,
            } => {
                let elem_val = self.declared_type(element);
                let Some(elem_scalar) = elem_val.scalar_type() else {
                    if elem_val != Value::Error {
                        self.error(element.name.span, "array element type must be scalar");
                    }
                    return None;
                };
                let dims = match dimensions {
                    ArrayRefDims::Fixed(ids) => {
                        if ids.is_empty() || ids.len() > 7 {
                            self.error(span, "array must have between 1 and 7 dimensions");
                            return None;
                        }
                        let mut d = [0usize; 7];
                        let mut total = 1usize;
                        for (i, &id) in ids.iter().enumerate() {
                            let ext = self.positive(id)?;
                            let Some(next) = total.checked_mul(ext) else {
                                self.issue(span, "Q3R001", "array size overflow");
                                return None;
                            };
                            if next > self.options.max_width {
                                self.issue(span, "Q3R001", "array element count limit exceeded");
                                return None;
                            }
                            total = next;
                            d[i] = ext;
                        }
                        ResolvedArrayDims::Fixed(Shape {
                            dims: d,
                            rank: ids.len(),
                        })
                    }
                    ArrayRefDims::Dim(id) => {
                        let rank = self.positive(*id)?;
                        if !(1..=7).contains(&rank) {
                            self.error(span, "array #dim must be between 1 and 7");
                            return None;
                        }
                        ResolvedArrayDims::Rank(rank)
                    }
                };
                Some(RoutineParam::ArrayRef {
                    kind: *kind,
                    element: elem_scalar,
                    dims,
                })
            }
        }
    }

    fn resolve_return_type(&mut self, ty: &Type) -> Option<Value> {
        let kw = ty.name.text.as_str();
        if matches!(kw, "qubit" | "qreg" | "array" | "stretch" | "void") {
            self.error(ty.name.span, "unsupported return type");
            return None;
        }
        let val = self.declared_type(ty);
        (val != Value::Error).then_some(val)
    }

    fn root_symbol(&self, mut id: ExprId) -> Option<SymbolId> {
        let mut steps = 0usize;
        while steps < 64 {
            steps += 1;
            match &self.program.exprs[id.0].kind {
                Expr::Ident(name) => {
                    return self.scopes.iter().rev().find_map(|s| s.get(name)).copied();
                }
                Expr::Paren(inner) => id = *inner,
                Expr::Index { base, .. } | Expr::MultiIndex { base, .. } => id = *base,
                _ => return None,
            }
        }
        None
    }

    /// Conservatively checks whether every execution path through `block`
    /// terminates via `return` or `end` (without executing loops).
    fn block_exits(&self, block: &Block) -> bool {
        self.stmts_exit(&block.stmts, 0)
    }

    fn stmts_exit(&self, stmts: &[StmtId], depth: usize) -> bool {
        if depth >= 48 {
            return false;
        }
        for &id in stmts {
            if self.stmt_exits(id, depth + 1) {
                return true;
            }
        }
        false
    }

    fn stmt_exits(&self, id: StmtId, depth: usize) -> bool {
        if depth >= 48 {
            return false;
        }
        match &self.program.stmts[id.0].kind {
            Stmt::Return(_) | Stmt::End => true,
            Stmt::Block(b) | Stmt::Box { body: b, .. } => self.stmts_exit(&b.stmts, depth + 1),
            Stmt::Annotated { stmt, .. } => self.stmt_exits(*stmt, depth + 1),
            Stmt::If {
                then_block,
                else_block: Some(other),
                ..
            } => {
                self.stmts_exit(&then_block.stmts, depth + 1)
                    && self.stmts_exit(&other.stmts, depth + 1)
            }
            Stmt::Switch { cases, .. } => {
                let has_default = cases.iter().any(|c| c.labels.is_empty());
                has_default
                    && cases
                        .iter()
                        .all(|c| self.stmts_exit(&c.body.stmts, depth + 1))
            }
            _ => false,
        }
    }
}
