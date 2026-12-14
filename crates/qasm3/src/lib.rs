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
