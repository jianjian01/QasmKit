//! Static storage identities, ordered selections and broadcast pairing.
use super::*;
use std::sync::Arc;

/// Canonical identity, independent of aliases and source spelling.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Place {
    /// Declaration and zero-based element (zero for scalars).
    Local(SymbolId, usize),
    /// Sparse device label.
    Physical(u64),
}
#[derive(Debug, Clone)]
enum Storage {
    Whole(SymbolId, usize),
    One(Place),
    // A slice of an allocation. All endpoints were checked before construction.
    Slice {
        id: SymbolId,
        first: usize,
        step: i128,
        count: usize,
    },
    Selected(Arc<[Place]>),
    Dynamic(usize),
}
/// Ordered, nonempty storage view. Whole registers take constant space.
#[derive(Debug, Clone)]
pub struct View {
    storage: Storage,
    scalar: bool,
}
impl View {
    pub(super) fn whole(id: SymbolId, width: usize, scalar: bool) -> Self {
        Self {
            storage: Storage::Whole(id, width),
            scalar,
        }
    }
    fn one(place: Place) -> Self {
        Self {
            storage: Storage::One(place),
            scalar: true,
        }
    }
    fn selected(places: Vec<Place>) -> Self {
        Self {
            storage: Storage::Selected(places.into()),
            scalar: false,
        }
    }
    fn dynamic(width: usize, scalar: bool) -> Self {
        Self {
            storage: Storage::Dynamic(width),
            scalar,
        }
    }
    /// Number of underlying elements.
    pub fn len(&self) -> usize {
        match &self.storage {
            Storage::Whole(_, width) => *width,
            Storage::One(_) => 1,
            Storage::Slice { count, .. } => *count,
            Storage::Selected(p) => p.len(),
            Storage::Dynamic(width) => *width,
        }
    }
    /// Whether this view depends on a runtime index.
    pub fn is_dynamic(&self) -> bool {
        matches!(self.storage, Storage::Dynamic(_))
    }
    /// Whether there are no elements.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
    /// Only scalar operands can repeat across an arbitrary register width.
    pub fn is_scalar(&self) -> bool {
        self.scalar
    }
    /// Resolve a view index without materializing the register.
    pub fn get(&self, i: usize) -> Option<Place> {
        match &self.storage {
            Storage::Whole(id, width) => (i < *width).then_some(Place::Local(*id, i)),
            Storage::One(p) => (i == 0).then_some(*p),
            Storage::Slice {
                id,
                first,
                step,
                count,
            } => (i < *count)
                .then(|| Place::Local(*id, (*first as i128 + step * i as i128) as usize)),
            Storage::Selected(p) => p.get(i).copied(),
            Storage::Dynamic(_) => None,
        }
    }
}
/// Checked argument views shared by all lanes of a gate application.
#[derive(Debug, Clone)]
pub struct BroadcastPlan {
    width: usize,
    operands: Vec<View>,
}
impl BroadcastPlan {
    /// Number of calls after broadcasting.
    pub fn width(&self) -> usize {
        self.width
    }
    /// Control and target views in source order.
    pub fn operands(&self) -> &[View] {
        &self.operands
    }
    /// Returns `true` when every operand in the broadcast plan is statically resolved.
    pub fn is_static(&self) -> bool {
        self.operands.iter().all(|v| !v.is_dynamic())
    }
    /// Resolve one call lazily, repeating only scalar operands.
    ///
    /// Returns `None` if `i >= self.width()` or if any operand is dynamic, so
    /// callers never observe a truncated operand list.
    pub fn lane(&self, i: usize) -> Option<impl Iterator<Item = Place> + '_> {
        (i < self.width && self.is_static()).then(|| {
            self.operands
                .iter()
                .filter_map(move |v| v.get(if v.scalar { 0 } else { i }))
        })
    }
}
impl Checker<'_> {
    pub(super) fn view(&mut self, id: ExprId, quantum: bool) -> Option<View> {
        let view = self.view_inner(id, quantum)?;
        let width = view.len();
        let scalar = view.is_scalar();
        self.record_type(
            id,
            if quantum {
                ExpressionType::Quantum { width, scalar }
            } else {
                ExpressionType::Classical(Value::Bits { width, scalar })
            },
        );
        if !view.is_dynamic() {
            self.cache_view(id, view.clone());
        }
        Some(view)
    }
    fn view_inner(&mut self, id: ExprId, quantum: bool) -> Option<View> {
        let node = &self.program.exprs[id.0];
        let span = node.span;
        if !self.spend(span, 1) {
            return None;
        }
        if self.depth >= 48 {
            self.issue(span, "Q3R001", "selection nesting limit exceeded");
            return None;
        }
        match &node.kind {
            Expr::Ident(name) => match self.lookup(name, span)?.1 {
                Binding::Quantum(v) if quantum => Some(v),
                Binding::Classical(v) if !quantum => Some(v),
                _ => {
                    self.error(
                        span,
                        if quantum {
                            "expected a quantum operand"
                        } else {
                            "expected writable bit storage"
                        },
                    );
                    None
                }
            },
            Expr::Hardware(raw) if quantum && self.gate.is_none() => {
                let Ok(address) = raw[1..].parse::<u64>() else {
                    self.error(span, "unsupported hardware address");
                    return None;
                };
                self.resolved.physical_qubits.insert(address);
                Some(View::one(Place::Physical(address)))
            }
            Expr::Index { base, selection } => {
                self.depth += 1;
                let result = self
                    .view(*base, quantum)
                    .and_then(|view| self.select(view, selection, span, quantum));
                self.depth -= 1;
                result
            }
            Expr::Paren(inner) => {
                self.depth += 1;
                let result = self.view(*inner, quantum);
                self.depth -= 1;
                result
            }
            _ => {
                self.error(span, "invalid storage operand in this context");
                None
            }
        }
    }
    fn index(&mut self, id: ExprId, len: usize, allow_dynamic: bool) -> Option<Option<usize>> {
        if allow_dynamic {
            let loc = self.program.exprs[id.0].span;
            return match self.eval(id).promoted() {
                Value::Int(Some(n)) => {
                    let i = if n < 0 { n + len as i128 } else { n };
                    if i < 0 || i >= len as i128 {
                        self.error(loc, "index outside register");
                        None
                    } else {
                        Some(Some(i as usize))
                    }
                }
                Value::Int(None) => {
                    self.dynamic_index(id, len);
                    Some(None)
                }
                Value::Error => None,
                _ => {
                    self.error(loc, "expected integer index");
                    None
                }
            };
        }
        let n = self.integer_constant(id)?;
        let i = if n < 0 { n + len as i128 } else { n };
        if i < 0 || i >= len as i128 {
            self.error(self.program.exprs[id.0].span, "index outside register");
            return None;
        }
        Some(Some(i as usize))
    }
    fn reserve_places(&mut self, out: &mut Vec<Place>, len: usize, span: Span) -> Option<()> {
        if len > self.options.max_width.saturating_sub(out.len()) {
            self.issue(span, "Q3R001", "view width limit exceeded");
            return None;
        }
        if !self.spend(span, len) {
            return None;
        }
        if out.try_reserve(len).is_err() {
            self.issue(span, "Q3R001", "view allocation failed");
            return None;
        }
        Some(())
    }
    fn select(
        &mut self,
        base: View,
        selection: &Selection,
        span: Span,
        quantum: bool,
    ) -> Option<View> {
        if base.scalar {
            self.error(span, "cannot index a scalar");
            return None;
        }
        let allow_dynamic = !quantum || self.options.dynamic_qubit_indices;
        let len = base.len();
        let mut out = Vec::new();
        match selection {
            Selection::Single(id) => {
                let idx = self.index(*id, len, allow_dynamic)?;
                if base.is_dynamic() {
                    return Some(View::dynamic(1, true));
                }
                return Some(match idx {
                    Some(i) => View::one(base.get(i)?),
                    None => View::dynamic(1, true),
                });
            }
            Selection::Set(ids) => {
                self.reserve_places(&mut out, ids.len(), span)?;
                let mut seen = HashSet::new();
                if !self.allocate(span, seen.try_reserve(ids.len())) {
                    return None;
                }
                let mut any_dynamic = base.is_dynamic();
                for &id in ids {
                    match self.index(id, len, allow_dynamic)? {
                        Some(i) if !any_dynamic => {
                            let p = base.get(i)?;
                            if !seen.insert(p) {
                                self.error(self.program.exprs[id.0].span, "duplicate selection");
                                return None;
                            }
                            out.push(p);
                        }
                        _ => any_dynamic = true,
                    }
                }
                if any_dynamic {
                    if ids.is_empty() {
                        self.error(span, "empty register selection");
                        return None;
                    }
                    if quantum && ids.len() > 1 {
                        self.runtime_check(span, RuntimeCheckKind::Distinct);
                    }
                    return Some(View::dynamic(ids.len(), false));
                }
            }
            Selection::Range { start, step, stop } => {
                let step = match step {
                    Some(id) => self.integer_constant(*id)?,
                    None => 1,
                };
                if step == 0 {
                    self.error(span, "slice stride cannot be zero");
                    return None;
                }
                let first = match start {
                    Some(id) => self.index(*id, len, false)??,
                    None if step < 0 => len - 1,
                    None => 0,
                };
                let last = match stop {
                    Some(id) => self.index(*id, len, false)??,
                    None if step < 0 => 0,
                    None => len - 1,
                };
                if (step > 0 && first <= last) || (step < 0 && first >= last) {
                    let count = 1 + (first.abs_diff(last) as u128 / step.unsigned_abs()) as usize;
                    if base.is_dynamic() {
                        return Some(View::dynamic(count, false));
                    }
                    if let Storage::Whole(id, _) = base.storage {
                        return Some(View {
                            storage: Storage::Slice {
                                id,
                                first,
                                step,
                                count,
                            },
                            scalar: false,
                        });
                    }
                    self.reserve_places(&mut out, count, span)?;
                    for lane in 0..count {
                        // The stride product is bounded by the endpoint distance.
                        out.push(base.get((first as i128 + step * lane as i128) as usize)?);
                    }
                }
            }
        }
        if out.is_empty() {
            self.error(span, "empty register selection");
            return None;
        }
        Some(View::selected(out))
    }
    pub(super) fn alias(&mut self, parts: &[ExprId], span: Span) -> Option<View> {
        let mut out = Vec::new();
        let mut seen = HashSet::new();
        let mut any_dynamic = false;
        let mut total = 0usize;
        for &id in parts {
            let v = self.view(id, true)?;
            let site = self.program.exprs[id.0].span;
            if matches!(v.get(0), Some(Place::Physical(_))) {
                self.error(site, "physical qubits cannot be aliased");
                return None;
            }
            total = total.checked_add(v.len()).or_else(|| {
                self.issue(span, "Q3R001", "alias width limit exceeded");
                None
            })?;
            if total > self.options.max_width {
                self.issue(span, "Q3R001", "alias width limit exceeded");
                return None;
            }
            if parts.len() == 1 {
                return Some(v);
            }
            if v.is_dynamic() {
                if !any_dynamic {
                    self.runtime_check(site, RuntimeCheckKind::Distinct);
                    any_dynamic = true;
                }
                continue;
            }
            if !any_dynamic {
                self.reserve_places(&mut out, v.len(), site)?;
            } else if !self.spend(site, v.len()) {
                return None;
            }
            if !self.allocate(site, seen.try_reserve(v.len())) {
                return None;
            }
            for i in 0..v.len() {
                let p = v.get(i)?;
                if !seen.insert(p) {
                    self.error(site, "overlapping alias operands");
                    return None;
                }
                if !any_dynamic {
                    out.push(p);
                }
            }
        }
        if any_dynamic {
            if total == 0 {
                self.error(span, "empty alias");
                return None;
            }
            return Some(View::dynamic(total, false));
        }
        if out.is_empty() {
            self.error(span, "empty alias");
            return None;
        }
        Some(View::selected(out))
    }
    // Look up the operand spelling only on a conflict. The declaration of
    // the alias and the allocation it selects can be in different files.
    fn alias_site(&self, mut arg: ExprId, allocation: SymbolId) -> Option<Span> {
        loop {
            match &self.program.exprs[arg.0].kind {
                Expr::Index { base, .. } | Expr::Paren(base) => arg = *base,
                Expr::Ident(name) => {
                    let id = *self.scopes.iter().rev().find_map(|scope| scope.get(name))?;
                    return (id != allocation).then(|| self.resolved.symbols[id.0].span);
                }
                _ => return None,
            }
        }
    }
    pub(super) fn broadcast(&mut self, args: &[ExprId], span: Span) -> Option<BroadcastPlan> {
        let mut operands = Vec::new();
        if !self.allocate(span, operands.try_reserve(args.len())) {
            return None;
        }
        let mut register = None;
        for &arg in args {
            let view = self.view(arg, true)?;
            let site = self.program.exprs[arg.0].span;
            if !view.scalar {
                if let Some((width, prev)) = register
                    && width != view.len()
                {
                    self.report(
                        Diagnostic::error("broadcast width mismatch")
                            .with_code("Q3B001")
                            .with_primary_label(site, format!("width {}", view.len()))
                            .with_secondary_label(prev, format!("width {width}")),
                    );
                    return None;
                }
                register = Some((view.len(), site));
            }
            operands.push(view);
        }
        let width = register.map_or(1, |(n, _)| n);
        if width > self.options.max_broadcast {
            self.issue(span, "Q3R001", "broadcast width limit exceeded");
            return None;
        }
        let plan = BroadcastPlan { width, operands };
        if args.len() > 1 {
            if plan.operands.iter().any(View::is_dynamic) {
                self.runtime_check(span, RuntimeCheckKind::Distinct);
                return Some(plan);
            }
            let Some(work) = width.checked_mul(args.len()) else {
                self.issue(span, "Q3R001", "broadcast work overflow");
                return None;
            };
            if !self.spend(span, work) {
                return None;
            }
            let mut seen = HashMap::new();
            if !self.allocate(span, seen.try_reserve(args.len())) {
                return None;
            }
            for lane in 0..width {
                seen.clear();
                for (&arg, p) in args.iter().zip(plan.lane(lane)?) {
                    let site = self.program.exprs[arg.0].span;
                    if let Some((prev, first)) = seen.insert(p, (site, arg)) {
                        let mut d = Diagnostic::error("same qubit used twice in one gate")
                            .with_code("Q3B002")
                            .with_primary_label(site, format!("duplicate in lane {lane}"))
                            .with_secondary_label(prev, "first use");
                        if let Place::Local(id, _) = p {
                            for operand in [first, arg] {
                                if let Some(origin) = self.alias_site(operand, id)
                                    && !d.labels.iter().any(|label| label.span == origin)
                                {
                                    d = d.with_secondary_label(origin, "alias declared here");
                                }
                            }
                            d = d.with_secondary_label(
                                self.resolved.symbols[id.0].span,
                                "underlying storage",
                            );
                        }
                        self.report(d);
                        return None;
                    }
                }
            }
        }
        Some(plan)
    }
}
