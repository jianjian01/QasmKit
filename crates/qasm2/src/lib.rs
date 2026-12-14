//! OpenQASM 2 frontend for QasmKit.
//!
//! This crate provides a filesystem-independent OpenQASM 2.0
//! pipeline organized into composable stages:
//!
//! 1. **Lexing** ([`lex`], [`lex_with_options`], [`lex_in_source`]): scans source
//!    text into [`Token`]s, out-of-band `//` [`Comment`]s, and lexical diagnostics.
//! 2. **Parsing** ([`parse`], [`parse_with_options`], [`parse_include`]): builds
//!    an owned [`Program`] AST with error recovery and expression depth/node budgets.
//! 3. **Include expansion** ([`expand()`], [`stdlib`]): expands `include` directives
//!    using an injected [`IncludeResolver`] and embedded `qelib1.inc` presets
//!    ([`Qelib1::Spec`] or [`Qelib1::QiskitLegacy`]).
//! 4. **Semantic analysis** ([`analyze`], [`analyze_with_options`],
//!    [`analyze_with_root_id`], [`analyze_program`]):
//!    validates declarations, scopes, bounds, broadcasts, and constant angles,
//!    yielding a [`VerifiedProgram`] proof token on complete success.
//! 5. **Building & emission** ([`ProgramBuilder`], [`emit()`], [`emit_program`],
//!    [`emit_resolved`]): constructs synthetic circuits and emits canonical strict
//!    OpenQASM 2.0 source text.
//! 6. **IR conversion** ([`to_ir`], [`VerifiedProgram::to_ir`], [`from_ir`]):
//!    lower a verified program to verified IR or build an OpenQASM 2 AST from IR.
//!
//! ```
//! use qasmkit_qasm2::{analyze, emit, from_ir};
//! let parsed = analyze("reset.qasm", "OPENQASM 2.0; qreg q[1]; reset q;");
//! let ir = parsed.verified().unwrap().to_ir(&Default::default()).unwrap();
//! let output = from_ir(&ir, &Default::default()).unwrap();
//! let text = emit(&output.into_program()).unwrap();
//! assert!(analyze("out.qasm", &text).verified().is_some());
//! ```
//!
//! Most callers start with the one-shot [`analyze`] / [`analyze_with_options`]
//! entry points, or [`ProgramBuilder`] + [`emit()`] when generating circuits.
//!
//! # Examples
//!
//! Analyzing an OpenQASM 2 circuit and expanding register broadcasts:
//!
//! ```
//! use qasmkit_qasm2::{ExpandedOp, analyze};
//!
//! let src = r#"
//! OPENQASM 2.0;
//! include "qelib1.inc";
//! qreg q[2];
//! creg c[2];
//! h q[0];
//! cx q[0], q[1];
//! measure q -> c;
//! "#;
//!
//! let out = analyze("bell.qasm", src);
//! let verified = out.verified().expect("valid Bell circuit");
//!
//! assert_eq!(verified.total_qubits(), 2);
//! assert_eq!(verified.operations().len(), 3);
//!
//! let err = verified.collect_expanded(&verified.operations()[2], 1).unwrap_err();
//! assert_eq!((err.required, err.limit), (2, 1));
//! let measure_group = verified.collect_expanded(&verified.operations()[2], 16).unwrap();
//! assert_eq!(measure_group.ops.len(), 2);
//! assert!(matches!(measure_group.ops[0], ExpandedOp::Measure { .. }));
//! ```
//!
//! [`ResolvedProgram::collect_expanded`] limits one broadcast at a time.
//! For a barrier the limit counts flattened qubits. This step leaves user
//! gate bodies intact. The limit does not bound memory used by angle copies.
//!
//! Building a circuit programmatically and emitting strict OpenQASM 2.0:
//!
//! ```
//! use qasmkit_qasm2::{Argument, Expr, ProgramBuilder, emit};
//!
//! let mut b = ProgramBuilder::new();
//! b.include("qelib1.inc")
//!     .qreg("q", 2)
//!     .call("h", vec![], vec![Argument::indexed("q", 0)])
//!     .call(
//!         "rz",
//!         vec![Expr::div(Expr::pi_lit(), Expr::int(2))],
//!         vec![Argument::indexed("q", 0)],
//!     )
//!     .call("cx", vec![], vec![Argument::indexed("q", 0), Argument::indexed("q", 1)]);
//!
//! let text = emit(&b.build()).unwrap();
//! assert!(text.starts_with("OPENQASM 2.0;\n"));
//! assert!(text.contains("rz(pi / 2) q[0];"));
//! ```

#![warn(missing_docs)]

pub mod ast;
pub use qasmkit_common::bigint;
pub mod builder;
mod convert;
pub use convert::{
    ConversionLimitKind, FromIrError, FromIrOptions, FromIrOutput, PhaseLoss, StdlibRecognition,
    ToIrError, ToIrOptions, UGateConvention, from_ir, to_ir, to_ir_default,
};
pub mod diagnostic;
pub mod emit;
pub mod expand;
mod lexer;
pub mod options;
mod parser;
pub mod resolved;
mod semantic;
pub mod stdlib;
pub mod token;

