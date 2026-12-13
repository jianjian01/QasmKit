//! Checked programmatic construction of single-file OpenQASM 3 ASTs.
use crate::{EmitError, ParseOptions, ast::*};
use qasmkit_common::{Span, Version};

/// Bounded builder for [`Program`] ASTs.
///
/// Rejects out-of-range expression or statement IDs, unclosed blocks, and
/// node-budget exhaustion before returning a [`Program`].
///
/// # Examples
///
/// ```
/// use qasmkit_qasm3::{ProgramBuilder, emit};
///
/// let mut b = ProgramBuilder::new();
/// b.include("stdgates.inc").unwrap();
/// b.qubit("q").unwrap();
/// let q = b.ident("q").unwrap();
/// b.reset(q).unwrap();
/// let q2 = b.ident("q").unwrap();
/// b.gate_call("h", vec![], vec![], vec![q2]).unwrap();
/// let src = emit(&b.build().unwrap()).unwrap();
/// assert!(src.contains("h q;"));
/// ```
#[derive(Debug, Clone)]
pub struct ProgramBuilder {
    version: Version,
    max_nodes: usize,
    max_depth: usize,
    stmts: Vec<Node<Stmt>>,
    exprs: Vec<Node<Expr>>,
    roots: Vec<StmtId>,
    open_blocks: Vec<Vec<StmtId>>,
}

impl Default for ProgramBuilder {
    fn default() -> Self {
        Self::new()
    }
}

impl ProgramBuilder {
    /// Creates a new OpenQASM 3.0 builder with default syntax budgets.
    pub fn new() -> Self {
        Self::with_options(ParseOptions::default())
    }

    /// Creates a builder targeting the given OpenQASM 3 version.
    pub fn with_version(version: Version) -> Self {
        Self::with_options(ParseOptions {
            default_version: version,
            ..Default::default()
        })
    }

    /// Creates a builder using explicit version and node/depth budgets.
    pub fn with_options(options: ParseOptions) -> Self {
        Self {
            version: options.default_version,
            max_nodes: options.max_nodes,
            max_depth: options.max_depth,
            stmts: Vec::new(),
            exprs: Vec::new(),
            roots: Vec::new(),
            open_blocks: Vec::new(),
        }
    }

    fn err(path: impl Into<String>, message: &'static str) -> EmitError {
        EmitError {
            span: Span::DUMMY,
            path: path.into(),
            message,
        }
    }

    fn check_budget(&self) -> Result<(), EmitError> {
        if self.stmts.len().saturating_add(self.exprs.len()) >= self.max_nodes {
            return Err(Self::err("builder", "builder node budget exceeded"));
        }
        Ok(())
    }

    fn check_expr(&self, id: ExprId) -> Result<(), EmitError> {
        if id.0 >= self.exprs.len() {
            return Err(Self::err(
                format!("exprs[{}]", id.0),
                "expression ID does not belong to this builder",
            ));
        }
        Ok(())
    }

    fn check_type(&self, ty: &Type) -> Result<(), EmitError> {
        if let Some(w) = ty.width {
            self.check_expr(w)?;
        }
        for &d in &ty.dimensions {
            self.check_expr(d)?;
        }
        if let Some(elem) = &ty.element {
            self.check_type(elem)?;
        }
        Ok(())
    }

    fn check_selection(&self, sel: &Selection) -> Result<(), EmitError> {
        match sel {
            Selection::Single(id) => self.check_expr(*id),
            Selection::Set(ids) => {
                for &id in ids {
                    self.check_expr(id)?;
                }
                Ok(())
            }
            Selection::Range { start, step, stop } => {
                for id in [*start, *step, *stop].into_iter().flatten() {
                    self.check_expr(id)?;
                }
                Ok(())
            }
        }
    }

