//! Canonical single-file OpenQASM output. Includes are never resolved.
use crate::{
    ParseOptions, TokenKind, ast::*, expand::Item, lex_with_options, parser::precedence,
    semantic::VerifiedProgram,
};
use qasmkit_common::Span;
use std::fmt;

/// Options controlling [`emit_resolved`].
#[derive(Debug, Clone)]
pub struct EmitOptions {
    /// Inline non-standard included files at their expansion sites instead of preserving `include`.
    pub inline_includes: bool,
    /// Emit `include "stdgates.inc";` when trusted standard library gates were expanded.
    pub preserve_stdlib_include: bool,
    /// Maximum UTF-8 output size in bytes.
    pub max_bytes: usize,
}

impl Default for EmitOptions {
    fn default() -> Self {
        Self {
            inline_includes: false,
            preserve_stdlib_include: true,
            max_bytes: ParseOptions::default().max_bytes,
        }
    }
}

/// An invalid syntax node or exceeded construction/output budget.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EmitError {
    /// Original source location when available.
    pub span: Span,
    /// Arena entry or construction operation.
    pub path: String,
    /// Reason for rejection.
    pub message: &'static str,
}
impl EmitError {
    /// Returns `true` when this failure is due to an output or traversal budget limit.
    pub fn is_budget_error(&self) -> bool {
        self.message.contains("budget")
    }
}
impl fmt::Display for EmitError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.path, self.message)
    }
}
impl std::error::Error for EmitError {}

/// Emit an explicit version and ordered statements under default syntax limits.
///
/// # Errors
///
/// Returns [`EmitError`] if the AST contains invalid or dangling references,
/// unsafe tokens, unsupported versions, or exceeds default syntax/output budgets.
pub fn emit(program: &Program) -> Result<String, EmitError> {
    emit_program(program)
}

/// Emit a complete file without checking name resolution or types.
///
/// # Errors
///
/// Returns [`EmitError`] on invalid AST structure or budget exhaustion.
pub fn emit_program(program: &Program) -> Result<String, EmitError> {
    emit_program_with_options(program, &EmitOptions::default())
}

/// Emit a complete file using explicit output byte limits.
///
/// # Errors
///
/// Returns [`EmitError`] if `program` is malformed, fails syntax re-validation,
/// or exceeds `options.max_bytes` (in which case [`EmitError::is_budget_error`]
/// returns `true`).
pub fn emit_program_with_options(
    program: &Program,
    options: &EmitOptions,
) -> Result<String, EmitError> {
    let mut opts = ParseOptions {
        default_version: program.version,
        ..Default::default()
    };
    opts.max_bytes = options.max_bytes.min(opts.max_bytes);
    let mut w = Printer {
        p: program,
        text: String::new(),
        remaining: opts.max_nodes,
        opts,
        depth: 0,
        indent: 0,
        location: ("program", 0, Span::DUMMY),
    };
    if program.version.major != 3 || program.version.minor.unwrap_or(0) > 1 {
        return Err(w.error("unsupported OpenQASM version"));
    }
    w.put(if program.version.minor == Some(1) {
        "OPENQASM 3.1;\n"
    } else {
        "OPENQASM 3.0;\n"
    })?;
    for &id in &program.roots {
        w.statement(id)?;
    }
    // Also enforce context-sensitive grammar (operand positions, type
    // designators and version gates) on manually assembled trees.
    let check = crate::parse(&w.text);
    if check.failed {
        return Err(w.error("output violates syntax or parser limits"));
    }
    Ok(w.text)
}

