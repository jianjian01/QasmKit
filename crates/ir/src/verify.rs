//! Verification runs before cloning or deriving execution requirements.
use crate::*;
use qasmkit_common::Span;
use std::collections::{HashMap, HashSet};

mod budget;
mod expr;
mod gates;
mod numeric;
use expr::{Expected, Scope};

/// An immutable program with validated static references and cached capabilities.
#[derive(Clone, Debug, PartialEq)]
pub struct VerifiedIr {
    program: IrProgram,
    capabilities: IrCapabilities,
}

impl VerifiedIr {
    /// Copies the verified program and its cached capabilities using fallible allocation.
    pub fn try_clone(&self) -> Result<Self, std::collections::TryReserveError> {
        Ok(Self {
            program: self.program.try_clone()?,
            capabilities: self.capabilities,
        })
    }

    /// Borrows the underlying verified [`IrProgram`].
    pub fn program(&self) -> &IrProgram {
        &self.program
    }

    /// Consumes this wrapper and returns the editable [`IrProgram`].
    pub fn into_program(self) -> IrProgram {
        self.program
    }

    /// Returns the cached [`IrCapabilities`] computed during verification.
    pub fn capabilities(&self) -> IrCapabilities {
        self.capabilities
    }

    /// Returns the coarse [`IrProfile`] derived from [`VerifiedIr::capabilities`].
    pub fn profile(&self) -> IrProfile {
        self.capabilities.profile()
    }

    /// Returns the entry [`BlockId`].
    pub fn entry(&self) -> BlockId {
        self.program.entry
    }

    /// Returns the total logical qubit count.
    pub fn num_qubits(&self) -> u32 {
        self.program.num_qubits
    }

    /// Returns the optional physical qubit binding table.
    pub fn hardware_qubits(&self) -> &[Option<u32>] {
        &self.program.hardware_qubits
    }

    /// Returns all declared quantum registers.
    pub fn qregs(&self) -> &[QubitReg] {
        &self.program.qregs
    }

    /// Returns all declared classical variables and registers.
    pub fn vars(&self) -> &[ClassicalVar] {
        &self.program.vars
    }

    /// Returns all declared composite and opaque gate definitions.
    pub fn gates(&self) -> &[GateDef] {
        &self.program.gates
    }

    /// Returns all basic blocks in the program.
    pub fn blocks(&self) -> &[Block] {
        &self.program.blocks
    }

    /// Returns all nodes in the flat expression pool.
    pub fn exprs(&self) -> &[ExprNode] {
        &self.program.exprs
    }

    /// Looks up a [`Block`] by [`BlockId`].
    pub fn block(&self, id: BlockId) -> Option<&Block> {
        self.blocks().get(id.index())
    }

    /// Looks up a [`GateDef`] by [`GateId`].
    pub fn gate(&self, id: GateId) -> Option<&GateDef> {
        self.gates().get(id.index())
    }

    /// Looks up an [`ExprNode`] by [`ExprId`].
    pub fn expr(&self, id: ExprId) -> Option<&ExprNode> {
        self.exprs().get(id.index())
    }

    /// Looks up a [`ClassicalVar`] by [`VarId`].
    pub fn var(&self, id: VarId) -> Option<&ClassicalVar> {
        self.vars().get(id.index())
    }

    /// Looks up a [`QubitReg`] by [`QubitRegId`].
    pub fn qreg(&self, id: QubitRegId) -> Option<&QubitReg> {
        self.qregs().get(id.index())
    }

    /// Computes circuit statistics and logical depth using default [`StatsOptions`].
    ///
    /// # Errors
    ///
    /// Returns [`StatsError`] if the default analysis work budget is exceeded.
    pub fn stats(&self) -> Result<CircuitStats, StatsError> {
        analyze_stats(self, &StatsOptions::default())
    }

    /// Computes circuit statistics and logical depth using explicit `options`.
    ///
    /// # Errors
    ///
    /// Returns [`StatsError`] if the configured work budget is exceeded.
    pub fn stats_with(&self, options: &StatsOptions) -> Result<CircuitStats, StatsError> {
        analyze_stats(self, options)
    }

    /// Inlines composite gate definitions using default [`InlineOptions`].
    ///
    /// # Errors
    ///
    /// Returns [`InlineError`] if an inlining or verification budget is exceeded.
    pub fn inline_gates(&self) -> Result<Self, InlineError> {
        inline_gates(self, &InlineOptions::default())
    }

    /// Inlines composite gate definitions and optionally decomposes into a target basis.
    ///
    /// # Errors
    ///
    /// Returns [`InlineError`] if an inlining, decomposition, or verification error occurs.
    pub fn inline_gates_with(&self, options: &InlineOptions) -> Result<Self, InlineError> {
        inline_gates(self, options)
    }
}