    fn push_expr(&mut self, kind: Expr) -> Result<ExprId, EmitError> {
        self.check_budget()?;
        self.exprs
            .try_reserve(1)
            .map_err(|_| Self::err("exprs", "expression allocation failed"))?;
        let id = ExprId(self.exprs.len());
        self.exprs.push(Node {
            span: Span::DUMMY,
            tokens: 0..0,
            kind,
        });
        Ok(id)
    }

    fn push_stmt(&mut self, kind: Stmt) -> Result<StmtId, EmitError> {
        self.check_budget()?;
        self.stmts
            .try_reserve(1)
            .map_err(|_| Self::err("stmts", "statement allocation failed"))?;
        let id = StmtId(self.stmts.len());
        self.stmts.push(Node {
            span: Span::DUMMY,
            tokens: 0..0,
            kind,
        });
        let target = self.open_blocks.last_mut().unwrap_or(&mut self.roots);
        target
            .try_reserve(1)
            .map_err(|_| Self::err("block", "block statement allocation failed"))?;
        target.push(id);
        Ok(id)
    }

    /// Helper to construct a [`Name`] with a dummy span.
    pub fn name(text: impl Into<String>) -> Name {
        Name {
            text: text.into(),
            span: Span::DUMMY,
        }
    }

    /// Helper to construct a simple [`Type`] with an optional width expression.
    pub fn simple_type(keyword: impl Into<String>, width: Option<ExprId>) -> Type {
        Type {
            name: Self::name(keyword),
            width,
            element: None,
            dimensions: Vec::new(),
        }
    }

    /// Adds an identifier expression.
    pub fn ident(&mut self, text: impl Into<String>) -> Result<ExprId, EmitError> {
        self.push_expr(Expr::Ident(text.into()))
    }

    /// Adds an integer literal expression.
    pub fn int(&mut self, value: i128) -> Result<ExprId, EmitError> {
        if value < 0 {
            let pos = self.push_expr(Expr::Integer(value.unsigned_abs().to_string()))?;
            return self.unary("-", pos);
        }
        self.push_expr(Expr::Integer(value.to_string()))
    }

    /// Adds a floating-point literal expression.
    pub fn float(&mut self, value: f64) -> Result<ExprId, EmitError> {
        if !value.is_finite() {
            return Err(Self::err("exprs", "non-finite float literal"));
        }
        if value.is_sign_negative() {
            let pos = self.push_expr(Expr::Float(format!("{:?}", value.abs())))?;
            return self.unary("-", pos);
        }
        self.push_expr(Expr::Float(format!("{value:?}")))
    }

    /// Adds a bit string literal (e.g. `"\"01\""`).
    pub fn bit_string(&mut self, raw: impl Into<String>) -> Result<ExprId, EmitError> {
        self.push_expr(Expr::BitString(raw.into()))
    }

    /// Adds a boolean literal.
    pub fn bool_lit(&mut self, value: bool) -> Result<ExprId, EmitError> {
        self.push_expr(Expr::Bool(value))
    }

    /// Adds a physical qubit expression (e.g. `hardware(0)` -> `$0`).
    pub fn hardware(&mut self, address: u64) -> Result<ExprId, EmitError> {
        self.push_expr(Expr::Hardware(format!("${address}")))
    }

    /// Adds a duration literal expression (e.g. `"100dt"`, `"50ns"`).
    pub fn duration(&mut self, raw: impl Into<String>) -> Result<ExprId, EmitError> {
        self.push_expr(Expr::Duration(raw.into()))
    }

    /// Adds a `durationof({ ... })` expression.
    pub fn durationof(
        &mut self,
        body: impl FnOnce(&mut Self) -> Result<(), EmitError>,
    ) -> Result<ExprId, EmitError> {
        let block = self.build_block(body)?;
        self.push_expr(Expr::DurationOf(block))
    }

    /// Adds a unary expression.
    pub fn unary(&mut self, op: impl Into<String>, value: ExprId) -> Result<ExprId, EmitError> {
        self.check_expr(value)?;
        self.push_expr(Expr::Unary {
            op: op.into(),
            value,
        })
    }