/// Emit a verified program, optionally inlining expanded include files.
///
/// # Errors
///
/// Returns [`EmitError`] if `options.inline_includes` is `true` while
/// `options.preserve_stdlib_include` is `false` and `stdgates.inc` was expanded,
/// or if output exceeds `options.max_bytes` or syntax validation fails.
pub fn emit_resolved(
    program: &VerifiedProgram,
    options: &EmitOptions,
) -> Result<String, EmitError> {
    let expansion = program.expansion();
    let Some(root_file) = expansion.files.first() else {
        return Err(EmitError {
            span: Span::DUMMY,
            path: "program[0]".into(),
            message: "empty expansion",
        });
    };
    let root = &root_file.program;
    if !options.inline_includes {
        let mut opts = ParseOptions {
            default_version: root.version,
            ..Default::default()
        };
        opts.max_bytes = options.max_bytes.min(opts.max_bytes);
        let mut w = Printer {
            p: root,
            text: String::new(),
            remaining: opts.max_nodes,
            opts,
            depth: 0,
            indent: 0,
            location: ("program", 0, Span::DUMMY),
        };
        w.write_header(root.version)?;
        for &id in &root.roots {
            w.statement(id)?;
        }
        let check = crate::parse(&w.text);
        if check.failed {
            return Err(w.error("output violates syntax or parser limits"));
        }
        return Ok(w.text);
    }

    let mut opts = ParseOptions {
        default_version: root.version,
        ..Default::default()
    };
    opts.max_bytes = options.max_bytes.min(opts.max_bytes);
    let mut w = Printer {
        p: root,
        text: String::new(),
        remaining: opts.max_nodes,
        opts,
        depth: 0,
        indent: 0,
        location: ("program", 0, Span::DUMMY),
    };
    w.write_header(root.version)?;
    for item in &expansion.items {
        match *item {
            Item::StandardLibrary { span, .. } => {
                w.location = ("stdlib", 0, span);
                if !options.preserve_stdlib_include {
                    return Err(w.error("inlining stdgates.inc definitions is not supported"));
                }
                w.put("include \"stdgates.inc\";\n")?;
            }
            Item::Statement { instance, stmt } => {
                let file_idx = expansion.instances[instance].file;
                w.p = &expansion.files[file_idx].program;
                if matches!(w.p.stmts[stmt.0].kind, Stmt::Include(_)) {
                    continue;
                }
                w.statement(stmt)?;
            }
        }
    }
    let check = crate::parse(&w.text);
    if check.failed {
        return Err(w.error("output violates syntax or parser limits"));
    }
    Ok(w.text)
}

