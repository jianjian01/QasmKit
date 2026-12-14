//! Stable diagnostic codes of the OpenQASM 2 frontend and construction helpers.
//!
//! Codes follow `Q2<stage><number>` and are never changed or reused once
//! published. Stages: `L` lexing, `P` parsing, `I` include expansion,
//! `S` semantic analysis.

use qasmkit_common::{Diagnostic, DiagnosticPolicy, Severity, Span};

/// Identifier starts with an invalid character (uppercase letter or `_`).
pub const Q2L001: &str = "Q2L001";
/// Integer literal has an illegal leading zero.
pub const Q2L002: &str = "Q2L002";
/// Scientific notation without a decimal point (`allow_exponent_without_decimal`).
pub const Q2L003: &str = "Q2L003";
/// Exponent of a real literal lacks digits.
pub const Q2L004: &str = "Q2L004";
/// Single-quoted string literal (`allow_single_quoted_include`).
pub const Q2L005: &str = "Q2L005";
/// Unterminated string literal.
pub const Q2L006: &str = "Q2L006";
/// Unsupported block comment `/* ... */`.
pub const Q2L007: &str = "Q2L007";
/// Unrecognized character or unsupported OpenQASM 3 numeric format.
pub const Q2L008: &str = "Q2L008";
/// Source size exceeds `u32::MAX` bytes.
pub const Q2L009: &str = "Q2L009";
/// Lexical item budget exceeded.
pub const Q2L010: &str = "Q2L010";

/// Missing `OPENQASM 2.0;` version header (`allow_missing_version`).
pub const Q2P001: &str = "Q2P001";
/// Integer version number (`allow_integer_version`).
pub const Q2P002: &str = "Q2P002";
/// Unsupported or malformed OpenQASM version number (expected `2.0`).
pub const Q2P003: &str = "Q2P003";
/// Duplicate `OPENQASM` version header or version header in an included file.
pub const Q2P004: &str = "Q2P004";
/// Empty main program (`allow_empty_program`).
pub const Q2P005: &str = "Q2P005";
/// Redundant empty statement `;` (`allow_empty_statements`).
pub const Q2P006: &str = "Q2P006";
/// Trailing comma in a parameter, argument or qubit list (`allow_trailing_commas`).
pub const Q2P007: &str = "Q2P007";
/// `barrier;` without arguments (`allow_empty_barrier`).
pub const Q2P008: &str = "Q2P008";
/// Syntax mismatch (unexpected token, missing delimiter or `CX` parameter list).
pub const Q2P009: &str = "Q2P009";
/// Indexed qubit argument inside a `gate` body.
pub const Q2P010: &str = "Q2P010";
/// Disallowed statement (`measure`, `reset`, `if` or declaration) inside a `gate` body.
pub const Q2P011: &str = "Q2P011";
/// Invalid `if` condition or body.
pub const Q2P012: &str = "Q2P012";
/// Exponentiation operator written as `**` instead of `^`.
pub const Q2P013: &str = "Q2P013";
/// Expression depth or node count exceeds the configured limit.
pub const Q2P014: &str = "Q2P014";
/// Prefix unary plus `+` in an expression (`allow_unary_plus`).
pub const Q2P015: &str = "Q2P015";

/// `IncludeResolver` failed to resolve a target file, or the path is empty or contains NUL.
pub const Q2I001: &str = "Q2I001";
/// Cyclic `include` detected by canonical [`qasmkit_common::ResolvedInclude::id`].
pub const Q2I002: &str = "Q2I002";
/// `include` nesting depth exceeds [`crate::ExpandOptions::max_depth`].
pub const Q2I003: &str = "Q2I003";
/// `include` directive, resolved byte, expanded file or statement budget exceeded.
pub const Q2I004: &str = "Q2I004";

/// One canonical include id resolved to different origins or contents.
pub const Q2I005: &str = "Q2I005";

/// Invalid or duplicate entry in [`crate::SemanticOptions::custom_gates`].
pub const Q2S001: &str = "Q2S001";
/// Duplicate top-level declaration in the global namespace.
pub const Q2S002: &str = "Q2S002";
/// Reference to an undeclared identifier.
pub const Q2S003: &str = "Q2S003";
/// Symbol kind mismatch (for example, passing a classical register as a qubit).
pub const Q2S004: &str = "Q2S004";
/// Register length overflows `usize`.
pub const Q2S005: &str = "Q2S005";
/// Zero-length register (`allow_zero_length_register`).
pub const Q2S006: &str = "Q2S006";
/// Register bit index is out of bounds or overflows `usize`.
pub const Q2S007: &str = "Q2S007";
/// Duplicate parameter name in a `gate` or `opaque` header.
pub const Q2S008: &str = "Q2S008";
/// Gate parameter shadows a previously declared global gate (`allow_gate_param_shadowing`).
pub const Q2S009: &str = "Q2S009";
/// Recursive invocation of the gate currently being declared.
pub const Q2S010: &str = "Q2S010";
/// Gate call classical parameter count mismatch.
pub const Q2S011: &str = "Q2S011";
/// Gate call qubit argument count mismatch.
pub const Q2S012: &str = "Q2S012";
/// Broadcasted quantum registers in a gate call have differing lengths.
pub const Q2S013: &str = "Q2S013";
/// Duplicate or overlapping qubits in a single gate call.
pub const Q2S014: &str = "Q2S014";
/// Incompatible operand shapes or mismatched register lengths in `measure`.
pub const Q2S015: &str = "Q2S015";
/// Duplicate or overlapping qubits in a `barrier` (`duplicate_barrier_qubit`).
pub const Q2S016: &str = "Q2S016";
/// Identifier referenced inside a top-level constant angle expression.
pub const Q2S017: &str = "Q2S017";
/// `if` equality constant exceeds the classical register's representable range (`impossible_if_condition`).
pub const Q2S018: &str = "Q2S018";
/// Top-level constant angle expression evaluates to a non-finite value (`non_finite_expr`).
pub const Q2S019: &str = "Q2S019";
/// Unexpanded `include` statement encountered by [`crate::analyze_program`].
pub const Q2S020: &str = "Q2S020";
/// Condition width checks exceeded the shared work limit.
pub const Q2S021: &str = "Q2S021";

/// Builds a diagnostic with the given severity, code, and unlabeled primary span.
pub(crate) fn with_severity(
    severity: Severity,
    code: &str,
    message: impl Into<String>,
    span: Span,
) -> Diagnostic {
    Diagnostic::new(severity, message)
        .with_code(code)
        .with_primary_label(span, "")
}

/// Builds a diagnostic controlled by `policy`, returning `None` for [`DiagnosticPolicy::Allow`].
pub(crate) fn by_policy(
    policy: DiagnosticPolicy,
    code: &str,
    message: impl Into<String>,
    span: Span,
) -> Option<Diagnostic> {
    policy
        .severity()
        .map(|severity| with_severity(severity, code, message, span))
}

/// Builds an error diagnostic with a code and an unlabeled primary span.
pub(crate) fn error(code: &str, message: impl Into<String>, span: Span) -> Diagnostic {
    with_severity(Severity::Error, code, message, span)
}

/// Builds an error diagnostic with a code and a labeled primary span.
pub(crate) fn error_labeled(
    code: &str,
    message: impl Into<String>,
    span: Span,
    label: impl Into<String>,
) -> Diagnostic {
    Diagnostic::error(message)
        .with_code(code)
        .with_primary_label(span, label)
}