    /// Adds a binary expression.
    pub fn binary(
        &mut self,
        op: impl Into<String>,
        left: ExprId,
        right: ExprId,
    ) -> Result<ExprId, EmitError> {
        self.check_expr(left)?;
        self.check_expr(right)?;
        self.push_expr(Expr::Binary {
            op: op.into(),
            left,
            right,
        })
    }

    /// Adds a type cast expression.
    pub fn cast(&mut self, ty: Type, value: ExprId) -> Result<ExprId, EmitError> {
        self.check_type(&ty)?;
        self.check_expr(value)?;
        self.push_expr(Expr::Cast { ty, value })
    }

    /// Adds a classical function call expression.
    pub fn call_expr(
        &mut self,
        name: impl Into<String>,
        args: Vec<ExprId>,
    ) -> Result<ExprId, EmitError> {
        for &arg in &args {
            self.check_expr(arg)?;
        }
        self.push_expr(Expr::Call {
            name: Self::name(name),
            args,
        })
    }

    /// Adds a measurement expression for use in initializers or assignments.
    pub fn measure_expr(&mut self, source: ExprId) -> Result<ExprId, EmitError> {
        self.check_expr(source)?;
        self.push_expr(Expr::Measure(source))
    }

    /// Adds a single-dimension indexed expression.
    pub fn index(&mut self, base: ExprId, selection: Selection) -> Result<ExprId, EmitError> {
        self.check_expr(base)?;
        self.check_selection(&selection)?;
        self.push_expr(Expr::Index { base, selection })
    }

    /// Adds a single-element index `base[idx]`.
    pub fn index_single(&mut self, base: ExprId, idx: ExprId) -> Result<ExprId, EmitError> {
        self.index(base, Selection::Single(idx))
    }

    /// Adds an `include` statement.
    pub fn include(&mut self, path: impl Into<String>) -> Result<StmtId, EmitError> {
        self.push_stmt(Stmt::Include(path.into()))
    }

    /// Adds a storage declaration statement.
    pub fn declare(
        &mut self,
        ty: Type,
        name: impl Into<String>,
        constant: bool,
        init: Option<ExprId>,
    ) -> Result<StmtId, EmitError> {
        self.check_type(&ty)?;
        if let Some(id) = init {
            self.check_expr(id)?;
        }
        self.push_stmt(Stmt::Declare {
            ty,
            name: Self::name(name),
            constant,
            init,
        })
    }

    /// Declares a scalar `qubit name;`.
    pub fn qubit(&mut self, name: impl Into<String>) -> Result<StmtId, EmitError> {
        self.declare(Self::simple_type("qubit", None), name, false, None)
    }

    /// Declares a register `qubit[size] name;`.
    pub fn qubit_reg(&mut self, name: impl Into<String>, size: usize) -> Result<StmtId, EmitError> {
        let width = self.int(size as i128)?;
        self.declare(Self::simple_type("qubit", Some(width)), name, false, None)
    }

    /// Declares a register `bit[size] name;`.
    pub fn bit_reg(
        &mut self,
        name: impl Into<String>,
        size: usize,
        init: Option<ExprId>,
    ) -> Result<StmtId, EmitError> {
        let width = self.int(size as i128)?;
        self.declare(Self::simple_type("bit", Some(width)), name, false, init)
    }

    /// Adds a `let name = parts;` alias statement.
    pub fn alias(
        &mut self,
        name: impl Into<String>,
        parts: Vec<ExprId>,
    ) -> Result<StmtId, EmitError> {
        for &p in &parts {
            self.check_expr(p)?;
        }
        self.push_stmt(Stmt::Alias {
            name: Self::name(name),
            parts,
        })
    }

    /// Adds a `reset target;` statement.
    pub fn reset(&mut self, target: ExprId) -> Result<StmtId, EmitError> {
        self.check_expr(target)?;
        self.push_stmt(Stmt::Reset(target))
    }