impl IrProgram {
    /// Check the editable tables without copying them. Capabilities describe
    /// this snapshot only. Any subsequent edit requires revalidation.
    pub fn validate(&self, options: &VerifyOptions) -> Result<IrCapabilities, Vec<IrError>> {
        validate(self, options)
    }

    /// Validate first, then fallibly clone the checked tables into an immutable program.
    ///
    /// Prefer [`Self::into_verified`] for large programs to avoid cloning, or
    /// [`Self::validate`] when you only need validation and capabilities.
    pub fn verify(&self, options: &VerifyOptions) -> Result<VerifiedIr, Vec<IrError>> {
        let capabilities = validate(self, options)?;
        let program = self.try_clone().map_err(|_| {
            let mut errors = Vec::new();
            if options.max_errors > 0 && errors.try_reserve(1).is_ok() {
                errors.push(IrError::new(
                    "IR001",
                    Span::DUMMY,
                    "cannot clone verified program",
                ));
            }
            errors
        })?;
        Ok(VerifiedIr {
            program,
            capabilities,
        })
    }

    /// Validate without a copy, returning the original tables unchanged on error.
    #[allow(clippy::result_large_err)] // Ownership of the complete program is part of this API.
    pub fn into_verified(
        self,
        options: &VerifyOptions,
    ) -> Result<VerifiedIr, (Self, Vec<IrError>)> {
        match validate(&self, options) {
            Ok(capabilities) => Ok(VerifiedIr {
                program: self,
                capabilities,
            }),
            Err(errors) => Err((self, errors)),
        }
    }
}

fn capacity(_: std::collections::TryReserveError) -> IrError {
    IrError::new("IR001", Span::DUMMY, "cannot allocate validation workspace")
}
fn filled<T: Copy>(len: usize, value: T) -> Result<Vec<T>, IrError> {
    let mut v = Vec::new();
    v.try_reserve_exact(len).map_err(capacity)?;
    v.resize(len, value);
    Ok(v)
}

struct Check<'a> {
    p: &'a IrProgram,
    options: &'a VerifyOptions,
    seen_expr: Vec<bool>,
    work_left: usize,
    qubit_scratch: HashSet<usize>,
    expr_incomplete: bool,
    failed: bool,
    errors: Vec<IrError>,
}

fn validate(p: &IrProgram, options: &VerifyOptions) -> Result<IrCapabilities, Vec<IrError>> {
    let mut check = Check {
        p,
        options,
        seen_expr: Vec::new(),
        work_left: 0,
        qubit_scratch: HashSet::new(),
        expr_incomplete: false,
        failed: false,
        errors: vec![],
    };
    if let Err(error) = check.run() {
        check.report(error);
    }
    if check.failed {
        return Err(check.errors);
    }
    capabilities::analyze(p).map_err(|e| {
        check.report(e);
        check.errors
    })
}

