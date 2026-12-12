//! Owned abstract syntax tree types for OpenQASM 2.
//!
//! All nodes use owned value semantics with no borrowed lifetimes so the tree
//! can cross FFI boundaries or outlive the source buffer.

use qasmkit_common::{
    Diagnostic, RenderOptions, Severity, SourceMap, Span, Version, render_diagnostics_with,
};

use crate::token::Comment;

/// Output of parsing a main OpenQASM 2 source file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ParseOutput {
    /// Parsed (or error-recovered) OpenQASM 2 program AST.
    pub program: Program,
    /// `//` line comments collected out of band in source order.
    pub comments: Vec<Comment>,
    /// Lexing and parsing diagnostics collected while parsing.
    pub diagnostics: Vec<Diagnostic>,
}

impl ParseOutput {
    /// Returns `true` if any diagnostic has [`Severity::Error`].
    pub fn has_errors(&self) -> bool {
        self.diagnostics
            .iter()
            .any(|d| d.severity == Severity::Error)
    }

    /// Renders all diagnostics as plain text for a single root source (`SourceId::ROOT`).
    ///
    /// Callers who parsed with a non-root [`qasmkit_common::SourceId`] via
    /// [`crate::parse_in_source`] should render against their shared [`SourceMap`]
    /// using [`qasmkit_common::render_diagnostics_with`].
    pub fn render_diagnostics(&self, source_name: &str, source: &str) -> String {
        self.render_diagnostics_with(source_name, source, &RenderOptions::plain())
    }

    /// Renders all diagnostics with `options` for a single root source (`SourceId::ROOT`).
    pub fn render_diagnostics_with(
        &self,
        source_name: &str,
        source: &str,
        options: &RenderOptions,
    ) -> String {
        let mut sources = SourceMap::new();
        let _ = sources.add_file(source_name, source);
        render_diagnostics_with(&self.diagnostics, &sources, options)
    }
}

/// Output of parsing an included OpenQASM 2 source file (`statement*`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IncludeParseOutput {
    /// Parsed top-level statements from the included file.
    pub statements: Vec<Stmt>,
    /// `//` line comments collected out of band in source order.
    pub comments: Vec<Comment>,
    /// Lexing and parsing diagnostics collected while parsing the included file.
    pub diagnostics: Vec<Diagnostic>,
}

impl IncludeParseOutput {
    /// Returns `true` if any diagnostic has [`Severity::Error`].
    pub fn has_errors(&self) -> bool {
        self.diagnostics
            .iter()
            .any(|d| d.severity == Severity::Error)
    }

    /// Renders all diagnostics as plain text for a single root source (`SourceId::ROOT`).
    ///
    /// Callers who parsed with a non-root [`qasmkit_common::SourceId`] via
    /// [`crate::parse_include_in_source`] should render against their shared [`SourceMap`]
    /// using [`qasmkit_common::render_diagnostics_with`].
    pub fn render_diagnostics(&self, source_name: &str, source: &str) -> String {
        self.render_diagnostics_with(source_name, source, &RenderOptions::plain())
    }

    /// Renders all diagnostics with `options` for a single root source (`SourceId::ROOT`).
    pub fn render_diagnostics_with(
        &self,
        source_name: &str,
        source: &str,
        options: &RenderOptions,
    ) -> String {
        let mut sources = SourceMap::new();
        let _ = sources.add_file(source_name, source);
        render_diagnostics_with(&self.diagnostics, &sources, options)
    }
}

/// A parsed OpenQASM 2 program.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Program {
    /// Leading `OPENQASM <version>;` header, if present.
    pub version: Option<VersionHeader>,
    /// Top-level statements in source order.
    pub statements: Vec<Stmt>,
    /// Span covering the full program.
    pub span: Span,
}

impl Program {
    /// Creates a [`Program`] from its version header, statements, and span.
    pub fn new(version: Option<VersionHeader>, statements: Vec<Stmt>, span: Span) -> Self {
        Self {
            version,
            statements,
            span,
        }
    }
}

/// Leading `OPENQASM <version>;` header.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VersionHeader {
    /// Raw text of the version token, or empty when missing or non-numeric.
    pub raw: String,
    /// Parsed version number when syntactically valid and representable.
    pub version: Option<Version>,
    /// Span covering the `OPENQASM ...;` header statement.
    pub span: Span,
}