pub use ast::{
    Argument, BinaryOp, CxGateOp, Expr, GateCallOp, GateDecl, GateOp, Ident, IfCondition,
    IncludeParseOutput, IntLiteral, MathFunc, OpaqueDecl, ParseOutput, Program, QOp, RealLiteral,
    Stmt, UGateOp, UnaryOp, VersionHeader,
};
pub use bigint::{ParseUnsignedIntError, UnsignedInt};
pub use builder::{GateBodyBuilder, ProgramBuilder};
pub use emit::EmitError;
pub use expand::{ExpandOutput, IncludeEdge};
pub use options::{
    AnalyzeOptions, CustomBuiltinEmit, CustomGateSig, EmitOptions, ExpandOptions, LineEnding,
    ParseOptions, SemanticOptions,
};
pub use resolved::{
    AnalyzeOutput, BarrierQubitIter, BarrierTargets, BarrierTargetsIter, BroadcastLimitExceeded,
    CRegId, CRegSymbol, Clbit, ClbitRef, Condition, ConstAngle, ExpandedGroup, ExpandedOp,
    ExpandedOpIter, FullAnalyzeOutput, FullAnalyzeParts, GateBarrierTargets,
    GateBarrierTargetsIter, GateExpr, GateId, GateKind, GateQubitId, GateSymbol, MaterializedGroup,
    ParamId, QRegId, QRegSymbol, Qubit, QubitRef, ResolvedConstExpr, ResolvedGateOp, ResolvedOp,
    ResolvedProgram, VerifiedProgram,
};
pub use stdlib::{
    QELIB1_QISKIT_LEGACY_ID, QELIB1_SPEC_ID, Qelib1, Qelib1Precedence, Qelib1Resolver,
    qelib1_canonical_id, qelib1_source,
};
pub use token::{Comment, LexOutput, Token, TokenKind};

use qasmkit_common::{IncludeResolver, NoopIncludeResolver, SourceId, SourceMap, Span};

/// Returns `true` if `word` is an OpenQASM 2 reserved keyword or built-in word
/// (for example, `"OPENQASM"`, `"qreg"`, `"U"`, `"CX"`, `"pi"`, `"exp"`).
///
/// Note that `"id"` is not a keyword in OpenQASM 2, while `"exp"` is.
///
/// # Examples
///
/// ```
/// assert!(qasmkit_qasm2::is_keyword("qreg"));
/// assert!(qasmkit_qasm2::is_keyword("exp"));
/// assert!(!qasmkit_qasm2::is_keyword("id"));
/// ```
pub fn is_keyword(word: &str) -> bool {
    TokenKind::keyword(word).is_some()
}

/// Returns `true` if `name` is a valid non-keyword OpenQASM 2 identifier
/// matching `[a-z][A-Za-z0-9_]*`.
///
/// # Examples
///
/// ```
/// assert!(qasmkit_qasm2::is_valid_ident("q0"));
/// assert!(qasmkit_qasm2::is_valid_ident("id"));
/// assert!(!qasmkit_qasm2::is_valid_ident("Q0"));
/// assert!(!qasmkit_qasm2::is_valid_ident("gate"));
/// ```
pub fn is_valid_ident(name: &str) -> bool {
    semantic::is_valid_ident(name)
}

/// Returns `true` if `raw` is a canonical OpenQASM 2 unsigned decimal integer
/// literal (`0 | [1-9][0-9]*`).
///
/// # Examples
///
/// ```
/// assert!(qasmkit_qasm2::is_valid_int_literal("0"));
/// assert!(qasmkit_qasm2::is_valid_int_literal("42"));
/// assert!(!qasmkit_qasm2::is_valid_int_literal("01"));
/// assert!(!qasmkit_qasm2::is_valid_int_literal("-1"));
/// ```
pub fn is_valid_int_literal(raw: &str) -> bool {
    parser::is_canonical_uint(raw)
}

/// Returns `true` if `raw` is a valid OpenQASM 2 real literal (either strict
/// form containing `.` or lenient exponent-without-decimal form such as `1e-5`).
///
/// Use [`is_strict_real_literal`] when strict arXiv:1707.03429 Appendix A
/// compliance (requiring a decimal point `.`) is needed.
///
/// # Examples
///
/// ```
/// assert!(qasmkit_qasm2::is_valid_real_literal("0.25"));
/// assert!(qasmkit_qasm2::is_valid_real_literal("1e-5"));
/// assert!(!qasmkit_qasm2::is_valid_real_literal("42"));
/// assert!(!qasmkit_qasm2::is_valid_real_literal("NaN"));
/// ```
pub fn is_valid_real_literal(raw: &str) -> bool {
    semantic::is_valid_real_literal(raw)
}

/// Returns `true` if `raw` is a strict OpenQASM 2 real literal containing a
/// decimal point `.`.
///
/// # Examples
///
/// ```
/// assert!(qasmkit_qasm2::is_strict_real_literal("0.25"));
/// assert!(qasmkit_qasm2::is_strict_real_literal(".5e2"));
/// assert!(!qasmkit_qasm2::is_strict_real_literal("1e-5"));
/// ```
pub fn is_strict_real_literal(raw: &str) -> bool {
    semantic::is_valid_real_literal(raw) && raw.contains('.')
}

/// Lexes `source` with the default (relaxed) options as [`SourceId::ROOT`].
pub fn lex(source: &str) -> LexOutput {
    lex_in_source(SourceId::ROOT, source, &ParseOptions::default())
}

