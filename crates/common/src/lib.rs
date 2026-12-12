//! Shared primitives for QasmKit frontends.
//!
//! This crate holds only version-agnostic building blocks shared by the
//! OpenQASM 2 and OpenQASM 3 frontends:
//!
//! - [`bigint`]: canonical arbitrary-width unsigned integers ([`UnsignedInt`]).
//! - [`span`]: compact file identifiers ([`SourceId`]), UTF-8 byte spans
//!   ([`Span`]), human-facing 1-based positions ([`LineCol`]), and LSP-ready
//!   0-based UTF-16 positions ([`Utf16Position`]).
//! - [`source`]: multi-file storage ([`SourceMap`], [`SourceFile`]) with
//!   unified LF, CRLF, and bare CR line indexing.
//! - [`diagnostic`]: structured diagnostics ([`Diagnostic`], [`Label`],
//!   [`Severity`], [`DiagnosticPolicy`]) and configurable text/ANSI rendering
//!   ([`RenderOptions`], [`render_diagnostics_with`]).
//! - [`mod@include`]: filesystem-free `include` resolution ([`IncludeResolver`],
//!   [`MemoryIncludeResolver`], [`ChainIncludeResolver`], [`NoopIncludeResolver`]).
//! - [`version`]: lightweight language version representation ([`Version`]).
//!
//! # Examples
//!
//! Registering a source file, converting a byte span to line/column and UTF-16
//! positions, and rendering a diagnostic:
//!
//! ```
//! use qasmkit_common::{Diagnostic, RenderOptions, SourceMap, Span};
//!
//! let mut sources = SourceMap::new();
//! let id = sources.add_file("bell.qasm", "OPENQASM 2.0;\nqreg q[2];\n").unwrap();
//! let span = Span::new(id, 14, 24);
//!
//! let pos = sources.line_col(span).unwrap();
//! assert_eq!((pos.line, pos.column), (2, 1));
//! assert_eq!(sources.slice(span), Some("qreg q[2];"));
//!
//! let diag = Diagnostic::warning("example warning")
//!     .with_code("EX001")
//!     .with_primary_label(span, "declared here");
//! let rendered = diag.render_with(&sources, &RenderOptions::rich());
//! assert!(rendered.contains("warning[EX001]: example warning"));
//! ```

#![warn(missing_docs)]

pub mod bigint;
pub mod diagnostic;
pub mod include;
pub mod source;
pub mod span;
pub mod version;

pub use bigint::{ParseUnsignedIntError, UnsignedInt};
pub use diagnostic::{
    Diagnostic, DiagnosticPolicy, Label, LabelStyle, RenderOptions, Severity, render_diagnostics,
    render_diagnostics_with, write_diagnostics_with,
};
pub use include::{
    ChainIncludeResolver, IncludeError, IncludeResolver, MemoryIncludeResolver,
    NoopIncludeResolver, ResolvedInclude,
};
pub use source::{SourceFile, SourceMap, SourceTooLargeError};
pub use span::{LineCol, SourceId, Span, Utf16Position};
pub use version::Version;