/// An identifier with its source span.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Ident {
    /// Identifier text.
    pub name: String,
    /// Source span of the identifier token.
    pub span: Span,
}

impl Ident {
    /// Creates an identifier with the given name and span.
    pub fn new(name: impl Into<String>, span: Span) -> Self {
        Self {
            name: name.into(),
            span,
        }
    }
}

/// A raw non-negative decimal integer literal token.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IntLiteral {
    /// Raw decimal literal text as written in source.
    pub raw: String,
    /// Source span of the integer token.
    pub span: Span,
}

impl IntLiteral {
    /// Creates an integer literal node with the given raw text and span.
    pub fn new(raw: impl Into<String>, span: Span) -> Self {
        Self {
            raw: raw.into(),
            span,
        }
    }
}

/// A raw floating-point literal token.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RealLiteral {
    /// Raw floating-point literal text as written in source.
    pub raw: String,
    /// Source span of the real literal token.
    pub span: Span,
}

impl RealLiteral {
    /// Creates a real literal node with the given raw text and span.
    pub fn new(raw: impl Into<String>, span: Span) -> Self {
        Self {
            raw: raw.into(),
            span,
        }
    }
}

/// A quantum or classical register operand, optionally indexed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Argument {
    /// Whole register reference `<name>`.
    Register {
        /// Register identifier.
        name: Ident,
        /// Span covering the register operand.
        span: Span,
    },
    /// Single indexed element `<name>[<index>]`.
    Indexed {
        /// Register identifier.
        name: Ident,
        /// Zero-based bit index literal.
        index: IntLiteral,
        /// Span covering `<name>[<index>]`.
        span: Span,
    },
}

impl Argument {
    /// Returns the register identifier referenced by this operand.
    pub const fn name(&self) -> &Ident {
        match self {
            Self::Register { name, .. } | Self::Indexed { name, .. } => name,
        }
    }

    /// Returns the source span covering the operand.
    pub const fn span(&self) -> Span {
        match self {
            Self::Register { span, .. } | Self::Indexed { span, .. } => *span,
        }
    }
}

/// A top-level OpenQASM 2 statement.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Stmt {
    /// `include "<path>";` where `path` has its surrounding quotes removed and
    /// `path_span` covers the full string literal token (including quotes).
    Include {
        /// Unquoted include path text.
        path: String,
        /// Span of the string literal token (including quotes).
        path_span: Span,
        /// Span covering the full `include` statement.
        span: Span,
    },
    /// `qreg <name>[<size>];`
    QReg {
        /// Declared quantum register name.
        name: Ident,
        /// Declared register width literal.
        size: IntLiteral,
        /// Span covering the declaration statement.
        span: Span,
    },
    /// `creg <name>[<size>];`
    CReg {
        /// Declared classical register name.
        name: Ident,
        /// Declared register width literal.
        size: IntLiteral,
        /// Span covering the declaration statement.
        span: Span,
    },
    /// `gate <name>(<params>) <qubits> { <body> }`
    Gate(GateDecl),
    /// `opaque <name>(<params>) <qubits>;`
    Opaque(OpaqueDecl),
    /// An unconditional quantum operation.
    QOp(QOp),
    /// `if (<register> == <value>) <op>`
    If {
        /// Equality condition guarding the inner operation.
        condition: IfCondition,
        /// Guarded quantum operation.
        op: Box<QOp>,
        /// Span covering the full `if` statement.
        span: Span,
    },
    /// `barrier <qubits>;`
    Barrier {
        /// Barrier target operands (empty when lenient `barrier;` was parsed).
        qubits: Vec<Argument>,
        /// Span covering the `barrier` statement.
        span: Span,
    },
    /// A redundant `;` statement.
    Empty(Span),
    /// Placeholder produced after recovering from a malformed statement.
    Error(Span),
}

impl Stmt {
    /// Returns the source span covering the statement.
    pub const fn span(&self) -> Span {
        match self {
            Self::Include { span, .. }
            | Self::QReg { span, .. }
            | Self::CReg { span, .. }
            | Self::If { span, .. }
            | Self::Barrier { span, .. }
            | Self::Empty(span)
            | Self::Error(span) => *span,
            Self::Gate(decl) => decl.span,
            Self::Opaque(decl) => decl.span,
            Self::QOp(op) => op.span(),
        }
    }
}