/// Lexes `source` with `options` as [`SourceId::ROOT`].
pub fn lex_with_options(source: &str, options: &ParseOptions) -> LexOutput {
    lex_in_source(SourceId::ROOT, source, options)
}

/// Lexes `source` as [`SourceId::ROOT`], retaining the first `max_diagnostics`
/// errors. The diagnostic limit does not stop scanning. Exceeding
/// [`ParseOptions::max_tokens`] discards the scan and returns only EOF and Q2L010.
pub fn lex_limited(
    source: &str,
    options: &ParseOptions,
    max_diagnostics: std::num::NonZeroUsize,
) -> LexOutput {
    lexer::lex_with_limit(SourceId::ROOT, source, options, max_diagnostics.get())
}

/// Lexes `source` registered as `source_id`.
pub fn lex_in_source(source_id: SourceId, source: &str, options: &ParseOptions) -> LexOutput {
    lexer::lex(source_id, source, options)
}

/// Parses a main OpenQASM 2 program with default (relaxed) options as [`SourceId::ROOT`].
///
/// Even when the input contains syntax errors, parsing recovers and returns a
/// partial [`Program`] alongside all collected diagnostics and comments.
///
/// # Examples
///
/// ```
/// use qasmkit_qasm2::parse;
///
/// let out = parse("OPENQASM 2.0;\nqreg q[2]\nh q[0];");
/// assert!(out.has_errors());
/// assert_eq!(out.program.statements.len(), 2);
/// ```
pub fn parse(source: &str) -> ParseOutput {
    parse_in_source(SourceId::ROOT, source, &ParseOptions::default())
}

/// Parses a main OpenQASM 2 program with `options` as [`SourceId::ROOT`].
pub fn parse_with_options(source: &str, options: &ParseOptions) -> ParseOutput {
    parse_in_source(SourceId::ROOT, source, options)
}

/// Parses a main program as [`SourceId::ROOT`] and returns the original token
/// stream, including EOF, from the same scan. Lexical errors precede syntax
/// errors in the shared `max_diagnostics` budget. Recovery continues after
/// the diagnostic limit is reached. Exceeding [`ParseOptions::max_tokens`]
/// instead returns an empty program, EOF and Q2L010.
pub fn parse_with_tokens_limited(
    source: &str,
    options: &ParseOptions,
    max_diagnostics: std::num::NonZeroUsize,
) -> (ParseOutput, Vec<Token>) {
    let (parsed, tokens, _) =
        parser::parse_program(SourceId::ROOT, source, options, max_diagnostics.get());
    (parsed, tokens)
}

/// Parses a main OpenQASM 2 program registered as `source_id`.
pub fn parse_in_source(source_id: SourceId, source: &str, options: &ParseOptions) -> ParseOutput {
    parser::parse_program(source_id, source, options, usize::MAX).0
}

/// Parses an included OpenQASM 2 file (`statement*`) with default (relaxed) options
/// as [`SourceId::ROOT`].
pub fn parse_include(source: &str) -> IncludeParseOutput {
    parse_include_in_source(SourceId::ROOT, source, &ParseOptions::default())
}

/// Parses an included OpenQASM 2 file (`statement*`) with `options` as [`SourceId::ROOT`].
pub fn parse_include_with_options(source: &str, options: &ParseOptions) -> IncludeParseOutput {
    parse_include_in_source(SourceId::ROOT, source, options)
}

/// Parses an included OpenQASM 2 file (`statement*`) registered as `source_id`.
pub fn parse_include_in_source(
    source_id: SourceId,
    source: &str,
    options: &ParseOptions,
) -> IncludeParseOutput {
    parser::parse_include(source_id, source, options)
}

/// Expands `include` directives starting from a parsed `program`.
///
/// `root_id` is the stable canonical identity of the root source file. Callers
/// should ensure `program.span.source` corresponds to that entry in `sources`
/// (if it is synthetic or unregistered, diagnostics fall back to displaying
/// `root_id`). The returned `comments` and `diagnostics` contain only entries
/// produced by included files.
///
/// Included files are registered into `sources` as they are encountered so
/// diagnostics in [`ExpandOutput::diagnostics`] remain renderable even when
/// expansion later stops on a budget error (`Q2I004`); `sources` is not rolled
/// back on failure, so retrying with the same `SourceMap` appends fresh entries.
/// When `deduplicate_includes` is `false` and `max_included_files` is already
/// exhausted, expansion fails fast with `Q2I004` before calling `resolver` (and
/// therefore before canonical-id cycle detection).
pub fn expand(
    root_id: &str,
    program: &Program,
    sources: &mut SourceMap,
    resolver: &dyn IncludeResolver,
    parse_options: &ParseOptions,
    expand_options: &ExpandOptions,
) -> ExpandOutput {
    expand::expand(
        root_id,
        program,
        sources,
        expand::Resolver {
            user: resolver,
            variant: Qelib1::None,
            precedence: Qelib1Precedence::UserFirst,
        },
        parse_options,
        expand_options,
    )
    .0
}

