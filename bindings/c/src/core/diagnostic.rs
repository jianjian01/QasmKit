//! Structured diagnostic data, UTF-16 span resolution, and text rendering.

use std::fmt::Write as _;

use qasmkit_common::{
    Diagnostic, LabelStyle, RenderOptions, Severity, SourceId, Span, render_diagnostics_with,
};

use super::{ErrorPhase, SourceSnapshot};

/// Diagnostic severity level.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum SeverityKind {
    /// Fatal error.
    Error,
    /// Non-fatal warning.
    Warning,
    /// Informational note.
    Note,
}

impl From<Severity> for SeverityKind {
    fn from(value: Severity) -> Self {
        match value {
            Severity::Error => Self::Error,
            Severity::Warning => Self::Warning,
            Severity::Note => Self::Note,
        }
    }
}

/// Visual emphasis of a diagnostic label.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum LabelStyleKind {
    /// Primary source span.
    Primary,
    /// Secondary related source span.
    Secondary,
}

impl From<LabelStyle> for LabelStyleKind {
    fn from(value: LabelStyle) -> Self {
        match value {
            LabelStyle::Primary => Self::Primary,
            LabelStyle::Secondary => Self::Secondary,
        }
    }
}

/// 0-based line and UTF-16 code unit column position.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub struct Utf16PosData {
    /// 0-based line index.
    pub line: u32,
    /// 0-based UTF-16 code unit offset within the line.
    pub character: u32,
}

/// Resolved source span attached to a diagnostic label.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DiagnosticSpanData {
    /// Canonical virtual source identifier.
    pub source_id: String,
    /// Display filename.
    pub filename: String,
    /// Inclusive UTF-8 start byte offset.
    pub start_byte: u32,
    /// Exclusive UTF-8 end byte offset.
    pub end_byte: u32,
    /// Start position in UTF-16 coordinates.
    pub start_utf16: Utf16PosData,
    /// End position in UTF-16 coordinates.
    pub end_utf16: Utf16PosData,
}

/// Single labeled span within a diagnostic.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DiagnosticLabelData {
    /// Label visual style.
    pub style: LabelStyleKind,
    /// Optional label message.
    pub message: Option<String>,
    /// Optional resolved source span.
    pub span: Option<DiagnosticSpanData>,
}

/// Structured compiler diagnostic.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DiagnosticData {
    /// Severity level.
    pub severity: SeverityKind,
    /// Optional diagnostic code (e.g. `"Q2S007"`).
    pub code: Option<String>,
    /// Primary diagnostic message.
    pub message: String,
    /// Labeled spans.
    pub labels: Vec<DiagnosticLabelData>,
    /// Trailing notes.
    pub notes: Vec<String>,
}

fn resolve_span(span: Span, snapshot: Option<&SourceSnapshot>) -> Option<DiagnosticSpanData> {
    if span == Span::DUMMY || span.source.is_synthetic() {
        return None;
    }
    let snap = snapshot?;
    let sources = snap.sources();
    let file = sources.get(span.source)?;
    file.slice(span)?;
    let start_pos = sources.utf16_position(Span::new(span.source, span.start, span.start))?;
    let end_pos = sources.utf16_position(Span::new(span.source, span.end, span.end))?;
    let source_id = if span.source == SourceId::new(0) {
        snap.root_source_id().to_string()
    } else {
        file.name().to_string()
    };
    Some(DiagnosticSpanData {
        source_id,
        filename: file.name().to_string(),
        start_byte: span.start,
        end_byte: span.end,
        start_utf16: Utf16PosData {
            line: start_pos.line,
            character: start_pos.character,
        },
        end_utf16: Utf16PosData {
            line: end_pos.line,
            character: end_pos.character,
        },
    })
}

/// Classifies the canonical [`ErrorPhase`] from diagnostic codes, falling back to `default`.
pub fn classify_error_phase(default: ErrorPhase, diags: &[Diagnostic]) -> ErrorPhase {
    let has_budget = diags.iter().any(|d| {
        d.code.as_deref().is_some_and(|code| {
            matches!(code, "IR001" | "LQ2001" | "LQ2108")
                || code.starts_with("Q2R")
                || code.starts_with("Q3R")
        })
    });
    if has_budget {
        return ErrorPhase::Budget;
    }
    if default == ErrorPhase::Semantic {
        let has_parse = diags.iter().any(|d| {
            d.code.as_deref().is_some_and(|code| {
                code.starts_with("Q2L")
                    || code.starts_with("Q2P")
                    || code.starts_with("Q3L")
                    || code.starts_with("Q3P")
            })
        });
        if has_parse {
            return ErrorPhase::Parse;
        }
    }
    default
}

/// Converts a single core [`Diagnostic`] into [`DiagnosticData`].
pub fn convert_diagnostic(diag: &Diagnostic, snapshot: Option<&SourceSnapshot>) -> DiagnosticData {
    let labels = diag
        .labels
        .iter()
        .map(|label| DiagnosticLabelData {
            style: label.style.into(),
            message: label.message.clone(),
            span: resolve_span(label.span, snapshot),
        })
        .collect();
    DiagnosticData {
        severity: diag.severity.into(),
        code: diag.code.clone(),
        message: diag.message.clone(),
        labels,
        notes: diag.notes.clone(),
    }
}

/// Converts a slice of diagnostics while enforcing `max_diagnostics`.
pub fn convert_diagnostics(
    raw: &[Diagnostic],
    snapshot: Option<&SourceSnapshot>,
    max_diagnostics: usize,
    already_truncated: bool,
) -> (Vec<DiagnosticData>, bool) {
    let truncated = already_truncated || raw.len() > max_diagnostics;
    let count = raw.len().min(max_diagnostics);
    let converted = raw[..count]
        .iter()
        .map(|d| convert_diagnostic(d, snapshot))
        .collect();
    (converted, truncated)
}

/// Renders raw core diagnostics into plain or rich text, degrading gracefully when
/// no `SourceSnapshot` is available.
pub fn render_raw_diagnostics(
    raw: &[Diagnostic],
    snapshot: Option<&SourceSnapshot>,
    rich: bool,
) -> String {
    if let Some(snap) = snapshot {
        let options = if rich {
            RenderOptions::rich()
        } else {
            RenderOptions::default()
        };
        return render_diagnostics_with(raw, snap.sources(), &options);
    }

    let mut out = String::new();
    for (idx, diag) in raw.iter().enumerate() {
        if idx > 0 {
            out.push('\n');
        }
        let sev = diag.severity.as_str();
        if let Some(code) = &diag.code {
            let _ = write!(out, "{sev}[{code}]: {}", diag.message);
        } else {
            let _ = write!(out, "{sev}: {}", diag.message);
        }
        for label in &diag.labels {
            if let Some(msg) = &label.message {
                let _ = write!(out, "\n  - {msg}");
            }
        }
        for note in &diag.notes {
            let _ = write!(out, "\n  = note: {note}");
        }
    }
    out
}