/// A quantum operation allowed at the top level or as the body of `if`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum QOp {
    /// Built-in single-qubit rotation `U(theta, phi, lambda) target;`.
    UGate(UGateOp),
    /// Built-in controlled-NOT `CX control, target;`.
    CxGate(CxGateOp),
    /// Invocation of a declared, opaque, or custom built-in gate.
    GateCall(GateCallOp),
    /// Measurement `measure <qubit> -> <clbit>;`.
    Measure {
        /// Quantum operand being measured.
        qubit: Argument,
        /// Classical destination operand.
        clbit: Argument,
        /// Span covering the `measure` statement.
        span: Span,
    },
    /// Reset `reset <target>;`.
    Reset {
        /// Quantum operand being reset to `|0>`.
        target: Argument,
        /// Span covering the `reset` statement.
        span: Span,
    },
    /// Placeholder produced after recovering from a malformed quantum operation.
    Error(Span),
}

impl QOp {
    /// Returns the source span covering the quantum operation.
    pub const fn span(&self) -> Span {
        match self {
            Self::UGate(op) => op.span,
            Self::CxGate(op) => op.span,
            Self::GateCall(op) => op.span,
            Self::Measure { span, .. } | Self::Reset { span, .. } | Self::Error(span) => *span,
        }
    }
}

/// Built-in single-qubit gate `U(theta, phi, lambda) target;`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UGateOp {
    /// Classical angle arguments (valid OpenQASM 2 requires exactly 3).
    pub params: Vec<Expr>,
    /// Target qubit or quantum register.
    pub target: Argument,
    /// Span covering the `U` operation.
    pub span: Span,
}

/// Built-in controlled-NOT gate `CX control, target;`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CxGateOp {
    /// Control qubit or quantum register.
    pub control: Argument,
    /// Target qubit or quantum register.
    pub target: Argument,
    /// Span covering the `CX` operation.
    pub span: Span,
}

/// Invocation of a declared or opaque gate.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GateCallOp {
    /// Callee gate identifier.
    pub name: Ident,
    /// Classical angle argument expressions.
    pub params: Vec<Expr>,
    /// Preserves whether an explicit `(...)` parameter list appeared in source.
    pub has_param_parens: bool,
    /// Quantum operand arguments.
    pub qubits: Vec<Argument>,
    /// Span covering the gate call statement.
    pub span: Span,
}

/// User-defined gate declaration.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GateDecl {
    /// Declared gate name.
    pub name: Ident,
    /// Formal classical angle parameter names.
    pub params: Vec<Ident>,
    /// Preserves whether an explicit `(...)` parameter list appeared in source.
    pub has_param_parens: bool,
    /// Formal quantum parameter names.
    pub qubits: Vec<Ident>,
    /// Operations inside the `{ ... }` gate body.
    pub body: Vec<GateOp>,
    /// Span covering the full `gate` declaration.
    pub span: Span,
}

/// Opaque gate declaration.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OpaqueDecl {
    /// Declared opaque gate name.
    pub name: Ident,
    /// Formal classical angle parameter names.
    pub params: Vec<Ident>,
    /// Preserves whether an explicit `(...)` parameter list appeared in source.
    pub has_param_parens: bool,
    /// Formal quantum parameter names.
    pub qubits: Vec<Ident>,
    /// Span covering the full `opaque` declaration.
    pub span: Span,
}

/// An operation allowed inside a `gate` declaration body.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum GateOp {
    /// Built-in `U(theta, phi, lambda) target;` inside a gate body.
    UGate(UGateOp),
    /// Built-in `CX control, target;` inside a gate body.
    CxGate(CxGateOp),
    /// Call to a previously declared gate inside a gate body.
    GateCall(GateCallOp),
    /// `barrier <qubits>;` targeting formal qubit parameters (empty when lenient `barrier;` was parsed).
    Barrier {
        /// Formal qubit parameter identifiers listed in the barrier.
        qubits: Vec<Ident>,
        /// Span covering the `barrier` statement.
        span: Span,
    },
    /// Placeholder produced after recovering from a malformed gate body item.
    Error(Span),
}

impl GateOp {
    /// Returns the source span covering the gate body operation.
    pub const fn span(&self) -> Span {
        match self {
            Self::UGate(op) => op.span,
            Self::CxGate(op) => op.span,
            Self::GateCall(op) => op.span,
            Self::Barrier { span, .. } | Self::Error(span) => *span,
        }
    }
}