/// Runs semantic analysis on an already-expanded (or include-free) program.
///
/// This stage only sees `version` and `statements`. When invoked after manual
/// [`parse`] or [`expand()`] calls, callers must also verify `has_errors()` on
/// those earlier outputs before trusting [`AnalyzeOutput::verified`] (or use
/// [`analyze`] / [`analyze_with_options`], which enforce all four stages).
///
/// If a caller-supplied AST contains `Error` nodes, indexed gate-body operands,
/// or malformed raw versions/identifiers/literals without triggering a semantic
/// error code, [`AnalyzeOutput::verified`] returns `None` and
/// [`AnalyzeOutput::into_verified`] may return `Err(vec![])`. Expression checking
/// recurses with the depth of `Expr`; callers building ASTs outside the parser
/// are responsible for bounding expression tree depth.
pub fn analyze_program(
    version: Option<&VersionHeader>,
    statements: &[Stmt],
    options: &SemanticOptions,
) -> AnalyzeOutput {
    semantic::analyze_program(
        version,
        statements,
        options,
        &expand::EmbeddedSources::default(),
        usize::MAX,
    )
}

/// Parses, expands (with embedded [`Qelib1::Spec`] and no external resolver),
/// and semantically analyzes `source` under [`AnalyzeOptions::default`] (relaxed).
///
/// `source_name` serves as both the root canonical identity and initial display name.
pub fn analyze(source_name: &str, source: &str) -> FullAnalyzeOutput {
    analyze_with_options(
        source_name,
        source,
        &NoopIncludeResolver,
        &AnalyzeOptions::default(),
    )
}

/// Convenience wrapper around [`analyze`] using `"<input>"` as the source name.
pub fn analyze_str(source: &str) -> FullAnalyzeOutput {
    analyze("<input>", source)
}

/// Error returned by [`compile_to_ir`] and [`compile_to_ir_with`].
#[derive(Debug)]
#[non_exhaustive]
pub enum CompileError {
    /// Front-end lexing, parsing, include expansion, or semantic analysis failed.
    Analysis(Box<FullAnalyzeOutput>),
    /// Lowering the verified program into IR failed.
    Lower(ToIrError),
}

impl CompileError {
    /// Returns diagnostics collected from the failing stage.
    pub fn diagnostics(&self) -> Vec<qasmkit_common::Diagnostic> {
        match self {
            Self::Analysis(output) => output.diagnostics().to_vec(),
            Self::Lower(err) => err.to_diagnostics(),
        }
    }
}

impl std::fmt::Display for CompileError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Analysis(output) => {
                write!(
                    f,
                    "OpenQASM 2 analysis failed ({} diagnostics)",
                    output.diagnostics().len()
                )
            }
            Self::Lower(err) => err.fmt(f),
        }
    }
}

impl std::error::Error for CompileError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Analysis(_) => None,
            Self::Lower(err) => Some(err),
        }
    }
}

/// Parses, expands, verifies, and lowers OpenQASM 2 source directly to [`qasmkit_ir::VerifiedIr`]
/// using default [`AnalyzeOptions`] and [`ToIrOptions`].
///
/// # Errors
///
/// Returns [`CompileError::Analysis`] if front-end verification fails, or
/// [`CompileError::Lower`] if IR lowering or verification fails.
pub fn compile_to_ir(source: &str) -> Result<qasmkit_ir::VerifiedIr, CompileError> {
    compile_to_ir_with(
        "<input>",
        source,
        &NoopIncludeResolver,
        &AnalyzeOptions::default(),
        &ToIrOptions::default(),
    )
}

/// Parses, expands, verifies, and lowers OpenQASM 2 source directly to [`qasmkit_ir::VerifiedIr`]
/// with explicit resolver, analysis options, and lowering options.
///
/// # Errors
///
/// Returns [`CompileError::Analysis`] if front-end verification fails, or
/// [`CompileError::Lower`] if IR lowering or verification fails.
pub fn compile_to_ir_with(
    source_name: &str,
    source: &str,
    resolver: &dyn IncludeResolver,
    analyze_options: &AnalyzeOptions,
    to_ir_options: &ToIrOptions,
) -> Result<qasmkit_ir::VerifiedIr, CompileError> {
    let analyzed = analyze_with_options(source_name, source, resolver, analyze_options);
    let Some(verified) = analyzed.verified() else {
        return Err(CompileError::Analysis(Box::new(analyzed)));
    };
    to_ir(verified, to_ir_options).map_err(CompileError::Lower)
}

/// Error returned by [`emit_ir`] and [`emit_ir_with`].
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum EmitIrError {
    /// Lifting IR to an OpenQASM 2 AST failed.
    FromIr(FromIrError),
    /// Emitting the lifted OpenQASM 2 AST to source text failed.
    Emit(EmitError),
}

impl std::fmt::Display for EmitIrError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::FromIr(err) => err.fmt(f),
            Self::Emit(err) => err.fmt(f),
        }
    }
}

impl std::error::Error for EmitIrError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::FromIr(err) => Some(err),
            Self::Emit(err) => Some(err),
        }
    }
}

/// Lifts a [`qasmkit_ir::VerifiedIr`] directly to canonical strict OpenQASM 2.0 source text
/// using default [`FromIrOptions`] and [`EmitOptions`].
///
/// # Errors
///
/// Returns [`EmitIrError::FromIr`] if lifting fails or [`EmitIrError::Emit`] if
/// source emission fails.
pub fn emit_ir(ir: &qasmkit_ir::VerifiedIr) -> Result<String, EmitIrError> {
    emit_ir_with(ir, &FromIrOptions::default(), &EmitOptions::default())
}