type Printed = Result<(), EmitError>;
struct Printer<'a> {
    p: &'a Program,
    text: String,
    opts: ParseOptions,
    remaining: usize,
    depth: usize,
    indent: usize,
    location: (&'static str, usize, Span),
}
impl Printer<'_> {
    fn write_header(&mut self, version: qasmkit_common::Version) -> Printed {
        if version.major != 3 || version.minor.unwrap_or(0) > 1 {
            return Err(self.error("unsupported OpenQASM version"));
        }
        self.put(if version.minor == Some(1) {
            "OPENQASM 3.1;\n"
        } else {
            "OPENQASM 3.0;\n"
        })
    }
    fn error(&self, message: &'static str) -> EmitError {
        let (kind, id, span) = self.location;
        EmitError {
            span,
            path: format!("{kind}[{id}]"),
            message,
        }
    }
    fn enter(&mut self, kind: &'static str, id: usize, span: Span) -> Printed {
        self.location = (kind, id, span);
        if self.depth >= self.opts.max_depth || self.remaining == 0 {
            return Err(self.error("cycle or syntax budget exceeded"));
        }
        self.depth += 1;
        self.remaining -= 1;
        Ok(())
    }
    fn put(&mut self, s: &str) -> Printed {
        if s.len() > self.opts.max_bytes - self.text.len()
            || self.text.try_reserve(s.len()).is_err()
        {
            return Err(self.error("output byte budget exceeded"));
        }
        self.text.push_str(s);
        Ok(())
    }
    fn token(&mut self, s: &str, kind: TokenKind) -> Printed {
        if s.len() > self.opts.max_literal_bytes {
            return Err(self.error("token too long"));
        }
        let out = lex_with_options(s, &self.opts);
        if out.failed || !matches!(&out.tokens[..],[t] if t.kind==kind) {
            return Err(self.error("invalid token spelling"));
        }
        self.put(s)
    }
    fn name(&mut self, n: &Name) -> Printed {
        self.token(&n.text, TokenKind::Identifier)
    }
    fn names(&mut self, names: &[Name]) -> Printed {
        for (i, n) in names.iter().enumerate() {
            if i > 0 {
                self.put(", ")?
            }
            self.name(n)?
        }
        Ok(())
    }
    fn width(&mut self, width: Option<ExprId>) -> Printed {
        if let Some(id) = width {
            self.put("[")?;
            self.expr(id, 0)?;
            self.put("]")?
        }
        Ok(())
    }
    fn ty(&mut self, ty: &Type) -> Printed {
        if !matches!(
            ty.name.text.as_str(),
            "bit"
                | "creg"
                | "int"
                | "float"
                | "uint"
                | "bool"
                | "angle"
                | "qubit"
                | "complex"
                | "array"
                | "stretch"
                | "duration"
        ) {
            return Err(self.error("invalid type"));
        }
        self.put(&ty.name.text)?;
        if let Some(elem) = &ty.element {
            if ty.width.is_some()
                || !matches!(ty.name.text.as_str(), "array" | "complex")
                || elem.name.text == "array"
                || (ty.name.text == "complex" && elem.name.text != "float")
                || (ty.name.text == "array") == ty.dimensions.is_empty()
            {
                return Err(self.error("invalid element type or shape"));
            }
            self.put("[")?;
            self.ty(elem)?;
            for &dim in &ty.dimensions {
                self.put(", ")?;
                self.expr(dim, 0)?
            }
            self.put("]")
        } else {
            if !ty.dimensions.is_empty() || ty.name.text == "array" {
                return Err(self.error("missing array element type"));
            }
            self.width(ty.width)
        }
    }
    fn list(&mut self, ids: &[ExprId]) -> Printed {
        for (i, &id) in ids.iter().enumerate() {
            if i > 0 {
                self.put(", ")?
            }
            self.expr(id, 0)?
        }
        Ok(())
    }
    fn args(&mut self, ids: &[ExprId]) -> Printed {
        self.put("(")?;
        self.list(ids)?;
        self.put(")")
    }
    fn selection(&mut self, s: &Selection) -> Printed {
        match s {
            Selection::Single(id) => self.expr(*id, 0),
            Selection::Set(ids) => {
                self.put("{")?;
                self.list(ids)?;
                self.put("}")
            }
            Selection::Range { start, step, stop } => {
                if let Some(id) = start {
                    self.expr(*id, 0)?
                }
                self.put(":")?;
                if let Some(id) = step {
                    self.expr(*id, 0)?;
                    self.put(":")?
                }
                if let Some(id) = stop {
                    self.expr(*id, 0)?
                }
                Ok(())
            }
        }
    }
    fn expr(&mut self, id: ExprId, min: u8) -> Printed {
        let parent = self.location;
        self.location = ("exprs", id.0, Span::DUMMY);
        let node = self
            .p
            .exprs
            .get(id.0)
            .ok_or_else(|| self.error("unknown expression"))?;
        self.enter("exprs", id.0, node.span)?;
        let power = match &node.kind {
            Expr::Binary { op, .. } => {
                precedence(op).ok_or_else(|| self.error("invalid binary operator"))?
            }
            Expr::Unary { .. } => 12,
            _ => 14,
        };
        if power < min {
            self.put("(")?
        }
        match &node.kind {
            Expr::Ident(s) => self.token(s, TokenKind::Identifier)?,
            Expr::Integer(s) => self.token(s, TokenKind::Integer)?,
            Expr::Float(s) => self.token(s, TokenKind::Float)?,
            Expr::BitString(s) => self.token(s, TokenKind::BitString)?,
            Expr::Hardware(s) => self.token(s, TokenKind::HardwareQubit)?,
            Expr::Imaginary(s) => self.token(s, TokenKind::Imaginary)?,
            Expr::Duration(s) => self.token(s, TokenKind::Timing)?,
            Expr::DurationOf(b) => {
                self.put("durationof(")?;
                self.block(b)?;
                self.put(")")?
            }
            Expr::Bool(b) => self.put(if *b { "true" } else { "false" })?,
            Expr::Paren(x) => {
                self.put("(")?;
                self.expr(*x, 0)?;
                self.put(")")?
            }
            Expr::Unary { op, value } => {
                if !matches!(op.as_str(), "-" | "!" | "~") {
                    return Err(self.error("invalid unary operator"));
                }
                self.put(op)?;
                self.expr(*value, power)?
            }
            Expr::Binary { op, left, right } => {
                self.expr(*left, power + u8::from(op == "**"))?;
                self.put(" ")?;
                self.put(op)?;
                self.put(" ")?;
                self.expr(*right, power + u8::from(op != "**"))?
            }
            Expr::Cast { ty, value } => {
                self.ty(ty)?;
                self.args(&[*value])?
            }
            Expr::Call { name, args } => {
                if name.text == "pow" {
                    self.put("pow")?
                } else {
                    self.name(name)?
                }
                self.args(args)?
            }
            Expr::Array(ids) => {
                self.put("{")?;
                self.list(ids)?;
                self.put("}")?
            }
            Expr::Measure(x) => {
                self.put("measure ")?;
                self.expr(*x, 0)?
            }
            Expr::Index { base, selection } => {
                self.expr(*base, 14)?;
                self.put("[")?;
                self.selection(selection)?;
                self.put("]")?
            }
            Expr::MultiIndex { base, selections } => {
                self.expr(*base, 14)?;
                self.put("[")?;
                for (i, s) in selections.iter().enumerate() {
                    if i > 0 {
                        self.put(", ")?
                    }
                    self.selection(s)?
                }
                self.put("]")?
            }
            Expr::Error => return Err(self.error("recovered expression")),
        }
        if power < min {
            self.put(")")?
        }
        self.depth -= 1;
        self.location = parent;
        Ok(())
    }
    fn pad(&mut self) -> Printed {
        for _ in 0..self.indent {
            self.put("    ")?
        }
        Ok(())
    }
    fn block(&mut self, b: &Block) -> Printed {
        if !b.braced && b.stmts.len() != 1 {
            return Err(self.error("invalid unbraced block"));
        }
        self.put("{\n")?;
        self.indent += 1;
        for &id in &b.stmts {
            self.statement(id)?
        }
        self.indent -= 1;
        self.pad()?;
        self.put("}")
    }
    fn statement(&mut self, id: StmtId) -> Printed {
        let parent = self.location;
        self.location = ("stmts", id.0, Span::DUMMY);
        let node = self
            .p
            .stmts
            .get(id.0)
            .ok_or_else(|| self.error("unknown statement"))?;
        self.enter("stmts", id.0, node.span)?;
        if matches!(node.kind, Stmt::Annotated { .. }) {
            self.body(&node.kind)?;
            self.depth -= 1;
            self.location = parent;
            return Ok(());
        }
        self.pad()?;
        self.body(&node.kind)?;
        if !matches!(
            node.kind,
            Stmt::Block(_)
                | Stmt::Gate { .. }
                | Stmt::Def { .. }
                | Stmt::Box { .. }
                | Stmt::Pragma(_)
                | Stmt::Cal(_)
                | Stmt::Defcal { .. }
                | Stmt::If { .. }
                | Stmt::While { .. }
                | Stmt::For { .. }
                | Stmt::Switch { .. }
        ) {
            self.put(";")?
        }
        self.put("\n")?;
        self.depth -= 1;
        self.location = parent;
        Ok(())
    }
    fn param_type(&mut self, pt: &ParamType) -> Printed {
        match pt {
            ParamType::Scalar(ty) => self.ty(ty),
            ParamType::ArrayRef {
                kind,
                element,
                dimensions,
            } => {
                self.put(match kind {
                    ArrayRefKind::Readonly => "readonly array[",
                    ArrayRefKind::Mutable => "mutable array[",
                })?;
                self.ty(element)?;
                self.put(", ")?;
                match dimensions {
                    ArrayRefDims::Fixed(dims) => self.list(dims)?,
                    ArrayRefDims::Dim(id) => {
                        self.put("#dim = ")?;
                        self.expr(*id, 0)?;
                    }
                }
                self.put("]")
            }
        }
    }
    fn param(&mut self, p: &Param) -> Printed {
        if let ParamType::Scalar(ty) = &p.ty
            && matches!(ty.name.text.as_str(), "qreg" | "creg")
        {
            self.put(&ty.name.text)?;
            self.put(" ")?;
            self.name(&p.name)?;
            return self.width(ty.width);
        }
        self.param_type(&p.ty)?;
        self.put(" ")?;
        self.name(&p.name)
    }
    fn calibration_body(&mut self, body: &str) -> Printed {
        let mut probe = String::new();
        if probe.try_reserve(body.len().saturating_add(6)).is_err() {
            return Err(self.error("calibration body allocation failed"));
        }
        probe.push_str("cal {");
        probe.push_str(body);
        probe.push('}');
        let out = lex_with_options(&probe, &self.opts);
        if out.failed
            || !matches!(
                &out.tokens[..],
                [t0, t1, t2]
                    if t0.kind == TokenKind::Keyword
                        && t1.kind == TokenKind::Whitespace
                        && t2.kind == TokenKind::CalibrationBlock
            )
        {
            return Err(self.error("unsafe or unbalanced calibration body"));
        }
        self.put("{")?;
        self.put(body)?;
        self.put("}")
    }
    fn body(&mut self, s: &Stmt) -> Printed {
        match s {
            Stmt::Include(path) => {
                if path.is_empty()
                    || path.chars().any(char::is_control)
                    || (path.contains('"') && path.contains('\''))
                {
                    return Err(self.error("unsafe include path"));
                }
                let q = if path.contains('"') { "'" } else { "\"" };
                self.put("include ")?;
                self.put(q)?;
                self.put(path)?;
                self.put(q)?
            }
            Stmt::Declare {
                ty,
                name,
                constant,
                init,
            } => {
                if *constant {
                    self.put("const ")?
                }
                if matches!(ty.name.text.as_str(), "qreg" | "creg") {
                    if ty.element.is_some() || !ty.dimensions.is_empty() {
                        return Err(self.error("invalid register type"));
                    }
                    self.put(&ty.name.text)?;
                    self.put(" ")?;
                    self.name(name)?;
                    self.width(ty.width)?
                } else {
                    self.ty(ty)?;
                    self.put(" ")?;
                    self.name(name)?
                }
                if let Some(x) = init {
                    self.put(" = ")?;
                    self.expr(*x, 0)?
                }
            }
            Stmt::Io { input, ty, name } => {
                self.put(if *input { "input " } else { "output " })?;
                self.ty(ty)?;
                self.put(" ")?;
                self.name(name)?
            }
            Stmt::Alias { name, parts } => {
                self.put("let ")?;
                self.name(name)?;
                self.put(" = ")?;
                for (i, &part) in parts.iter().enumerate() {
                    if i > 0 {
                        self.put(" ++ ")?
                    }
                    self.expr(part, 0)?
                }
            }
            Stmt::Gate {
                name,
                params,
                qubits,
                body,
            } => {
                self.put("gate ")?;
                self.name(name)?;
                if !params.is_empty() {
                    self.put("(")?;
                    self.names(params)?;
                    self.put(")")?
                }
                self.put(" ")?;
                self.names(qubits)?;
                self.put(" ")?;
                self.block(body)?
            }
            Stmt::Call {
                name,
                modifiers,
                duration,
                args,
                operands,
            } => {
                for m in modifiers {
                    if !matches!(m.name.text.as_str(), "inv" | "pow" | "ctrl" | "negctrl") {
                        return Err(self.error("invalid modifier"));
                    }
                    self.put(&m.name.text)?;
                    if let Some(id) = m.arg {
                        self.args(&[id])?
                    }
                    self.put(" @ ")?
                }
                if name.text == "gphase" {
                    self.put("gphase")?
                } else {
                    self.name(name)?
                }
                if !args.is_empty() || (operands.is_empty() && name.text != "gphase") {
                    self.args(args)?
                }
                if let Some(d) = duration {
                    self.put("[")?;
                    self.expr(*d, 0)?;
                    self.put("]")?;
                }
                if !operands.is_empty() {
                    self.put(" ")?;
                    self.list(operands)?
                }
            }
            Stmt::Def {
                name,
                params,
                return_type,
                body,
            } => {
                self.put("def ")?;
                self.name(name)?;
                self.put("(")?;
                for (i, p) in params.iter().enumerate() {
                    if i > 0 {
                        self.put(", ")?;
                    }
                    self.param(p)?;
                }
                self.put(")")?;
                if let Some(ret) = return_type {
                    self.put(" -> ")?;
                    self.ty(ret)?;
                }
                self.put(" ")?;
                self.block(body)?;
            }
            Stmt::Extern {
                name,
                params,
                return_type,
            } => {
                self.put("extern ")?;
                self.name(name)?;
                self.put("(")?;
                for (i, p) in params.iter().enumerate() {
                    if i > 0 {
                        self.put(", ")?;
                    }
                    self.param_type(p)?;
                }
                self.put(")")?;
                if let Some(ret) = return_type {
                    self.put(" -> ")?;
                    self.ty(ret)?;
                }
            }
            Stmt::Return(value) => {
                self.put("return")?;
                if let Some(id) = value {
                    self.put(" ")?;
                    self.expr(*id, 0)?;
                }
            }
            Stmt::Delay { duration, operands } => {
                self.put("delay[")?;
                self.expr(*duration, 0)?;
                self.put("]")?;
                if !operands.is_empty() {
                    self.put(" ")?;
                    self.list(operands)?;
                }
            }
            Stmt::Box { duration, body } => {
                self.put("box")?;
                if let Some(d) = duration {
                    self.put("[")?;
                    self.expr(*d, 0)?;
                    self.put("]")?;
                }
                self.put(" ")?;
                self.block(body)?;
            }
            Stmt::Pragma(content) => {
                if content.contains(['\r', '\n']) {
                    return Err(self.error("pragma content cannot contain newlines"));
                }
                self.put("pragma")?;
                if !content.is_empty() {
                    self.put(" ")?;
                    self.put(content)?;
                }
            }
            Stmt::Annotated { annotations, stmt } => {
                for ann in annotations {
                    self.pad()?;
                    self.put("@")?;
                    self.name(&ann.name)?;
                    if let Some(content) = &ann.content {
                        if content.contains(['\r', '\n']) {
                            return Err(self.error("annotation content cannot contain newlines"));
                        }
                        if !content.is_empty() {
                            self.put(" ")?;
                            self.put(content)?;
                        }
                    }
                    self.put("\n")?;
                }
                self.statement(*stmt)?;
            }
            Stmt::DefcalGrammar(grammar) => {
                if grammar.is_empty()
                    || grammar.chars().any(char::is_control)
                    || (grammar.contains('"') && grammar.contains('\''))
                {
                    return Err(self.error("unsafe calibration grammar name"));
                }
                let q = if grammar.contains('"') { "'" } else { "\"" };
                self.put("defcalgrammar ")?;
                self.put(q)?;
                self.put(grammar)?;
                self.put(q)?;
            }
            Stmt::Cal(body) => {
                self.put("cal ")?;
                self.calibration_body(body)?;
            }
            Stmt::Defcal {
                target,
                args,
                operands,
                return_type,
                body,
            } => {
                self.put("defcal ")?;
                match target {
                    DefcalTarget::Gate(name) => self.name(name)?,
                    DefcalTarget::Measure => self.put("measure")?,
                    DefcalTarget::Reset => self.put("reset")?,
                    DefcalTarget::Delay => self.put("delay")?,
                }
                if matches!(target, DefcalTarget::Delay) {
                    if let [arg] = args.as_slice() {
                        self.put("[")?;
                        match arg {
                            DefcalArg::Param(p) => self.param(p)?,
                            DefcalArg::Expr(id) => self.expr(*id, 0)?,
                        }
                        self.put("]")?;
                    } else {
                        return Err(self.error("defcal delay requires one duration argument"));
                    }
                } else if !args.is_empty() {
                    self.put("(")?;
                    for (i, arg) in args.iter().enumerate() {
                        if i > 0 {
                            self.put(", ")?;
                        }
                        match arg {
                            DefcalArg::Param(p) => self.param(p)?,
                            DefcalArg::Expr(id) => self.expr(*id, 0)?,
                        }
                    }
                    self.put(")")?;
                }
                if !operands.is_empty() {
                    self.put(" ")?;
                    self.list(operands)?;
                }
                if let Some(ret) = return_type {
                    self.put(" -> ")?;
                    self.ty(ret)?;
                }
                self.put(" ")?;
                self.calibration_body(body)?;
            }
            Stmt::Reset(id) => {
                self.put("reset ")?;
                self.expr(*id, 0)?
            }
            Stmt::Barrier(ids) => {
                self.put("barrier")?;
                if !ids.is_empty() {
                    self.put(" ")?;
                    self.list(ids)?
                }
            }
            Stmt::Measure { source, target } => {
                self.put("measure ")?;
                self.expr(*source, 0)?;
                if let Some(x) = target {
                    self.put(" -> ")?;
                    self.expr(*x, 0)?
                }
            }
            Stmt::Assign { target, op, value } => {
                self.expr(*target, 0)?;
                self.put(" ")?;
                self.token(op, TokenKind::Symbol)?;
                self.put(" ")?;
                self.expr(*value, 0)?
            }
            Stmt::If {
                condition,
                then_block,
                else_block,
            } => {
                self.put("if ")?;
                self.args(&[*condition])?;
                self.put(" ")?;
                self.block(then_block)?;
                if let Some(b) = else_block {
                    self.put(" else ")?;
                    self.block(b)?
                }
            }
            Stmt::While { condition, body } => {
                self.put("while ")?;
                self.args(&[*condition])?;
                self.put(" ")?;
                self.block(body)?
            }
            Stmt::For {
                ty,
                name,
                iterable,
                body,
            } => {
                self.put("for ")?;
                self.ty(ty)?;
                self.put(" ")?;
                self.name(name)?;
                self.put(" in ")?;
                let range = matches!(iterable, Selection::Range { .. });
                if range {
                    self.put("[")?
                }
                self.selection(iterable)?;
                if range {
                    self.put("]")?
                }
                self.put(" ")?;
                self.block(body)?
            }
            Stmt::Switch { value, cases } => {
                self.put("switch ")?;
                self.args(&[*value])?;
                self.put(" {\n")?;
                self.indent += 1;
                for case in cases {
                    self.pad()?;
                    if case.labels.is_empty() {
                        self.put("default ")?
                    } else {
                        self.put("case ")?;
                        self.list(&case.labels)?;
                        self.put(" ")?
                    }
                    self.block(&case.body)?;
                    self.put("\n")?
                }
                self.indent -= 1;
                self.pad()?;
                self.put("}")?
            }
            Stmt::Block(b) => self.block(b)?,
            Stmt::Break => self.put("break")?,
            Stmt::Continue => self.put("continue")?,
            Stmt::End => self.put("end")?,
            Stmt::Expr(expr) => self.expr(*expr, 0)?,
            Stmt::Error => return Err(self.error("recovered statement")),
        }
        Ok(())
    }
}
