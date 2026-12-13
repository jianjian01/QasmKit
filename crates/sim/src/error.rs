use qasmkit_common::{Diagnostic, Span};
use qasmkit_ir::{InlineError, IrError};
use std::fmt;

/// Compilation, allocation or evolution failure.
#[non_exhaustive]
#[derive(Debug)]
pub enum SimError {
    /// Unsupported IR operation at its source location.
    Unsupported {
        /// Explanation of the missing capability.
        reason: &'static str,
        /// Offending operation or declaration.
        span: Span,
    },
    /// Invalid state, gate argument or index supplied by the caller.
    Invalid(&'static str),
    /// An integer or address-space limit was exceeded.
    Overflow,
    /// Fallible buffer reservation failed.
    Allocation,
    /// Configured budget exceeded.
    Limit {
        /// Unit or resource constrained by the budget.
        resource: &'static str,
        /// Required amount.
        required: u64,
        /// Effective upper bound.
        limit: u64,
    },
    /// Invalid state norm at an input or output boundary.
    Norm {
        /// Observed squared norm.
        squared: f64,
        /// Allowed absolute error.
        tolerance: f64,
    },
    /// Original error, including all post-pass verification diagnostics.
    Inline(InlineError),
    /// Arithmetic error in an IR expression.
    Expression(IrError),
}
impl SimError {
    pub(crate) fn unsupported(reason: &'static str, span: Span) -> Self {
        Self::Unsupported { reason, span }
    }
    /// Converts this error into renderable diagnostics in source order.
    ///
    /// - [`SimError::Inline`] and [`SimError::Expression`] preserve their
    ///   original IR diagnostics and codes.
    /// - [`SimError::Unsupported`] emits code `SIM001` with a primary label at
    ///   the offending [`Span`].
    /// - All other variants emit code `SIM002`.
    ///
    /// # Example
    ///
    /// ```
    /// use qasmkit_common::{SourceMap, Span, render_diagnostics};
    /// use qasmkit_ir::{IrBuilder, StandardGate, GateTarget};
    /// use qasmkit_sim::{OutputKind, Simulator};
    ///
    /// let mut sources = SourceMap::new();
    /// let file = sources.add_file("circuit.qasm", "t q[0];\n").unwrap();
    /// let span = Span::new(file, 0, 7);
    ///
    /// let mut b = IrBuilder::new();
    /// let reg = b.add_qreg("q", 1, span).unwrap();
    /// let q0 = b.qubit(reg, 0, span).unwrap();
    /// b.entry()
    ///     .gate(GateTarget::Standard(StandardGate::T), vec![], &[q0], span)
    ///     .unwrap();
    /// let ir = b.build_verified(&Default::default()).unwrap();
    ///
    /// let err = Simulator::default()
    ///     .compile(&ir, OutputKind::StabilizerSamples)
    ///     .unwrap_err();
    /// let rendered = render_diagnostics(&err.to_diagnostics(), &sources);
    /// assert!(rendered.contains("SIM001"));
    /// assert!(rendered.contains("t q[0];"));
    /// ```
    pub fn to_diagnostics(&self) -> Vec<Diagnostic> {
        match self {
            Self::Inline(e) => e.to_diagnostics(),
            Self::Expression(e) => vec![e.to_diagnostic()],
            Self::Unsupported { span, reason } => vec![
                Diagnostic::error(*reason)
                    .with_code("SIM001")
                    .with_primary_label(*span, *reason),
            ],
            _ => vec![Diagnostic::error(self.to_string()).with_code("SIM002")],
        }
    }
}
impl From<InlineError> for SimError {
    fn from(e: InlineError) -> Self {
        Self::Inline(e)
    }
}
impl From<std::collections::TryReserveError> for SimError {
    fn from(_: std::collections::TryReserveError) -> Self {
        Self::Allocation
    }
}
impl fmt::Display for SimError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Inline(e) => e.fmt(f),
            Self::Expression(e) => e.fmt(f),
            Self::Unsupported { reason, .. } | Self::Invalid(reason) => f.write_str(reason),
            Self::Limit {
                resource,
                required,
                limit,
            } => write!(f, "{resource} requires {required}, limit is {limit}"),
            Self::Overflow => f.write_str("simulation size exceeds integer or platform bounds"),
            Self::Allocation => f.write_str("cannot allocate simulation storage"),
            Self::Norm { squared, tolerance } => {
                write!(f, "squared norm {squared} outside 1 ± {tolerance}")
            }
        }
    }
}
impl std::error::Error for SimError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Inline(e) => Some(e),
            Self::Expression(e) => Some(e),
            _ => None,
        }
    }
}