/// Lifts a [`qasmkit_ir::VerifiedIr`] directly to canonical strict OpenQASM 2.0 source text
/// with explicit lifting and emission options.
///
/// # Errors
///
/// Returns [`EmitIrError::FromIr`] if lifting fails or [`EmitIrError::Emit`] if
/// source emission fails.
pub fn emit_ir_with(
    ir: &qasmkit_ir::VerifiedIr,
    from_ir_options: &FromIrOptions,
    emit_options: &EmitOptions,
) -> Result<String, EmitIrError> {
    let lifted = from_ir(ir, from_ir_options).map_err(EmitIrError::FromIr)?;
    emit_program(&lifted.into_program(), emit_options).map_err(EmitIrError::Emit)
}

/// Parses, expands, and semantically analyzes `source` using `resolver` and `options`.
///
/// `source_name` serves as both the root canonical identity and initial display name.
/// Pass it in the canonical form produced by `resolver` (for example `"main.qasm"` rather
/// than `"./main.qasm"` when using `MemoryIncludeResolver`) so direct cycles back to the
/// root file are detected on the first hop.
///
/// # Examples
///
/// ```
/// use qasmkit_common::MemoryIncludeResolver;
/// use qasmkit_qasm2::{AnalyzeOptions, Qelib1, analyze_with_options};
///
/// let mut resolver = MemoryIncludeResolver::new();
/// resolver.insert("my.inc", "gate my_bell a, b { h a; cx a, b; }");
///
/// let src = r#"
/// OPENQASM 2.0;
/// include "qelib1.inc";
/// include "my.inc";
/// qreg q[2];
/// my_bell q[0], q[1];
/// "#;
///
/// let opts = AnalyzeOptions::strict().with_qelib1(Qelib1::QiskitLegacy);
/// let out = analyze_with_options("main.qasm", src, &resolver, &opts);
/// assert!(out.verified().is_some());
/// ```
pub fn analyze_with_options(
    source_name: &str,
    source: &str,
    resolver: &dyn IncludeResolver,
    options: &AnalyzeOptions,
) -> FullAnalyzeOutput {
    analyze_with_root_id(source_name, source_name, source, resolver, options)
}

/// Parses, expands, and semantically analyzes `source` using distinct canonical
/// identity `root_id` and human-facing `display_name`.
///
/// This shares the exact analysis pipeline with [`analyze_with_options`],
/// including embedded `qelib1.inc` provenance tracking for
/// [`StdlibRecognition::VerifiedQelib1`], while allowing hosts (such as CLIs or
/// language servers) to keep user-facing paths or `"<stdin>"` in diagnostics
/// without losing canonical `include` cycle detection on the root file.
///
/// Passing an empty `root_id` (`""`) treats the root buffer as unnamed: it is
/// excluded from root-cycle identity tracking while `display_name` is still
/// stored in the returned [`SourceMap`].
///
/// # Examples
///
/// ```
/// use qasmkit_common::{MemoryIncludeResolver, ResolvedInclude};
/// use qasmkit_qasm2::{AnalyzeOptions, analyze_with_root_id};
///
/// let root_src = "OPENQASM 2.0;\ninclude \"helper.inc\";\n";
/// let mut resolver = MemoryIncludeResolver::new();
/// resolver.insert_resolved(
///     "/workspace/main.qasm",
///     ResolvedInclude::new("/workspace/main.qasm", "main.qasm", root_src),
/// );
/// resolver.insert_resolved(
///     "/workspace/helper.inc",
///     ResolvedInclude::new("/workspace/helper.inc", "helper.inc", "include \"main.qasm\";"),
/// );
///
/// let out = analyze_with_root_id(
///     "/workspace/main.qasm",
///     "main.qasm",
///     root_src,
///     &resolver,
///     &AnalyzeOptions::strict(),
/// );
/// assert!(out.diagnostics().iter().any(|d| d.code.as_deref() == Some("Q2I002")));
/// assert_eq!(out.sources().get(out.root()).map(|f| f.name()), Some("main.qasm"));
/// ```
pub fn analyze_with_root_id(
    root_id: &str,
    display_name: &str,
    source: &str,
    resolver: &dyn IncludeResolver,
    options: &AnalyzeOptions,
) -> FullAnalyzeOutput {
    analyze_with_root_id_limited(
        root_id,
        display_name,
        source,
        resolver,
        options,
        std::num::NonZeroUsize::MAX,
    )
}