impl Check<'_> {
    fn report(&mut self, error: IrError) {
        self.failed = true;
        if self.errors.len() < self.options.max_errors && self.errors.try_reserve(1).is_ok() {
            self.errors.push(error);
        }
    }
    fn error(&mut self, code: &'static str, span: Span, msg: &'static str) {
        self.report(IrError::new(code, span, msg));
    }
    fn run(&mut self) -> Result<(), IrError> {
        self.work_left = budget::preflight(self.p, self.options)?;
        self.seen_expr = filled(self.p.exprs.len(), false)?;
        self.declarations()?;
        self.gates()?;
        self.blocks()?;
        if self.expr_incomplete {
            return Ok(());
        }
        for (i, node) in self.p.exprs.iter().enumerate() {
            if !self.seen_expr[i] {
                self.error("IR007", node.span(), "unowned expression");
            }
        }
        Ok(())
    }

    fn names<'a>(&mut self, items: impl Iterator<Item = (&'a str, Span)>) -> Result<(), IrError> {
        let mut names = HashMap::new();
        names.try_reserve(items.size_hint().0).map_err(capacity)?;
        for (name, span) in items {
            if name.is_empty() {
                self.error("IR003", span, "empty declaration name");
            }
            if let Some(previous) = names.insert(name, span) {
                self.report(
                    IrError::new("IR003", span, "duplicate declaration name")
                        .with_secondary(previous, "previous declaration"),
                );
            }
        }
        Ok(())
    }
    fn declarations(&mut self) -> Result<(), IrError> {
        let p = self.p;
        self.names(p.qregs.iter().map(|r| (r.name.as_str(), r.span)))?;
        self.names(p.vars.iter().map(|v| (v.name.as_str(), v.span)))?;
        self.names(p.gates.iter().map(|g| (g.name.as_str(), g.span)))?;
        let mut intervals = Vec::new();
        intervals.try_reserve(p.qregs.len()).map_err(capacity)?;
        for reg in &p.qregs {
            match reg.offset.checked_add(reg.len) {
                Some(end) if end <= p.num_qubits => {
                    if reg.len > 0 {
                        intervals.push((reg.offset, end, reg.span));
                    }
                }
                _ => self.error("IR002", reg.span, "register outside qubit pool"),
            }
        }
        intervals.sort_unstable_by_key(|r| r.0);
        let mut end = 0;
        for (start, stop, span) in intervals {
            if start < end {
                self.error("IR002", span, "overlapping qubit registers");
            }
            end = end.max(stop);
        }
        if !p.hardware_qubits.is_empty() {
            if p.hardware_qubits.len() != p.num_qubits as usize {
                self.error("IR004", Span::DUMMY, "hardware table length mismatch");
            }
            let mut ids = HashSet::new();
            ids.try_reserve(p.hardware_qubits.len()).map_err(capacity)?;
            for id in p.hardware_qubits.iter().flatten() {
                if !ids.insert(*id) {
                    self.error("IR004", Span::DUMMY, "duplicate hardware binding");
                }
            }
        }
        for (i, v) in p.vars.iter().enumerate() {
            if let Some(root) = v.init {
                self.expr(root, v.span, Scope::Init(i), Expected::Init(v.ty));
            } else if v.is_const {
                self.error("IR024", v.span, "missing required global initializer");
            }
        }
        Ok(())
    }
    fn clbit(&mut self, c: ClbitRef, span: Span) {
        let Some(v) = self.p.vars.get(c.var.index()) else {
            self.error("IR005", span, "unknown classical variable");
            return;
        };
        let width = match v.ty {
            ClassicalType::Bit => 1,
            ClassicalType::BitReg(n) => n,
        };
        if c.index >= width {
            self.error("IR013", span, "classical bit out of range");
        }
    }

    fn destination(&mut self, target: &AssignTarget, span: Span) {
        let id = match target {
            AssignTarget::Clbit(c) => {
                self.clbit(*c, span);
                c.var
            }
            AssignTarget::Var(id) => {
                match self.p.vars.get(id.index()) {
                    None => self.error("IR005", span, "unknown measurement destination"),
                    Some(v) if v.ty != ClassicalType::Bit => {
                        self.error("IR014", span, "measurement requires a scalar bit")
                    }
                    _ => {}
                }
                *id
            }
        };
        if self.p.vars.get(id.index()).is_some_and(|v| v.is_const) {
            self.error("IR020", span, "cannot measure into a constant");
        }
    }

    fn blocks(&mut self) -> Result<(), IrError> {
        let p = self.p;
        let mut seen = filled(p.blocks.len(), false)?;
        let mut stack = Vec::new();
        stack.try_reserve(1).map_err(capacity)?;
        stack.push((p.entry, 0usize, Span::DUMMY));
        while let Some((id, depth, span)) = stack.pop() {
            let Some(mark) = seen.get_mut(id.index()) else {
                self.error("IR005", span, "unknown block");
                continue;
            };
            if std::mem::replace(mark, true) {
                self.error("IR006", span, "block cycle or multiple owners");
                continue;
            }
            if depth > self.options.max_block_depth {
                return Err(IrError::new("IR001", span, "block nesting limit exceeded"));
            }
            for op in &p.blocks[id.index()].ops {
                let s = op.span();
                match op {
                    Op::GateCall {
                        target,
                        modifiers,
                        params,
                        targets,
                        ..
                    } => {
                        self.call(*target, modifiers, params, targets, None, s)?;
                    }
                    Op::Barrier { targets, .. } => match targets {
                        BarrierTargets::All => {}
                        BarrierTargets::Prefix(k) => {
                            if *k > p.num_qubits {
                                self.error("IR005", s, "invalid barrier prefix");
                            }
                        }
                        BarrierTargets::Qubits(q) => {
                            self.qubits(q, &[], p.num_qubits as usize, s)?
                        }
                    },
                    Op::Reset { qubit, .. } | Op::Measure { qubit, .. } => {
                        let QubitOperand::Static(q) = qubit;
                        if q.as_u32() >= p.num_qubits {
                            self.error("IR005", s, "unknown qubit");
                        }
                        if let Op::Measure {
                            target: Some(dest), ..
                        } = op
                        {
                            self.destination(dest, s);
                        }
                    }
                    Op::If { condition, .. } => {
                        self.expr(*condition, s, Scope::Block, Expected::Condition);
                        for child in op.child_blocks().rev() {
                            stack.try_reserve(1).map_err(capacity)?;
                            stack.push((child, depth + 1, s));
                        }
                    }
                }
            }
        }
        for (i, used) in seen.into_iter().enumerate() {
            if !used {
                let span = p.blocks[i].ops.first().map_or(Span::DUMMY, Op::span);
                self.error("IR006", span, "block is not owned by the entry tree");
            }
        }
        Ok(())
    }
}
