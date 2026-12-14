//! Standalone, filesystem-free OpenQASM 3.0 and 3.1 frontend.
//!
//! # Pipeline
//!
//! - **Lexing & parsing** ([`lex`], [`parse`], [`parse_with_options`]): keeps trivia and
//!   source spans, and returns partial syntax where error recovery is possible.
//! - **Include expansion & semantic analysis** ([`expand()`], [`analyze`],
//!   [`analyze_with_options`], [`analyze_with_id`]): expands includes via
//!   [`qasmkit_common::IncludeResolver`], resolves embedded `stdgates.inc`, and checks
//!   declarations, classical types, arrays, control flow, subroutines (`def`/`extern`),
//!   timing (`duration`/`stretch`/`delay`/`box`/`durationof`), calibration boundaries
//!   (`defcalgrammar`/`cal`/`defcal`), directives, and circuit semantics. It keeps
//!   calibration bodies as opaque text. Only
//!   [`FullAnalyzeOutput::verified`] certifies successful analysis.
//! - **Programmatic construction & canonical emission** ([`ProgramBuilder`],
//!   [`emit()`], [`emit_program_with_options`], [`emit_resolved`]): constructs and
//!   emits syntax-checked single-file OpenQASM 3 source under explicit byte/node budgets.
//! - **Checked IR conversion** ([`to_ir`], [`to_ir_with_options`], [`from_ir`],
//!   [`from_ir_with_options`]): lowers and lifts the executable circuit subset with
//!   definite initialization proofs (`Q3C002`), feedback condition rewrites,
//!   phase-preserving helpers, and sparse physical qubit bindings. Features not yet
//!   represented in IR (subroutines, loops, timing, calibrations, directives) are
//!   preserved in the frontend and rejected with `Q3C001` at IR lowering.
//!
//! # Implementation Limits
//!
//! - `float` and `complex[float[N]]` support IEEE 754 `32`-bit and `64`-bit precision
//!   (unsized `float` / `complex` default to `64`-bit).
//! - Compile-time `int` / `uint` evaluation supports bit widths up to `128` bits.
//! - Fixed-width `angle[N]` supports precision `1..=53` bits.
//! - Compile-time `const` bitstring literals support up to `128` bits.
//! - The deprecated `~=` assignment operator (removed in post-3.1 errata) is rejected
//!   with `Q3P008`.
//!
//! # Examples
//!
//! ```
//! use qasmkit_qasm3::{analyze, from_ir, to_ir};
//!
//! let result = analyze("bell.qasm", r#"
//! OPENQASM 3;
//! include "stdgates.inc";
//! qubit[2] q;
//! reset q;
//! h q[0];
//! cx q[0], q[1];
//! bit[2] c = measure q;
//! "#);
//! let verified = result.verified().expect("valid OpenQASM 3 circuit");
//! let ir = to_ir(verified).expect("circuit lowers to IR");
//! let lifted = from_ir(&ir).expect("IR lifts back to OpenQASM 3");
//! assert!(lifted.starts_with("OPENQASM 3.0;"));
//! ```
#![forbid(unsafe_code)]
#![warn(missing_docs)]

pub mod ast;
mod options;
pub use options::*;
pub mod lexer;
pub use lexer::{LexOutput, Token, TokenKind, lex, lex_with_options};
pub mod parser;
pub use ast::Program;
pub use parser::{ParseOutput, parse, parse_in_source, parse_include, parse_with_options};
pub mod expand;
pub mod stdlib;
pub use expand::{ExpansionOutput, expand, expand_with_id};
pub mod semantic;
pub use semantic::{
    FullAnalyzeOutput, ResolvedProgram, VerifiedProgram, analyze, analyze_with_id,
    analyze_with_options,
};
pub mod builder;
pub use builder::ProgramBuilder;
mod lower;
pub use lower::{LowerOptions, to_ir, to_ir_with_options};
mod lift;
pub use lift::{LiftInput, LiftOptions, from_ir, from_ir_with_options};
pub mod emit;
pub use emit::{
    EmitError, EmitOptions, emit, emit_program, emit_program_with_options, emit_resolved,
};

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
    Lower(qasmkit_common::Diagnostic),
}

impl CompileError {
    /// Returns diagnostics collected from the failing stage.
    pub fn diagnostics(&self) -> Vec<qasmkit_common::Diagnostic> {
        match self {
            Self::Analysis(output) => output.diagnostics.clone(),
            Self::Lower(diag) => vec![diag.clone()],
        }
    }
}

impl std::fmt::Display for CompileError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Analysis(output) => {
                write!(
                    f,
                    "OpenQASM 3 analysis failed ({} diagnostics)",
                    output.diagnostics.len()
                )
            }
            Self::Lower(diag) => write!(f, "OpenQASM 3 lowering failed: {}", diag.message),
        }
    }
}

impl std::error::Error for CompileError {}

/// Parses, expands, verifies, and lowers OpenQASM 3 source directly to [`qasmkit_ir::VerifiedIr`]
/// using default [`AnalyzeOptions`] and [`LowerOptions`].
///
/// Note that [`LowerOptions::default`] requires explicit qubit initialization (`reset`);
/// use [`compile_to_ir_with`] with [`LowerOptions::assume_zeroed`] when qubits start in `|0>`.
///
/// # Errors
///
/// Returns [`CompileError::Analysis`] if front-end verification fails, or
/// [`CompileError::Lower`] if IR lowering fails.
pub fn compile_to_ir(source: &str) -> Result<qasmkit_ir::VerifiedIr, CompileError> {
    compile_to_ir_with(
        "<input>",
        source,
        &qasmkit_common::NoopIncludeResolver,
        &AnalyzeOptions::default(),
        &LowerOptions::default(),
    )
}

/// Parses, expands, verifies, and lowers OpenQASM 3 source directly to [`qasmkit_ir::VerifiedIr`]
/// with explicit resolver, analysis options, and lowering options.
///
/// # Errors
///
/// Returns [`CompileError::Analysis`] if front-end verification fails, or
/// [`CompileError::Lower`] if IR lowering fails.
pub fn compile_to_ir_with(
    source_name: &str,
    source: &str,
    resolver: &dyn qasmkit_common::IncludeResolver,
    analyze_options: &AnalyzeOptions,
    lower_options: &LowerOptions,
) -> Result<qasmkit_ir::VerifiedIr, CompileError> {
    let analyzed = analyze_with_options(source_name, source, resolver, analyze_options);
    let Some(verified) = analyzed.verified() else {
        return Err(CompileError::Analysis(Box::new(analyzed)));
    };
    to_ir_with_options(verified, lower_options).map_err(CompileError::Lower)
}

/// Symmetric alias for [`from_ir`], exporting a [`qasmkit_ir::VerifiedIr`] directly to
/// canonical OpenQASM 3.0 source text.
///
/// # Errors
///
/// Returns the same diagnostics as [`from_ir`].
pub fn emit_ir(ir: &qasmkit_ir::VerifiedIr) -> Result<String, qasmkit_common::Diagnostic> {
    from_ir(ir)
}