/// Like [`analyze_with_root_id`], with independent diagnostic budgets for
/// root lexing and parsing together, include expansion, and semantic analysis.
/// Expansion also respects [`ExpandOptions::max_diagnostics`]. Recovery continues
/// after each budget fills, retaining the first error even after earlier warnings.
pub fn analyze_with_root_id_limited(
    root_id: &str,
    display_name: &str,
    source: &str,
    resolver: &dyn IncludeResolver,
    options: &AnalyzeOptions,
    max_diagnostics: std::num::NonZeroUsize,
) -> FullAnalyzeOutput {
    let limit = max_diagnostics.get();
    let mut sources = SourceMap::new();
    let root = match sources.add_file(display_name, source) {
        Ok(id) => id,
        Err(err) => {
            let d = lexer::source_too_large_error(&err, Span::new(SourceId::SYNTHETIC, 0, 0));
            return FullAnalyzeOutput::new(
                sources,
                SourceId::SYNTHETIC,
                Vec::new(),
                Vec::new(),
                vec![d],
                ResolvedProgram::empty(),
                false,
            );
        }
    };

    let (parsed, _, remaining) = parser::parse_program(root, source, &options.parse, limit);
    let has_include = parsed
        .program
        .statements
        .iter()
        .any(|stmt| matches!(stmt, ast::Stmt::Include { .. }));

    let (comments, include_edges, diagnostics, resolved, semantic_complete) = if !has_include {
        // Fast path: no `include` directives, so avoid cloning all root AST statements.
        let embedded = expand::EmbeddedSources::default();
        let analyzed = semantic::analyze_program(
            parsed.program.version.as_ref(),
            &parsed.program.statements,
            &options.semantic,
            &embedded,
            limit,
        );
        let (program_result, sem_diags) = analyzed.into_parts();
        let (resolved, semantic_complete) = match program_result {
            Ok(verified) => (verified.into_resolved(), true),
            Err(partial) => (partial, false),
        };
        let mut diagnostics = parsed.diagnostics;
        diagnostics.extend(sem_diags);
        (
            parsed.comments,
            Vec::new(),
            diagnostics,
            resolved,
            semantic_complete,
        )
    } else {
        let (expanded, embedded) = expand::expand(
            root_id,
            &parsed.program,
            &mut sources,
            expand::Resolver {
                user: resolver,
                variant: options.qelib1,
                precedence: options.qelib1_precedence,
            },
            &options.parse.with_max_tokens(remaining),
            &options
                .expand
                .with_max_diagnostics(options.expand.max_diagnostics.min(limit)),
        );

        let analyzed = semantic::analyze_program(
            expanded.version.as_ref(),
            &expanded.statements,
            &options.semantic,
            &embedded,
            limit,
        );
        let (program_result, sem_diags) = analyzed.into_parts();
        let (resolved, semantic_complete) = match program_result {
            Ok(verified) => (verified.into_resolved(), true),
            Err(partial) => (partial, false),
        };

        let mut comments = parsed.comments;
        comments.extend(expanded.comments);
        let mut diagnostics = parsed.diagnostics;
        diagnostics.extend(expanded.diagnostics);
        diagnostics.extend(sem_diags);
        (
            comments,
            expanded.include_edges,
            diagnostics,
            resolved,
            semantic_complete,
        )
    };

    FullAnalyzeOutput::new(
        sources,
        root,
        comments,
        include_edges,
        diagnostics,
        resolved,
        semantic_complete,
    )
}

/// Emits `program` as canonical strict OpenQASM 2.0 using [`EmitOptions::default`].
///
/// Callers passing the result of [`parse`] or [`parse_with_options`] should check
/// `!output.has_errors()` first so error-recovered statements are not silently
/// exported as clean source. Use [`emit_resolved`] with a one-shot
/// [`VerifiedProgram`] when end-to-end validity is required.
pub fn emit(program: &Program) -> Result<String, EmitError> {
    emit::emit(program)
}

/// Emits `program` as canonical strict OpenQASM 2.0 with the supplied `options`.
///
/// Callers passing the result of [`parse`] or [`parse_with_options`] should check
/// `!output.has_errors()` first; see [`emit::emit_program`] for version-header
/// and normalization details.
///
/// # Examples
///
/// ```
/// use qasmkit_qasm2::{EmitOptions, LineEnding, emit_program, parse};
///
/// let parsed = parse("qreg q[1]; U(+1e-3, 0, 0,) q[0];");
/// assert!(!parsed.has_errors());
///
/// let opts = EmitOptions::new().with_line_ending(LineEnding::CrLf);
/// let strict = emit_program(&parsed.program, &opts).unwrap();
/// assert_eq!(strict, "OPENQASM 2.0;\r\nqreg q[1];\r\nU(1.0e-3, 0, 0) q[0];\r\n");
/// ```
pub fn emit_program(program: &Program, options: &EmitOptions) -> Result<String, EmitError> {
    emit::emit_program(program, options)
}