/// Classical equality guard `<register> == <value>` in an `if` statement.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IfCondition {
    /// Classical register being compared.
    pub register: Ident,
    /// Unsigned integer literal value compared against the register.
    pub value: IntLiteral,
    /// Span covering `<register> == <value>`.
    pub span: Span,
}

/// An angle expression node.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Expr {
    /// Floating-point literal.
    Real(RealLiteral),
    /// Non-negative integer literal.
    Int(IntLiteral),
    /// Built-in constant `pi`.
    Pi(Span),
    /// Identifier reference (valid for classical parameters inside gate bodies).
    Ident(Ident),
    /// Prefix unary operation (`-x` or lenient `+x`).
    Unary {
        /// Unary operator.
        op: UnaryOp,
        /// Operand expression.
        operand: Box<Expr>,
        /// Span covering the unary expression.
        span: Span,
    },
    /// Binary infix operation (`+`, `-`, `*`, `/`, `^`).
    Binary {
        /// Binary operator.
        op: BinaryOp,
        /// Left-hand operand.
        lhs: Box<Expr>,
        /// Right-hand operand.
        rhs: Box<Expr>,
        /// Span covering the binary expression.
        span: Span,
    },
    /// Built-in unary math function call (such as `sin(x)`).
    MathCall {
        /// Math function being called.
        func: MathFunc,
        /// Argument expression.
        arg: Box<Expr>,
        /// Span covering `<func>(<arg>)`.
        span: Span,
    },
    /// Explicitly parenthesized expression `(<expr>)`.
    Group {
        /// Inner grouped expression.
        expr: Box<Expr>,
        /// Span covering `(<expr>)`.
        span: Span,
    },
    /// Placeholder produced after a syntax error or expression budget overflow.
    Error(Span),
}

impl Expr {
    /// Returns the source span covering the expression.
    pub const fn span(&self) -> Span {
        match self {
            Self::Real(lit) => lit.span,
            Self::Int(lit) => lit.span,
            Self::Ident(ident) => ident.span,
            Self::Pi(span)
            | Self::Unary { span, .. }
            | Self::Binary { span, .. }
            | Self::MathCall { span, .. }
            | Self::Group { span, .. }
            | Self::Error(span) => *span,
        }
    }
}

impl Drop for Expr {
    fn drop(&mut self) {
        let mut stack = Vec::new();
        drain_expr_children(self, &mut stack);
        while let Some(mut node) = stack.pop() {
            drain_expr_children(&mut node, &mut stack);
        }
    }
}

fn drain_expr_children(expr: &mut Expr, stack: &mut Vec<Expr>) {
    match expr {
        Expr::Unary { operand, .. }
        | Expr::MathCall { arg: operand, .. }
        | Expr::Group { expr: operand, .. } => {
            stack.push(std::mem::replace(operand.as_mut(), Expr::Pi(Span::DUMMY)));
        }
        Expr::Binary { lhs, rhs, .. } => {
            stack.push(std::mem::replace(lhs.as_mut(), Expr::Pi(Span::DUMMY)));
            stack.push(std::mem::replace(rhs.as_mut(), Expr::Pi(Span::DUMMY)));
        }
        Expr::Real(_) | Expr::Int(_) | Expr::Pi(_) | Expr::Ident(_) | Expr::Error(_) => {}
    }
}

/// Prefix unary operator in an expression.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum UnaryOp {
    /// Arithmetic negation (`-x`).
    Neg,
    /// Lenient unary plus (`+x`).
    Pos,
}

/// Binary infix operator in an expression.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum BinaryOp {
    /// Addition (`+`).
    Add,
    /// Subtraction (`-`).
    Sub,
    /// Multiplication (`*`).
    Mul,
    /// Division (`/`).
    Div,
    /// Right-associative exponentiation (`^`).
    Pow,
}

/// Built-in unary mathematical function in an expression.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum MathFunc {
    /// Sine (`sin`).
    Sin,
    /// Cosine (`cos`).
    Cos,
    /// Tangent (`tan`).
    Tan,
    /// Natural exponential (`exp`).
    Exp,
    /// Natural logarithm (`ln`).
    Ln,
    /// Square root (`sqrt`).
    Sqrt,
}