    /// Adds a `barrier operands;` statement.
    pub fn barrier(&mut self, operands: Vec<ExprId>) -> Result<StmtId, EmitError> {
        for &op in &operands {
            self.check_expr(op)?;
        }
        self.push_stmt(Stmt::Barrier(operands))
    }

    /// Adds a `measure source [-> target];` statement.
    pub fn measure(&mut self, source: ExprId, target: Option<ExprId>) -> Result<StmtId, EmitError> {
        self.check_expr(source)?;
        if let Some(t) = target {
            self.check_expr(t)?;
        }
        self.push_stmt(Stmt::Measure { source, target })
    }

    /// Adds an assignment statement `target op value;`.
    pub fn assign(
        &mut self,
        target: ExprId,
        op: impl Into<String>,
        value: ExprId,
    ) -> Result<StmtId, EmitError> {
        self.check_expr(target)?;
        self.check_expr(value)?;
        self.push_stmt(Stmt::Assign {
            target,
            op: op.into(),
            value,
        })
    }

    /// Adds a gate application statement.
    pub fn gate_call(
        &mut self,
        name: impl Into<String>,
        modifiers: Vec<Modifier>,
        args: Vec<ExprId>,
        operands: Vec<ExprId>,
    ) -> Result<StmtId, EmitError> {
        for m in &modifiers {
            if let Some(arg) = m.arg {
                self.check_expr(arg)?;
            }
        }
        for &arg in &args {
            self.check_expr(arg)?;
        }
        for &op in &operands {
            self.check_expr(op)?;
        }
        self.push_stmt(Stmt::Call {
            name: Self::name(name),
            modifiers,
            duration: None,
            args,
            operands,
        })
    }

    /// Adds a subroutine (`def`) definition.
    pub fn def_stmt(
        &mut self,
        name: impl Into<String>,
        params: Vec<Param>,
        return_type: Option<Type>,
        body: impl FnOnce(&mut Self) -> Result<(), EmitError>,
    ) -> Result<StmtId, EmitError> {
        for p in &params {
            self.check_param_type(&p.ty)?;
        }
        if let Some(ret) = &return_type {
            self.check_type(ret)?;
        }
        let block = self.build_block(body)?;
        self.push_stmt(Stmt::Def {
            name: Self::name(name),
            params,
            return_type,
            body: block,
        })
    }

    /// Adds an `extern` classical function declaration.
    pub fn extern_stmt(
        &mut self,
        name: impl Into<String>,
        params: Vec<ParamType>,
        return_type: Option<Type>,
    ) -> Result<StmtId, EmitError> {
        for p in &params {
            self.check_param_type(p)?;
        }
        if let Some(ret) = &return_type {
            self.check_type(ret)?;
        }
        self.push_stmt(Stmt::Extern {
            name: Self::name(name),
            params,
            return_type,
        })
    }

    /// Adds a `return [value];` statement.
    pub fn return_stmt(&mut self, value: Option<ExprId>) -> Result<StmtId, EmitError> {
        if let Some(id) = value {
            self.check_expr(id)?;
        }
        self.push_stmt(Stmt::Return(value))
    }

    /// Adds a `delay[duration] operands;` statement.
    pub fn delay(&mut self, duration: ExprId, operands: Vec<ExprId>) -> Result<StmtId, EmitError> {
        self.check_expr(duration)?;
        for &op in &operands {
            self.check_expr(op)?;
        }
        self.push_stmt(Stmt::Delay { duration, operands })
    }

    /// Adds a `box [duration] { ... }` statement.
    pub fn box_stmt(
        &mut self,
        duration: Option<ExprId>,
        body: impl FnOnce(&mut Self) -> Result<(), EmitError>,
    ) -> Result<StmtId, EmitError> {
        if let Some(d) = duration {
            self.check_expr(d)?;
        }
        let block = self.build_block(body)?;
        self.push_stmt(Stmt::Box {
            duration,
            body: block,
        })
    }

