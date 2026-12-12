//! Verification budgets and structured IR error reporting.

use qasmkit_common::{Diagnostic, Span};

/// Resource budgets and numeric policies enforced by IR validation.
#[non_exhaustive]
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct VerifyOptions {
    /// Maximum logical qubit count, independent of simulator state size.
    pub max_qubits: u32,
    /// Total blocks, including the entry.
    pub max_blocks: usize,
    /// Combined block and composite gate instructions.
    pub max_ops: usize,
    /// Maximum nested branches. The entry is at depth zero.
    pub max_block_depth: usize,
    /// Total expression pool size.
    pub max_expr_nodes: usize,
    /// Expression tree height, counting the root as one.
    pub max_expr_depth: usize,
    /// Longest chain of user gate definitions, including unused gates.
    pub max_gate_depth: usize,
    /// Report limit only. Zero suppresses diagnostics without accepting invalid programs.
    pub max_errors: usize,
    /// Aggregate declarations and gate formals.
    pub max_table_entries: usize,
    /// Combined operands, including controls and expression arguments.
    pub max_operands: usize,
    /// Preflight budget for nodes, edges, text bytes and integer width checks.
    pub max_work: usize,
    /// Permit non-finite literals and constant real expressions for inspection.
    /// Execution still requires finite values.
    pub allow_non_finite_const: bool,
}

impl Default for VerifyOptions {
    fn default() -> Self {
        Self {
            max_qubits: 1_000_000,
            max_blocks: 65_536,
            max_ops: 1_000_000,
            max_block_depth: 64,
            max_expr_nodes: 1_000_000,
            max_expr_depth: 256,
            max_gate_depth: 64,
            max_errors: 1024,
            max_table_entries: 1_000_000,
            max_operands: 4_000_000,
            max_work: 10_000_000,
            allow_non_finite_const: false,
        }
    }
}

/// A validation failure with a stable code and source labels.
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IrError {
    /// Stable IR error code (for example `"IR001"`–`"IR024"`).
    pub code: &'static str,
    /// Primary source span of the offending construct.
    pub span: Span,
    /// Related source location, when available.
    pub secondary_span: Option<Span>,
    /// Explanation attached to [`IrError::secondary_span`].
    pub secondary_label: &'static str,
    /// Short human-readable English diagnostic message.
    pub message: &'static str,
}

impl IrError {
    /// Creates an IR error with a primary span and no secondary span.
    pub const fn new(code: &'static str, span: Span, message: &'static str) -> Self {
        Self {
            code,
            span,
            secondary_span: None,
            secondary_label: "previous declaration",
            message,
        }
    }

    /// Attaches a secondary source span and explanatory label to this error.
    pub const fn with_secondary(mut self, span: Span, label: &'static str) -> Self {
        self.secondary_span = Some(span);
        self.secondary_label = label;
        self
    }

    /// Converts this error into a renderable [`Diagnostic`].
    pub fn to_diagnostic(&self) -> Diagnostic {
        let d = Diagnostic::error(self.message)
            .with_code(self.code)
            .with_primary_label(self.span, self.message);
        match self.secondary_span {
            Some(span) => d.with_secondary_label(span, self.secondary_label),
            None => d,
        }
    }
}

impl std::fmt::Display for IrError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.code, self.message)
    }
}

impl std::error::Error for IrError {}
