//! Single-file syntax. IDs index their owning program only. Nested syntax uses
//! flat arenas so even an invalid tree can be cloned and dropped iteratively.
use qasmkit_common::{Span, Version};
use std::ops::Range;

/// An occurrence of a name before binding.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Name {
    /// Original spelling.
    pub text: String,
    /// Identifier location.
    pub span: Span,
}
/// Type designator, including the old register syntax.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Type {
    /// Source type keyword.
    pub name: Name,
    /// Size expression, if present.
    pub width: Option<ExprId>,
    /// Array element or explicit complex component type.
    pub element: Option<Box<Type>>,
    /// Array extents in source order.
    pub dimensions: Vec<ExprId>,
}
/// File-local statement index.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct StmtId(pub usize);
/// File-local expression index.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ExprId(pub usize);
/// Source extent and syntax of an arena entry.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Node<T> {
    /// UTF-8 byte range.
    pub span: Span,
    /// Half-open range in the original token stream, including internal trivia.
    pub tokens: Range<usize>,
    /// Syntax payload.
    pub kind: T,
}
/// One source file, before include expansion.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Program {
    /// Effective language version.
    pub version: Version,
    /// Explicit header if written.
    pub header: Option<Span>,
    /// Top-level statements in source order.
    pub roots: Vec<StmtId>,
    /// Statement arena.
    pub stmts: Vec<Node<Stmt>>,
    /// Expression arena.
    pub exprs: Vec<Node<Expr>>,
}
/// A scope, retaining single-statement versus braced spelling.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Block {
    /// Extent including braces if present.
    pub span: Span,
    /// True for an explicit pair of braces.
    pub braced: bool,
    /// Direct children in lexical order.
    pub stmts: Vec<StmtId>,
}
/// One gate modifier, in outer-to-inner order.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Modifier {
    /// Modifier keyword.
    pub name: Name,
    /// Optional control count or required exponent.
    pub arg: Option<ExprId>,
}
/// One non-fallthrough switch arm.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SwitchCase {
    /// Full extent from keyword through the closing brace.
    pub span: Span,
    /// Empty for the default arm.
    pub labels: Vec<ExprId>,
    /// Independent lexical scope.
    pub body: Block,
}
/// Mutability qualifier on a subroutine or extern array reference parameter.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ArrayRefKind {
    /// Read-only array reference (`readonly array[...]`).
    Readonly,
    /// Mutable array reference (`mutable array[...]`).
    Mutable,
}
/// Dimension specification for an array reference parameter.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ArrayRefDims {
    /// Fixed compile-time extents (`array[T, d0, d1, ...]`).
    Fixed(Vec<ExprId>),
    /// Arbitrary extents with fixed rank (`array[T, #dim = N]`).
    Dim(ExprId),
}
/// Parameter type in a `def` or `extern` signature.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ParamType {
    /// Scalar, bit/qubit register, or legacy `qreg`/`creg` type.
    Scalar(Type),
    /// Qualified array reference type.
    ArrayRef {
        /// Whether writes through this reference are permitted.
        kind: ArrayRefKind,
        /// Element scalar type.
        element: Type,
        /// Fixed dimensions or `#dim = N`.
        dimensions: ArrayRefDims,
    },
}
/// Named formal parameter in a `def` or `defcal` signature.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Param {
    /// Parameter type.
    pub ty: ParamType,
    /// Parameter name.
    pub name: Name,
    /// Full parameter span.
    pub span: Span,
}
/// Statement annotation (`@name` with optional line payload).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Annotation {
    /// Annotation name without leading `@`.
    pub name: Name,
    /// Raw single-line payload after horizontal whitespace, if present.
    pub content: Option<String>,
    /// Span covering `@name` and optional payload.
    pub span: Span,
}
/// Operation targeted by a `defcal` declaration.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DefcalTarget {
    /// Named gate calibration.
    Gate(Name),
    /// Measurement calibration (`defcal measure ...`).
    Measure,
    /// Reset calibration (`defcal reset ...`).
    Reset,
    /// Delay calibration (`defcal delay[...] ...`).
    Delay,
}
/// Parameter or specialization value in a `defcal` header.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DefcalArg {
    /// Typed formal parameter (e.g. `angle[20] theta`).
    Param(Param),
    /// Specialized expression argument (e.g. `pi / 2`).
    Expr(ExprId),
}
/// Core statement syntax.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Stmt {
    /// Requested path, without quotes.
    Include(String),
    /// Quantum or classical storage declaration.
    Declare {
        /// Declared type.
        ty: Type,
        /// Binding.
        name: Name,
        /// Whether declared const.
        constant: bool,
        /// Optional initializer.
        init: Option<ExprId>,
    },
    /// Ordered alias concatenation.
    Alias {
        /// New binding.
        name: Name,
        /// Referenced views.
        parts: Vec<ExprId>,
    },
    /// User gate definition.
    Gate {
        /// Gate name.
        name: Name,
        /// Classical formals.
        params: Vec<Name>,
        /// Quantum formals.
        qubits: Vec<Name>,
        /// Unitary body.
        body: Block,
    },
    /// Gate or subroutine call statement.
    Call {
        /// Callee.
        name: Name,
        /// Outermost first.
        modifiers: Vec<Modifier>,
        /// Optional gate duration designator (`g(...)[100ns] q;`).
        duration: Option<ExprId>,
        /// Classical or subroutine arguments.
        args: Vec<ExprId>,
        /// Controls followed by targets.
        operands: Vec<ExprId>,
    },
    /// Subroutine definition (`def`).
    Def {
        /// Subroutine name.
        name: Name,
        /// Formal parameters.
        params: Vec<Param>,
        /// Optional scalar return type.
        return_type: Option<Type>,
        /// Subroutine body.
        body: Block,
    },
    /// External classical function declaration (`extern`).
    Extern {
        /// Function name.
        name: Name,
        /// Parameter types.
        params: Vec<ParamType>,
        /// Optional scalar return type.
        return_type: Option<Type>,
    },
    /// Return from a subroutine.
    Return(Option<ExprId>),
    /// Explicit timing delay (`delay[duration] q0, q1;`).
    Delay {
        /// Duration or stretch expression.
        duration: ExprId,
        /// Optional target qubits (empty means all qubits in scope).
        operands: Vec<ExprId>,
    },
    /// Timing box (`box` or `box[duration] { ... }`).
    Box {
        /// Optional explicit box duration.
        duration: Option<ExprId>,
        /// Scoped body.
        body: Block,
    },
    /// Compiler or backend pragma directive.
    Pragma(String),
    /// One or more annotations attached to a statement.
    Annotated {
        /// Annotations in source order.
        annotations: Vec<Annotation>,
        /// Target statement.
        stmt: StmtId,
    },
    /// Calibration grammar selection (`defcalgrammar "openpulse";`).
    DefcalGrammar(String),
    /// Shared calibration block (`cal { ... }`).
    Cal(String),
    /// Calibration definition (`defcal ... { ... }`).
    Defcal {
        /// Calibrated gate or operation.
        target: DefcalTarget,
        /// Classical parameters or specialized values.
        args: Vec<DefcalArg>,
        /// Physical or formal qubit operands.
        operands: Vec<ExprId>,
        /// Optional return type.
        return_type: Option<Type>,
        /// Raw verbatim calibration body excluding outer braces.
        body: String,
    },
    /// Reset a quantum operand.
    Reset(ExprId),
    /// Synchronize the given operands or all in scope.
    Barrier(Vec<ExprId>),
    /// Arrow or discarded measurement.
    Measure {
        /// Quantum operand.
        source: ExprId,
        /// Optional classical destination.
        target: Option<ExprId>,
    },
    /// Assignment including measurement RHS.
    Assign {
        /// Writable place.
        target: ExprId,
        /// Assignment operator.
        op: String,
        /// Right hand side.
        value: ExprId,
    },
    /// Classical branch.
    If {
        /// Predicate.
        condition: ExprId,
        /// Taken body.
        then_block: Block,
        /// Alternative body.
        else_block: Option<Block>,
    },
    /// Explicit program interface declaration.
    Io {
        /// True for input, false for output.
        input: bool,
        /// Interface type.
        ty: Type,
        /// Binding.
        name: Name,
    },
    /// Pre-test loop.
    While {
        /// Loop predicate.
        condition: ExprId,
        /// Repeated statements.
        body: Block,
    },
    /// Iteration over a set, range, or iterable expression.
    For {
        /// Iteration variable type.
        ty: Type,
        /// Iteration variable.
        name: Name,
        /// Single denotes an iterable expression.
        iterable: Selection,
        /// Repeated statements.
        body: Block,
    },
    /// Integer dispatch introduced in 3.1.
    Switch {
        /// Selector.
        value: ExprId,
        /// Arms in source order.
        cases: Vec<SwitchCase>,
    },
    /// Exit the nearest loop.
    Break,
    /// Advance the nearest loop.
    Continue,
    /// Terminate the program.
    End,
    /// Standalone scope.
    Block(Block),
    /// Standalone expression statement (`a + 2;`).
    Expr(ExprId),
    /// Invalid statement retained during recovery.
    Error,
}
/// A single dimension of indexing.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Selection {
    /// Scalar selection.
    Single(ExprId),
    /// Ordered discrete selection.
    Set(Vec<ExprId>),
    /// Inclusive slice.
    Range {
        /// First index.
        start: Option<ExprId>,
        /// Signed stride.
        step: Option<ExprId>,
        /// Inclusive endpoint.
        stop: Option<ExprId>,
    },
}
/// Core expression syntax. Numeric strings retain radix and separators.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Expr {
    /// Name reference.
    Ident(String),
    /// Integer literal.
    Integer(String),
    /// Real literal.
    Float(String),
    /// Imaginary literal, including its suffix.
    Imaginary(String),
    /// Duration literal, including its unit (`100dt`, `50ns`, `1.5us`, etc.).
    Duration(String),
    /// Duration query over an unevaluated block (`durationof({ ... })`).
    DurationOf(Block),
    /// Nested array initializer.
    Array(Vec<ExprId>),
    /// Bit string including delimiters.
    BitString(String),
    /// Boolean literal.
    Bool(bool),
    /// Physical operand including the dollar sign.
    Hardware(String),
    /// Explicit grouping.
    Paren(ExprId),
    /// Prefix expression.
    Unary {
        /// Operator spelling.
        op: String,
        /// Operand.
        value: ExprId,
    },
    /// Infix expression.
    Binary {
        /// Operator spelling.
        op: String,
        /// Left operand.
        left: ExprId,
        /// Right operand.
        right: ExprId,
    },
    /// Explicit type conversion.
    Cast {
        /// Target type.
        ty: Type,
        /// Input.
        value: ExprId,
    },
    /// Classical call.
    Call {
        /// Function name.
        name: Name,
        /// Arguments.
        args: Vec<ExprId>,
    },
    /// Measurement used as an initializer or assignment.
    Measure(ExprId),
    /// Indexed expression.
    Index {
        /// Indexed object.
        base: ExprId,
        /// Selection on that object.
        selection: Selection,
    },
    /// Simultaneous selections in one pair of brackets.
    MultiIndex {
        /// Indexed object.
        base: ExprId,
        /// One selection per specified dimension.
        selections: Vec<Selection>,
    },
    /// Invalid expression retained during recovery.
    Error,
}