    /// Adds a `pragma <content>` directive.
    pub fn pragma(&mut self, content: impl Into<String>) -> Result<StmtId, EmitError> {
        self.push_stmt(Stmt::Pragma(content.into()))
    }

    /// Adds a `defcalgrammar "<grammar>";` statement.
    pub fn defcalgrammar(&mut self, grammar: impl Into<String>) -> Result<StmtId, EmitError> {
        self.push_stmt(Stmt::DefcalGrammar(grammar.into()))
    }

    /// Adds a `cal { <body> }` statement.
    pub fn cal(&mut self, body: impl Into<String>) -> Result<StmtId, EmitError> {
        self.push_stmt(Stmt::Cal(body.into()))
    }

    fn check_param_type(&self, pt: &ParamType) -> Result<(), EmitError> {
        match pt {
            ParamType::Scalar(ty) => self.check_type(ty),
            ParamType::ArrayRef {
                element,
                dimensions,
                ..
            } => {
                self.check_type(element)?;
                match dimensions {
                    ArrayRefDims::Fixed(dims) => {
                        for &d in dims {
                            self.check_expr(d)?;
                        }
                    }
                    ArrayRefDims::Dim(id) => self.check_expr(*id)?,
                }
                Ok(())
            }
        }
    }

    /// Builds a braced [`Block`] using a closure, ensuring balanced nesting.
    pub fn build_block(
        &mut self,
        f: impl FnOnce(&mut Self) -> Result<(), EmitError>,
    ) -> Result<Block, EmitError> {
        if self.open_blocks.len() >= self.max_depth {
            return Err(Self::err("block", "block nesting depth exceeded"));
        }
        self.open_blocks
            .try_reserve(1)
            .map_err(|_| Self::err("block", "block stack allocation failed"))?;
        self.open_blocks.push(Vec::new());
        let res = f(self);
        let stmts = self.open_blocks.pop().unwrap_or_default();
        res?;
        Ok(Block {
            span: Span::DUMMY,
            braced: true,
            stmts,
        })
    }

    /// Adds a user `gate` definition.
    pub fn gate_def(
        &mut self,
        name: impl Into<String>,
        params: Vec<String>,
        qubits: Vec<String>,
        body: impl FnOnce(&mut Self) -> Result<(), EmitError>,
    ) -> Result<StmtId, EmitError> {
        let block = self.build_block(body)?;
        self.push_stmt(Stmt::Gate {
            name: Self::name(name),
            params: params.into_iter().map(Self::name).collect(),
            qubits: qubits.into_iter().map(Self::name).collect(),
            body: block,
        })
    }

    /// Adds an `if (condition) { ... } [else { ... }]` statement.
    pub fn if_stmt(
        &mut self,
        condition: ExprId,
        then_fn: impl FnOnce(&mut Self) -> Result<(), EmitError>,
        else_fn: Option<impl FnOnce(&mut Self) -> Result<(), EmitError>>,
    ) -> Result<StmtId, EmitError> {
        self.check_expr(condition)?;
        let then_block = self.build_block(then_fn)?;
        let else_block = match else_fn {
            Some(f) => Some(self.build_block(f)?),
            None => None,
        };
        self.push_stmt(Stmt::If {
            condition,
            then_block,
            else_block,
        })
    }

    /// Finishes construction and returns the [`Program`].
    pub fn build(self) -> Result<Program, EmitError> {
        if !self.open_blocks.is_empty() {
            return Err(Self::err("builder", "unclosed block"));
        }
        if self.version.major != 3 || self.version.minor.unwrap_or(0) > 1 {
            return Err(Self::err("builder", "unsupported OpenQASM version"));
        }
        Ok(Program {
            version: self.version,
            header: None,
            roots: self.roots,
            stmts: self.stmts,
            exprs: self.exprs,
        })
    }
}