/// Emits a semantically verified program as canonical strict OpenQASM 2.0 with `options`.
///
/// Honors [`EmitOptions::custom_builtins`] and [`EmitOptions::max_output_bytes`];
/// see [`emit::emit_resolved`] for ordering, custom built-in rejection semantics,
/// and the [`SemanticOptions`] fields that must match when re-analyzing output.
///
/// # Examples
///
/// ```
/// use qasmkit_qasm2::{EmitOptions, analyze, emit_resolved};
///
/// let messy = "include 'qelib1.inc'; qreg q[1]; rx(+1e-5,) q[0],;";
/// let out = analyze("messy.qasm", messy);
/// let verified = out.verified().expect("valid under relaxed analysis");
/// let strict = emit_resolved(verified, &EmitOptions::default()).unwrap();
/// assert!(strict.starts_with("OPENQASM 2.0;\n"));
/// assert!(strict.contains("rx(1.0e-5) q[0];"));
/// ```
pub fn emit_resolved(
    program: &VerifiedProgram,
    options: &EmitOptions,
) -> Result<String, EmitError> {
    emit::emit_resolved(program, options)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lex_entries_agree() {
        let src = "x 1e3;";
        assert_eq!(lex(src), lex_with_options(src, &ParseOptions::relaxed()));
        assert!(!lex(src).has_errors());
        assert!(lex_with_options(src, &ParseOptions::strict()).has_errors());
        let id = SourceId::new(9);
        let out = lex_in_source(id, src, &ParseOptions::default());
        assert_eq!(out.tokens[0].span.source, id);
    }

    #[test]
    fn token_budget_rejects_before_parsing_and_counts_comments() {
        let options = ParseOptions::relaxed().with_max_tokens(2);
        let limit = std::num::NonZeroUsize::MIN;
        assert_eq!(lex(";//x\n  "), lex_limited(";//x\n  ", &options, limit));
        for src in [";; ;", "//x\n//y\n;", "/*x*/; λ", "@ ; ;"] {
            let lexed = lex_limited(src, &options, limit);
            let (parsed, tokens) = parse_with_tokens_limited(src, &options, limit);
            assert_eq!(tokens, lexed.tokens);
            assert_eq!(tokens.len(), 1);
            assert_eq!(tokens[0].kind, TokenKind::Eof);
            assert!(lexed.comments.is_empty());
            assert!(parsed.program.statements.is_empty());
            assert_eq!(parsed.diagnostics, lexed.diagnostics);
            assert_eq!(parsed.diagnostics.len(), 1);
            let d = &parsed.diagnostics[0];
            assert_eq!(d.code.as_deref(), Some(diagnostic::Q2L010));
            assert_eq!(
                d.primary_span().unwrap().start as usize,
                src.char_indices().next_back().unwrap().0
            );
        }
    }

    #[test]
    fn analysis_shares_token_budget_across_root_and_includes() {
        let mut files = qasmkit_common::MemoryIncludeResolver::new();
        files.insert("a", "//first\n");
        files.insert("b", "qreg q[1];");
        let src = r#"include "a"; include "b";"#;
        let mut options = AnalyzeOptions::default();
        options.parse.max_tokens = 13;
        assert!(
            analyze_with_options("root", src, &files, &options)
                .verified()
                .is_some()
        );
        options.parse.max_tokens = 12;
        let out = analyze_with_options("root", src, &files, &options);
        assert!(out.verified().is_none());
        assert!(out.partial_program().qregs().is_empty());
        let d = &out.diagnostics()[0];
        assert_eq!(d.code.as_deref(), Some(diagnostic::Q2L010));
        let span = d.primary_span().unwrap();
        assert_eq!(out.sources().get(span.source).unwrap().name(), "b");
        assert_eq!(span.start, 9);
    }

    #[test]
    fn limited_entries_preserve_tokens_comments_and_recovery() {
        let options = ParseOptions::strict();
        let limit = std::num::NonZeroUsize::MIN;
        for source in [
            "OPENQASM 2.0; // valid\nqreg q[1];",
            "OPENQASM 2.0; @ @ // invalid\nqreg q[1];",
            "OPENQASM 2.0; qreg a[1] qreg b[1] qreg q[1];",
        ] {
            let mut lexed = lex_with_options(source, &options);
            let mut parsed = parse_with_options(source, &options);
            lexed.diagnostics.truncate(1);
            parsed.diagnostics.truncate(1);
            assert_eq!(lex_limited(source, &options, limit), lexed);
            let (out, tokens) = parse_with_tokens_limited(source, &options, limit);
            assert_eq!(tokens, lexed.tokens);
            assert_eq!(out, parsed);
            assert!(!out.program.statements.is_empty());
            if let Some(offset) = source.find('@') {
                assert_eq!(out.diagnostics[0].labels[0].span.start as usize, offset);
            }
        }
    }

    #[test]
    fn parse_entries_agree() {
        let src = "qreg q[1];";
        assert_eq!(
            parse(src),
            parse_with_options(src, &ParseOptions::relaxed())
        );
        assert!(!parse(src).has_errors());
        assert!(parse_with_options(src, &ParseOptions::strict()).has_errors());
        assert_eq!(
            parse_include(src),
            parse_include_with_options(src, &ParseOptions::relaxed())
        );
        assert!(!parse_include_with_options(src, &ParseOptions::strict()).has_errors());
        let id = SourceId::new(7);
        let main_out = parse_in_source(id, src, &ParseOptions::default());
        assert_eq!(main_out.program.span.source, id);
        let inc_out = parse_include_in_source(id, src, &ParseOptions::default());
        assert_eq!(inc_out.statements[0].span().source, id);
    }

    #[test]
    fn public_lexical_validation_helpers() {
        assert!(is_keyword("OPENQASM"));
        assert!(is_keyword("exp"));
        assert!(is_keyword("U"));
        assert!(!is_keyword("id"));
        assert!(!is_keyword("q0"));

        assert!(is_valid_ident("id"));
        assert!(is_valid_ident("q_0"));
        assert!(!is_valid_ident(""));
        assert!(!is_valid_ident("Q0"));
        assert!(!is_valid_ident("_q"));
        assert!(!is_valid_ident("exp"));

        assert!(is_valid_int_literal("0"));
        assert!(is_valid_int_literal("123456789012345678901234567890"));
        assert!(!is_valid_int_literal(""));
        assert!(!is_valid_int_literal("00"));
        assert!(!is_valid_int_literal("01"));
        assert!(!is_valid_int_literal("-1"));

        assert!(is_valid_real_literal("0."));
        assert!(is_valid_real_literal(".5"));
        assert!(is_valid_real_literal("1e-5"));
        assert!(is_strict_real_literal("0."));
        assert!(is_strict_real_literal(".5e2"));
        assert!(!is_strict_real_literal("1e-5"));
        assert!(!is_valid_real_literal("42"));
        assert!(!is_valid_real_literal("NaN"));
    }

    #[test]
    fn limited_analysis_recovers_and_budgets_each_stage() {
        let source = r#"OPENQASM 2.0; @ @ include "a"; include "b"; reset x; reset y; qreg q[1];"#;
        let out = analyze_with_root_id_limited(
            "main",
            "main",
            source,
            &NoopIncludeResolver,
            &AnalyzeOptions::default(),
            std::num::NonZeroUsize::MIN,
        );
        assert_eq!(out.diagnostics().len(), 3, "{}", out.render_diagnostics());
        for (diagnostic, prefix) in out.diagnostics().iter().zip(["Q2L", "Q2I", "Q2S"]) {
            assert!(diagnostic.code.as_deref().unwrap().starts_with(prefix));
        }
        assert_eq!(
            out.diagnostics()[0].labels[0].span.start as usize,
            source.find('@').unwrap()
        );
        assert_eq!(out.partial_program().qregs().len(), 1);
        assert!(out.verified().is_none());
    }

    #[test]
    fn limited_analysis_preserves_errors_after_warnings() {
        let run = |source: &str| {
            analyze_with_root_id_limited(
                "main",
                "main",
                source,
                &NoopIncludeResolver,
                &AnalyzeOptions::default(),
                std::num::NonZeroUsize::MIN,
            )
        };
        let warnings = "qreg q[1]; barrier q,q; barrier q,q;";
        let out = run(warnings);
        assert_eq!(out.diagnostics().len(), 1);
        assert!(out.verified().is_some());
        let out = run(&format!("{warnings} reset x; reset y;"));
        assert_eq!(out.diagnostics().len(), 1);
        assert!(out.has_errors());
        assert!(out.verified().is_none());
        let out = run("qreg ; qreg ; qreg q[1];");
        assert_eq!(out.diagnostics().len(), 1);
        assert!(out.verified().is_none());
        assert_eq!(out.partial_program().qregs().len(), 1);
    }

    #[test]
    fn analyze_with_root_id_separates_display_name_cycle_identity_and_stdlib_trust() {
        use qasmkit_common::{MemoryIncludeResolver, ResolvedInclude};

        // 1. Cycle detection uses `root_id` while rendered diagnostics use `display_name`.
        let root_src = "OPENQASM 2.0;\ninclude \"helper.inc\";\n";
        let mut resolver = MemoryIncludeResolver::new();
        resolver.insert_resolved(
            "/canonical/dir/helper.inc",
            ResolvedInclude::new(
                "/canonical/dir/helper.inc",
                "helper.inc",
                "include \"main.qasm\";",
            ),
        );
        resolver.insert_resolved(
            "/canonical/dir/main.qasm",
            ResolvedInclude::new("/canonical/dir/main.qasm", "main.qasm", root_src),
        );

        let cyclic = analyze_with_root_id(
            "/canonical/dir/main.qasm",
            "relative/main.qasm",
            root_src,
            &resolver,
            &AnalyzeOptions::strict(),
        );
        assert!(cyclic.verified().is_none());
        assert_eq!(
            cyclic.sources().get(cyclic.root()).map(|f| f.name()),
            Some("relative/main.qasm")
        );
        assert!(
            cyclic
                .diagnostics()
                .iter()
                .any(|d| d.code.as_deref() == Some(diagnostic::Q2I002)),
            "expected Q2I002, got {:?}",
            cyclic.diagnostics()
        );
        let rendered = cyclic.render_diagnostics();
        assert!(rendered.contains("relative/main.qasm"), "{rendered}");

        // 2. Empty `root_id` (e.g. `<stdin>`) preserves display name and trusted embedded qelib1.
        let bell = "\
OPENQASM 2.0;
include \"qelib1.inc\";
qreg q[2];
h q[0];
cx q[0], q[1];
";
        let out = analyze_with_root_id(
            "",
            "<stdin>",
            bell,
            &NoopIncludeResolver,
            &AnalyzeOptions::strict(),
        );
        assert_eq!(
            out.sources().get(out.root()).map(|f| f.name()),
            Some("<stdin>")
        );
        let verified = out.verified().expect("valid bell circuit");
        let to_ir_opts = ToIrOptions {
            recognize_stdlib: StdlibRecognition::VerifiedQelib1,
            ..ToIrOptions::default()
        };
        let ir = verified.to_ir(&to_ir_opts).expect("verified IR");
        let stats = qasmkit_ir::analyze_stats(&ir, &Default::default()).expect("stats");
        assert!(
            stats
                .standard_gate_counts
                .contains(&(qasmkit_ir::StandardGate::H, 1))
        );
        assert!(
            stats
                .standard_gate_counts
                .contains(&(qasmkit_ir::StandardGate::Cx, 1))
        );
        assert!(stats.user_gate_counts.is_empty());
    }
}
