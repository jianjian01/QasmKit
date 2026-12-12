//! Diagnostic model shared by all frontends, plus configurable text rendering.

use std::collections::{BTreeMap, HashMap};
use std::fmt;

use crate::source::{SourceFile, SourceMap};
use crate::span::{LineCol, SourceId, Span};

/// Severity of a diagnostic.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum Severity {
    /// Hard error that prevents producing a verified result.
    Error,
    /// Non-fatal warning that does not block verification.
    Warning,
    /// Informational note attached to diagnostics.
    Note,
}

impl Severity {
    /// Returns the lowercase name used in rendered output.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Error => "error",
            Self::Warning => "warning",
            Self::Note => "note",
        }
    }
}

impl fmt::Display for Severity {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Configurable severity action for gray-area diagnostic rules.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum DiagnosticPolicy {
    /// Accept the construct silently without emitting a diagnostic.
    Allow,
    /// Emit a [`Severity::Warning`] diagnostic and continue.
    Warn,
    /// Emit a [`Severity::Error`] diagnostic.
    Error,
}

impl DiagnosticPolicy {
    /// Returns the severity to report with, or `None` when the rule is allowed.
    pub const fn severity(self) -> Option<Severity> {
        match self {
            Self::Allow => None,
            Self::Warn => Some(Severity::Warning),
            Self::Error => Some(Severity::Error),
        }
    }
}

/// Whether a label marks the main location or supporting context.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum LabelStyle {
    /// Primary location of the issue (rendered with `^`).
    Primary,
    /// Secondary supporting context (rendered with `-`).
    Secondary,
}

/// A source span attached to a diagnostic, with an optional message.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Label {
    /// Highlighted source span.
    pub span: Span,
    /// Visual emphasis level of this label.
    pub style: LabelStyle,
    /// Optional inline annotation printed next to the underline.
    pub message: Option<String>,
}

impl Label {
    /// Creates a primary label without a message.
    pub const fn primary(span: Span) -> Self {
        Self {
            span,
            style: LabelStyle::Primary,
            message: None,
        }
    }

    /// Creates a secondary label without a message.
    pub const fn secondary(span: Span) -> Self {
        Self {
            span,
            style: LabelStyle::Secondary,
            message: None,
        }
    }

    /// Attaches a message to this label.
    pub fn with_message(mut self, message: impl Into<String>) -> Self {
        self.message = Some(message.into());
        self
    }
}

/// Configuration controlling human-readable diagnostic rendering.
#[non_exhaustive]
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub struct RenderOptions {
    /// Emit ANSI SGR color escape sequences (default `false`).
    pub color: bool,
    /// Number of surrounding context lines printed above and below annotated lines
    /// (default `0`).
    pub context_lines: usize,
    /// Expand `\t` characters to spaces aligned to multiples of this width when
    /// `Some(w)` (`w >= 1`, capped internally at `64`), or preserve raw `\t` when
    /// `None` (default `None`, matching [`Diagnostic::render`]). `Some(0)` is
    /// treated as `None`.
    pub tab_width: Option<usize>,
    /// Maximum number of display characters rendered from a single source line
    /// before windowing around the highlighted span with `...` (default `None`).
    /// Effective window width is clamped to at least `20` characters.
    pub max_line_chars: Option<usize>,
    /// Render multi-line spans across covered lines (up to
    /// [`RenderOptions::max_multiline_span_lines`]) instead of underlining only
    /// the first line (default `false`).
    pub multiline_spans: bool,
    /// Maximum number of source lines printed for a single multi-line span before
    /// collapsing the middle with `...` (default `6`, effective minimum `2`).
    pub max_multiline_span_lines: usize,
    /// Group labels targeting the same source file into unified blocks sorted by
    /// line number (default `false`, matching [`Diagnostic::render`]).
    pub group_labels: bool,
    /// Append a count summary line (e.g. `error: 2 errors, 1 warning emitted`)
    /// when rendering a slice via [`render_diagnostics_with`] or
    /// [`write_diagnostics_with`] (default `false`).
    pub summary: bool,
}

impl RenderOptions {
    /// Default tab stop width used by [`RenderOptions::rich`] and [`RenderOptions::terminal`].
    pub const DEFAULT_TAB_WIDTH: usize = 4;
    /// Default maximum line width used by [`RenderOptions::rich`] and [`RenderOptions::terminal`].
    pub const DEFAULT_MAX_LINE_CHARS: usize = 120;
    /// Default maximum number of lines shown for a single multi-line span.
    pub const DEFAULT_MAX_MULTILINE_SPAN_LINES: usize = 6;

    const MAX_TAB_WIDTH: usize = 64;
    const MIN_MAX_LINE_CHARS: usize = 20;

    /// Minimal plain-text preset matching [`Diagnostic::render`] (the default).
    /// This repeats full source lines for each label. For untrusted input,
    /// set [`Self::with_max_line_chars`] or use [`Self::rich`].
    pub const fn plain() -> Self {
        Self {
            color: false,
            context_lines: 0,
            tab_width: None,
            max_line_chars: None,
            multiline_spans: false,
            max_multiline_span_lines: Self::DEFAULT_MAX_MULTILINE_SPAN_LINES,
            group_labels: false,
            summary: false,
        }
    }

    /// Rich plain-text preset without ANSI escapes: includes 1 line of context,
    /// 4-space tab expansion, 120-character horizontal windowing, multi-line span
    /// rendering, and same-file label grouping.
    pub const fn rich() -> Self {
        Self {
            color: false,
            context_lines: 1,
            tab_width: Some(Self::DEFAULT_TAB_WIDTH),
            max_line_chars: Some(Self::DEFAULT_MAX_LINE_CHARS),
            multiline_spans: true,
            max_multiline_span_lines: Self::DEFAULT_MAX_MULTILINE_SPAN_LINES,
            group_labels: true,
            summary: false,
        }
    }

    /// Terminal preset: [`RenderOptions::rich`] with ANSI colors and batch summary enabled.
    pub const fn terminal() -> Self {
        Self::rich().with_color(true).with_summary(true)
    }

    /// Sets [`RenderOptions::color`].
    pub const fn with_color(mut self, value: bool) -> Self {
        self.color = value;
        self
    }

    /// Sets [`RenderOptions::context_lines`].
    pub const fn with_context_lines(mut self, value: usize) -> Self {
        self.context_lines = value;
        self
    }

    /// Sets [`RenderOptions::tab_width`].
    pub const fn with_tab_width(mut self, value: Option<usize>) -> Self {
        self.tab_width = value;
        self
    }

    /// Sets [`RenderOptions::max_line_chars`].
    pub const fn with_max_line_chars(mut self, value: Option<usize>) -> Self {
        self.max_line_chars = value;
        self
    }

    /// Sets [`RenderOptions::multiline_spans`].
    pub const fn with_multiline_spans(mut self, value: bool) -> Self {
        self.multiline_spans = value;
        self
    }

    /// Sets [`RenderOptions::max_multiline_span_lines`].
    pub const fn with_max_multiline_span_lines(mut self, value: usize) -> Self {
        self.max_multiline_span_lines = value;
        self
    }

    /// Sets [`RenderOptions::group_labels`].
    pub const fn with_group_labels(mut self, value: bool) -> Self {
        self.group_labels = value;
        self
    }

    /// Sets [`RenderOptions::summary`].
    pub const fn with_summary(mut self, value: bool) -> Self {
        self.summary = value;
        self
    }

    const fn effective_tab_width(&self) -> Option<usize> {
        match self.tab_width {
            None | Some(0) => None,
            Some(w) if w > Self::MAX_TAB_WIDTH => Some(Self::MAX_TAB_WIDTH),
            Some(w) => Some(w),
        }
    }

    const fn effective_max_line_chars(&self) -> Option<usize> {
        match self.max_line_chars {
            None => None,
            Some(w) if w < Self::MIN_MAX_LINE_CHARS => Some(Self::MIN_MAX_LINE_CHARS),
            Some(w) => Some(w),
        }
    }

    const fn effective_max_multiline_lines(&self) -> usize {
        if self.max_multiline_span_lines < 2 {
            2
        } else {
            self.max_multiline_span_lines
        }
    }
}

impl Default for RenderOptions {
    fn default() -> Self {
        Self::plain()
    }
}

/// Renders a slice of diagnostics as plain text using [`RenderOptions::plain`].
pub fn render_diagnostics(diagnostics: &[Diagnostic], sources: &SourceMap) -> String {
    render_diagnostics_with(diagnostics, sources, &RenderOptions::plain())
}

/// Renders a slice of diagnostics using `options`.
pub fn render_diagnostics_with(
    diagnostics: &[Diagnostic],
    sources: &SourceMap,
    options: &RenderOptions,
) -> String {
    let mut out = String::new();
    let _ = write_diagnostics_with(&mut out, diagnostics, sources, options);
    out
}

/// Writes a slice of rendered diagnostics to `out` using `options`.
pub fn write_diagnostics_with(
    out: &mut impl fmt::Write,
    diagnostics: &[Diagnostic],
    sources: &SourceMap,
    options: &RenderOptions,
) -> fmt::Result {
    let mut lines = LineCache::default();
    for (idx, diag) in diagnostics.iter().enumerate() {
        if idx > 0 {
            out.write_char('\n')?;
        }
        diag.write_cached(out, sources, options, &mut lines)?;
    }

    if options.summary && !diagnostics.is_empty() {
        let mut errors = 0usize;
        let mut warnings = 0usize;
        let mut notes = 0usize;
        for diag in diagnostics {
            match diag.severity {
                Severity::Error => errors += 1,
                Severity::Warning => warnings += 1,
                Severity::Note => notes += 1,
            }
        }
        let header_severity = if errors > 0 {
            Severity::Error
        } else if warnings > 0 {
            Severity::Warning
        } else {
            Severity::Note
        };
        let palette = Palette::new(options.color);
        out.write_char('\n')?;
        write_styled(
            out,
            palette.severity(header_severity),
            palette.reset,
            header_severity.as_str(),
        )?;
        write_styled(out, palette.bold, palette.reset, ": ")?;

        let mut parts = Vec::with_capacity(3);
        if errors > 0 {
            parts.push(plural(errors, "error", "errors"));
        }
        if warnings > 0 {
            parts.push(plural(warnings, "warning", "warnings"));
        }
        if notes > 0 {
            parts.push(plural(notes, "note", "notes"));
        }
        let summary_text = format!("{} emitted", parts.join(", "));
        write_styled(out, palette.bold, palette.reset, &summary_text)?;
        out.write_char('\n')?;
    }
    Ok(())
}

fn plural(count: usize, singular: &str, plural: &str) -> String {
    if count == 1 {
        format!("1 {singular}")
    } else {
        format!("{count} {plural}")
    }
}

/// A diagnostic message with optional code, labels and notes.
///
/// # Examples
///
/// ```
/// use qasmkit_common::{Diagnostic, RenderOptions, SourceMap, Span, render_diagnostics_with};
///
/// let mut sources = SourceMap::new();
/// let id = sources.add_file("demo.qasm", "qreg q[2];\nh q[5];\n").unwrap();
/// let diag = Diagnostic::error("qubit index 5 out of bounds for `q` (size 2)")
///     .with_code("Q2S007")
///     .with_primary_label(Span::new(id, 13, 17), "index out of bounds")
///     .with_secondary_label(Span::new(id, 0, 10), "register declared here")
///     .with_note("valid indices are 0..2");
///
/// let output = render_diagnostics_with(&[diag], &sources, &RenderOptions::rich());
/// assert!(output.contains("error[Q2S007]"));
/// assert!(output.contains("valid indices are 0..2"));
/// ```
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Diagnostic {
    /// Optional stable diagnostic identifier (for example, `"Q2S007"`).
    pub code: Option<String>,
    /// Severity level of the diagnostic.
    pub severity: Severity,
    /// Concise summary message describing the diagnostic.
    pub message: String,
    /// Source spans annotated by this diagnostic.
    pub labels: Vec<Label>,
    /// Trailing explanatory notes or suggestions.
    pub notes: Vec<String>,
}

impl Diagnostic {
    /// Creates a diagnostic with the given severity and message.
    pub fn new(severity: Severity, message: impl Into<String>) -> Self {
        Self {
            code: None,
            severity,
            message: message.into(),
            labels: Vec::new(),
            notes: Vec::new(),
        }
    }

    /// Creates an error diagnostic.
    pub fn error(message: impl Into<String>) -> Self {
        Self::new(Severity::Error, message)
    }

    /// Creates a warning diagnostic.
    pub fn warning(message: impl Into<String>) -> Self {
        Self::new(Severity::Warning, message)
    }

    /// Creates a note diagnostic.
    pub fn note(message: impl Into<String>) -> Self {
        Self::new(Severity::Note, message)
    }

    /// Sets the stable diagnostic code (e.g. `Q2P001`).
    pub fn with_code(mut self, code: impl Into<String>) -> Self {
        self.code = Some(code.into());
        self
    }

    /// Adds a label.
    pub fn with_label(mut self, label: Label) -> Self {
        self.labels.push(label);
        self
    }

    /// Adds a primary label; an empty `message` means no label message.
    pub fn with_primary_label(self, span: Span, message: impl Into<String>) -> Self {
        self.with_label(labeled(Label::primary(span), message.into()))
    }

    /// Adds a secondary label; an empty `message` means no label message.
    pub fn with_secondary_label(self, span: Span, message: impl Into<String>) -> Self {
        self.with_label(labeled(Label::secondary(span), message.into()))
    }

    /// Adds a trailing note.
    pub fn with_note(mut self, note: impl Into<String>) -> Self {
        self.notes.push(note.into());
        self
    }

    /// Returns `true` if this diagnostic has [`Severity::Error`].
    pub fn is_error(&self) -> bool {
        self.severity == Severity::Error
    }

    /// Returns `true` if this diagnostic has [`Severity::Warning`].
    pub fn is_warning(&self) -> bool {
        self.severity == Severity::Warning
    }

    /// Returns `true` if this diagnostic has [`Severity::Note`].
    pub fn is_note(&self) -> bool {
        self.severity == Severity::Note
    }

    /// Returns the span of the first primary label, if any.
    pub fn primary_span(&self) -> Option<Span> {
        self.labels
            .iter()
            .find(|l| l.style == LabelStyle::Primary)
            .map(|l| l.span)
    }

    /// Renders the diagnostic as plain text (no ANSI escapes) using
    /// [`RenderOptions::plain`].
    ///
    /// Labels whose span cannot be resolved in `sources` are rendered as
    /// notes-like lines without a source snippet.
    pub fn render(&self, sources: &SourceMap) -> String {
        self.render_with(sources, &RenderOptions::plain())
    }

    /// Renders the diagnostic with the given [`RenderOptions`].
    pub fn render_with(&self, sources: &SourceMap, options: &RenderOptions) -> String {
        let mut out = String::new();
        let _ = self.write_rendered(&mut out, sources, options);
        out
    }

    /// Writes the rendered diagnostic to `out` using `options`.
    pub fn write_rendered(
        &self,
        out: &mut impl fmt::Write,
        sources: &SourceMap,
        options: &RenderOptions,
    ) -> fmt::Result {
        self.write_cached(out, sources, options, &mut LineCache::default())
    }

    fn write_cached<'a>(
        &self,
        out: &mut impl fmt::Write,
        sources: &'a SourceMap,
        options: &RenderOptions,
        lines: &mut LineCache<'a>,
    ) -> fmt::Result {
        let palette = Palette::new(options.color);
        let sev_style = palette.severity(self.severity);

        // Header line: `severity[code]: message`
        match &self.code {
            Some(code) => {
                out.write_str(sev_style)?;
                out.write_str(self.severity.as_str())?;
                out.write_char('[')?;
                write_sanitized_inline(out, code, false)?;
                out.write_char(']')?;
                out.write_str(palette.reset)?;
            }
            None => {
                write_styled(out, sev_style, palette.reset, self.severity.as_str())?;
            }
        }
        out.write_str(palette.bold)?;
        out.write_str(": ")?;
        write_sanitized_multiline(out, &self.message, "  ")?;
        out.write_str(palette.reset)?;
        out.write_char('\n')?;

        // Primary labels first, preserving relative order otherwise.
        let mut labels: Vec<&Label> = self.labels.iter().collect();
        labels.sort_by_key(|l| l.style != LabelStyle::Primary);

        let resolved: Vec<(&Label, Option<ResolvedLabel<'_>>)> = labels
            .into_iter()
            .map(|l| (l, ResolvedLabel::resolve(sources, l, options, lines)))
            .collect();

        if options.group_labels {
            self.write_grouped_labels(out, &resolved, options, palette, lines)
        } else {
            self.write_ungrouped_labels(out, &resolved, options, palette, lines)
        }
    }

    fn write_ungrouped_labels<'src>(
        &self,
        out: &mut impl fmt::Write,
        resolved: &[(&Label, Option<ResolvedLabel<'src>>)],
        options: &RenderOptions,
        palette: Palette,
        lines: &mut LineCache<'src>,
    ) -> fmt::Result {
        let max_line = resolved
            .iter()
            .filter_map(|(_, r)| r.as_ref())
            .map(|r| r.max_display_line(options.context_lines))
            .max()
            .unwrap_or(0);
        let gutter = if max_line == 0 {
            0
        } else {
            digit_count(max_line)
        };
        let pad = " ".repeat(gutter);

        let mut first_location = true;
        let mut wrote_snippet = false;
        for (label, item) in resolved {
            let Some(rl) = item else {
                write_unresolved_label(out, &pad, label, palette)?;
                continue;
            };
            let arrow = if first_location { "-->" } else { ":::" };
            first_location = false;
            write_location_header(
                out,
                &pad,
                arrow,
                rl.file.name(),
                rl.start_line,
                rl.start_col,
                palette,
            )?;
            write_gutter_blank(out, &pad, palette)?;

            let before_start = rl.start_line_idx.saturating_sub(options.context_lines);
            let after_end = rl.trailing_context_end(options.context_lines);

            for line_idx in before_start..rl.start_line_idx {
                write_context_line(out, rl.file, line_idx, gutter, options, palette)?;
            }

            let mut prev_line: Option<usize> = None;
            for seg in &rl.segments {
                if let Some(prev) = prev_line
                    && seg.line_idx > prev + 1
                {
                    write_gutter_ellipsis(out, &pad, palette)?;
                }
                let line = lines.get(rl.file, seg.line_idx, options);
                let line_num = (seg.line_idx + 1) as u32;
                let msg = if seg.attach_message {
                    non_empty_message(label)
                } else {
                    None
                };
                write_single_annotated_line(
                    out,
                    line,
                    line_num,
                    gutter,
                    &pad,
                    seg.start_col,
                    seg.span_chars,
                    label.style,
                    msg,
                    self.severity,
                    options,
                    palette,
                )?;
                prev_line = Some(seg.line_idx);
            }

            for line_idx in (rl.end_line_idx + 1)..=after_end {
                write_context_line(out, rl.file, line_idx, gutter, options, palette)?;
            }

            wrote_snippet = true;
        }

        write_notes(out, &pad, wrote_snippet, &self.notes, palette)
    }

    fn write_grouped_labels<'src>(
        &self,
        out: &mut impl fmt::Write,
        resolved: &[(&Label, Option<ResolvedLabel<'src>>)],
        options: &RenderOptions,
        palette: Palette,
        lines: &mut LineCache<'src>,
    ) -> fmt::Result {
        struct FileGroup<'a, 'label> {
            file: &'a SourceFile,
            header_line: u32,
            header_col: u32,
            // Map from 0-based line index to annotations on that line (empty Vec = context line).
            lines: BTreeMap<usize, Vec<LineAnnotation<'label>>>,
        }

        let mut group_index: HashMap<SourceId, usize> = HashMap::new();
        let mut groups: Vec<FileGroup<'_, '_>> = Vec::new();
        let mut unresolved: Vec<&Label> = Vec::new();

        for (label, item) in resolved {
            let Some(rl) = item else {
                unresolved.push(*label);
                continue;
            };
            let idx = *group_index.entry(rl.file.id()).or_insert_with(|| {
                let next = groups.len();
                groups.push(FileGroup {
                    file: rl.file,
                    header_line: rl.start_line,
                    header_col: rl.start_col,
                    lines: BTreeMap::new(),
                });
                next
            });
            let group = &mut groups[idx];

            let before_start = rl.start_line_idx.saturating_sub(options.context_lines);
            let after_end = rl.trailing_context_end(options.context_lines);

            for line_idx in before_start..rl.start_line_idx {
                group.lines.entry(line_idx).or_default();
            }
            for seg in &rl.segments {
                group
                    .lines
                    .entry(seg.line_idx)
                    .or_default()
                    .push(LineAnnotation {
                        start_col: seg.start_col,
                        span_chars: seg.span_chars,
                        style: label.style,
                        message: if seg.attach_message {
                            non_empty_message(label)
                        } else {
                            None
                        },
                    });
            }
            for line_idx in (rl.end_line_idx + 1)..=after_end {
                group.lines.entry(line_idx).or_default();
            }
        }

        let max_line = groups
            .iter()
            .filter_map(|g| g.lines.keys().next_back().copied())
            .map(|idx| idx + 1)
            .max()
            .unwrap_or(0);
        let gutter = if max_line == 0 {
            0
        } else {
            digit_count(max_line)
        };
        let pad = " ".repeat(gutter);

        let mut first_location = true;
        let mut wrote_snippet = false;
        for group in &mut groups {
            let arrow = if first_location { "-->" } else { ":::" };
            first_location = false;
            write_location_header(
                out,
                &pad,
                arrow,
                group.file.name(),
                group.header_line,
                group.header_col,
                palette,
            )?;
            write_gutter_blank(out, &pad, palette)?;

            let mut prev_line: Option<usize> = None;
            for (&line_idx, anns) in &mut group.lines {
                if let Some(prev) = prev_line
                    && line_idx > prev + 1
                {
                    write_gutter_ellipsis(out, &pad, palette)?;
                }
                if anns.is_empty() {
                    write_context_line(out, group.file, line_idx, gutter, options, palette)?;
                } else {
                    // Primary annotations first, then ascending column.
                    anns.sort_by_key(|a| (a.style != LabelStyle::Primary, a.start_col));
                    let line = lines.get(group.file, line_idx, options);
                    let line_num = (line_idx + 1) as u32;
                    write_multi_annotated_line(
                        out,
                        line,
                        line_num,
                        gutter,
                        &pad,
                        anns,
                        self.severity,
                        options,
                        palette,
                    )?;
                }
                prev_line = Some(line_idx);
            }
            wrote_snippet = true;
        }

        for label in unresolved {
            write_unresolved_label(out, &pad, label, palette)?;
        }

        write_notes(out, &pad, wrote_snippet, &self.notes, palette)
    }
}

#[derive(Copy, Clone)]
struct Palette {
    reset: &'static str,
    bold: &'static str,
    gutter: &'static str,
    secondary: &'static str,
    note_label: &'static str,
    color: bool,
}

impl Palette {
    const fn new(color: bool) -> Self {
        if color {
            Self {
                reset: "\x1b[0m",
                bold: "\x1b[1m",
                gutter: "\x1b[1;34m",
                secondary: "\x1b[1;34m",
                note_label: "\x1b[1;36m",
                color: true,
            }
        } else {
            Self {
                reset: "",
                bold: "",
                gutter: "",
                secondary: "",
                note_label: "",
                color: false,
            }
        }
    }

    const fn severity(self, severity: Severity) -> &'static str {
        if !self.color {
            return "";
        }
        match severity {
            Severity::Error => "\x1b[1;31m",
            Severity::Warning => "\x1b[1;33m",
            Severity::Note => "\x1b[1;36m",
        }
    }

    const fn label_style(self, style: LabelStyle, severity: Severity) -> &'static str {
        match style {
            LabelStyle::Primary => self.severity(severity),
            LabelStyle::Secondary => self.secondary,
        }
    }
}

fn write_styled(out: &mut impl fmt::Write, style: &str, reset: &str, text: &str) -> fmt::Result {
    if style.is_empty() {
        out.write_str(text)
    } else {
        out.write_str(style)?;
        out.write_str(text)?;
        out.write_str(reset)
    }
}

fn digit_count(mut n: usize) -> usize {
    let mut digits = 1usize;
    while n >= 10 {
        n /= 10;
        digits += 1;
    }
    digits
}

fn non_empty_message(label: &Label) -> Option<&str> {
    label.message.as_deref().filter(|m| !m.is_empty())
}

fn write_location_header(
    out: &mut impl fmt::Write,
    pad: &str,
    arrow: &str,
    file: &str,
    line: u32,
    column: u32,
    palette: Palette,
) -> fmt::Result {
    out.write_str(pad)?;
    write_styled(out, palette.gutter, palette.reset, arrow)?;
    out.write_char(' ')?;
    write_sanitized_inline(out, file, false)?;
    writeln!(out, ":{line}:{column}")
}

fn write_gutter_blank(out: &mut impl fmt::Write, pad: &str, palette: Palette) -> fmt::Result {
    out.write_str(pad)?;
    out.write_char(' ')?;
    write_styled(out, palette.gutter, palette.reset, "|")?;
    out.write_char('\n')
}

fn write_gutter_ellipsis(out: &mut impl fmt::Write, pad: &str, palette: Palette) -> fmt::Result {
    out.write_str(pad)?;
    out.write_char(' ')?;
    write_styled(out, palette.gutter, palette.reset, "...")?;
    out.write_char('\n')
}

fn write_gutter_line_prefix(
    out: &mut impl fmt::Write,
    line_num: u32,
    gutter: usize,
    palette: Palette,
) -> fmt::Result {
    if palette.gutter.is_empty() {
        write!(out, "{line_num:>gutter$} | ")
    } else {
        write!(
            out,
            "{}{line_num:>gutter$} |{} ",
            palette.gutter, palette.reset
        )
    }
}

fn write_unresolved_label(
    out: &mut impl fmt::Write,
    pad: &str,
    label: &Label,
    palette: Palette,
) -> fmt::Result {
    if let Some(message) = non_empty_message(label) {
        out.write_str(pad)?;
        out.write_char(' ')?;
        write_styled(out, palette.gutter, palette.reset, "=")?;
        out.write_char(' ')?;
        let cont = format!("{pad}   ");
        write_sanitized_multiline(out, message, &cont)?;
        out.write_char('\n')?;
    }
    Ok(())
}

fn write_notes(
    out: &mut impl fmt::Write,
    pad: &str,
    wrote_snippet: bool,
    notes: &[String],
    palette: Palette,
) -> fmt::Result {
    if !notes.is_empty() && wrote_snippet {
        write_gutter_blank(out, pad, palette)?;
    }
    let cont = format!("{pad}         ");
    for note in notes {
        out.write_str(pad)?;
        out.write_char(' ')?;
        write_styled(out, palette.gutter, palette.reset, "=")?;
        out.write_char(' ')?;
        write_styled(out, palette.note_label, palette.reset, "note:")?;
        out.write_char(' ')?;
        write_sanitized_multiline(out, note, &cont)?;
        out.write_char('\n')?;
    }
    Ok(())
}

fn write_context_line(
    out: &mut impl fmt::Write,
    file: &SourceFile,
    line_idx: usize,
    gutter: usize,
    options: &RenderOptions,
    palette: Palette,
) -> fmt::Result {
    let raw = file.line_text(line_idx).unwrap_or("");
    let line_num = (line_idx + 1) as u32;
    let mut rendered = Vec::new();
    for c in raw.chars() {
        let column = rendered.len();
        push_sanitized_char(&mut rendered, c, options.effective_tab_width(), column);
        if options
            .effective_max_line_chars()
            .is_some_and(|limit| rendered.len() > limit)
        {
            break;
        }
    }
    write_gutter_line_prefix(out, line_num, gutter, palette)?;
    if let Some(max_chars) = options.effective_max_line_chars()
        && rendered.len() > max_chars
    {
        let keep = max_chars.saturating_sub(3);
        for &c in &rendered[..keep] {
            out.write_char(c)?;
        }
        write_styled(out, palette.gutter, palette.reset, "...")?;
    } else {
        for &c in &rendered {
            out.write_char(c)?;
        }
    }
    out.write_char('\n')
}

#[derive(Copy, Clone)]
struct LineAnnotation<'a> {
    start_col: usize,
    span_chars: usize,
    style: LabelStyle,
    message: Option<&'a str>,
}

#[allow(clippy::too_many_arguments)]
fn write_single_annotated_line(
    out: &mut impl fmt::Write,
    line: &LineIndex<'_>,
    line_num: u32,
    gutter: usize,
    pad: &str,
    start_col: usize,
    span_chars: usize,
    style: LabelStyle,
    message: Option<&str>,
    severity: Severity,
    options: &RenderOptions,
    palette: Palette,
) -> fmt::Result {
    let ann = LineAnnotation {
        start_col,
        span_chars,
        style,
        message,
    };
    write_multi_annotated_line(
        out,
        line,
        line_num,
        gutter,
        pad,
        &[ann],
        severity,
        options,
        palette,
    )
}

#[allow(clippy::too_many_arguments)]
fn write_multi_annotated_line(
    out: &mut impl fmt::Write,
    line: &LineIndex<'_>,
    line_num: u32,
    gutter: usize,
    pad: &str,
    annotations: &[LineAnnotation<'_>],
    severity: Severity,
    options: &RenderOptions,
    palette: Palette,
) -> fmt::Result {
    let max_chars = options.effective_max_line_chars();

    let mapped: Vec<(usize, usize, LineAnnotation<'_>)> = annotations
        .iter()
        .map(|&ann| {
            let (hl_start, hl_end) = line.map_range(ann.start_col, ann.span_chars);
            (hl_start, hl_end, ann)
        })
        .collect();

    if let Some(limit) = max_chars
        && line.width > limit
    {
        // Try to fit all annotations on this line inside a single shared window.
        let min_start = mapped.iter().map(|(s, _, _)| *s).min().unwrap_or(0);
        let max_start = mapped.iter().map(|(s, _, _)| *s).max().unwrap_or(0);
        let window = compute_window(line.width, min_start, limit);
        let all_fit = if window.right_ellipsis {
            max_start < window.end
        } else {
            max_start <= window.end
        };
        if all_fit {
            let chars = line.window(window);
            write_windowed_source_line(out, &chars, line_num, gutter, window, palette)?;
            for &(hl_start, hl_end, ann) in &mapped {
                write_underline_row(
                    out, &chars, pad, window, hl_start, hl_end, ann, severity, palette,
                )?;
            }
            return Ok(());
        }
        // Far-apart annotations on a single very long line: give each its own focused window.
        for &(hl_start, hl_end, ann) in &mapped {
            let w = compute_window(line.width, hl_start, limit);
            let chars = line.window(w);
            write_windowed_source_line(out, &chars, line_num, gutter, w, palette)?;
            write_underline_row(
                out, &chars, pad, w, hl_start, hl_end, ann, severity, palette,
            )?;
        }
        return Ok(());
    }

    let full_window = LineWindow {
        start: 0,
        end: line.width,
        left_ellipsis: false,
        right_ellipsis: false,
    };
    let chars = line.window(full_window);
    write_windowed_source_line(out, &chars, line_num, gutter, full_window, palette)?;
    for &(hl_start, hl_end, ann) in &mapped {
        write_underline_row(
            out,
            &chars,
            pad,
            full_window,
            hl_start,
            hl_end,
            ann,
            severity,
            palette,
        )?;
    }
    Ok(())
}

#[derive(Copy, Clone)]
struct LineWindow {
    start: usize,
    end: usize,
    left_ellipsis: bool,
    right_ellipsis: bool,
}

fn compute_window(line_len: usize, focus_col: usize, max_chars: usize) -> LineWindow {
    if line_len <= max_chars {
        return LineWindow {
            start: 0,
            end: line_len,
            left_ellipsis: false,
            right_ellipsis: false,
        };
    }
    let lead = (max_chars / 4).min(20);
    if focus_col <= max_chars.saturating_sub(6) {
        return LineWindow {
            start: 0,
            end: max_chars.saturating_sub(3),
            left_ellipsis: false,
            right_ellipsis: true,
        };
    }
    let avail_after_left = max_chars.saturating_sub(3);
    let mut start = focus_col.saturating_sub(lead);
    if start.saturating_add(avail_after_left) >= line_len {
        start = line_len.saturating_sub(avail_after_left);
        LineWindow {
            start,
            end: line_len,
            left_ellipsis: start > 0,
            right_ellipsis: false,
        }
    } else {
        let end = start.saturating_add(avail_after_left.saturating_sub(3));
        LineWindow {
            start,
            end: end.min(line_len),
            left_ellipsis: true,
            right_ellipsis: true,
        }
    }
}

fn write_windowed_source_line(
    out: &mut impl fmt::Write,
    chars: &[char],
    line_num: u32,
    gutter: usize,
    window: LineWindow,
    palette: Palette,
) -> fmt::Result {
    write_gutter_line_prefix(out, line_num, gutter, palette)?;
    if window.left_ellipsis {
        write_styled(out, palette.gutter, palette.reset, "...")?;
    }
    for &c in chars {
        out.write_char(c)?;
    }
    if window.right_ellipsis {
        write_styled(out, palette.gutter, palette.reset, "...")?;
    }
    out.write_char('\n')
}

#[allow(clippy::too_many_arguments)]
fn write_underline_row(
    out: &mut impl fmt::Write,
    chars: &[char],
    pad: &str,
    window: LineWindow,
    hl_start: usize,
    hl_end: usize,
    ann: LineAnnotation<'_>,
    severity: Severity,
    palette: Palette,
) -> fmt::Result {
    out.write_str(pad)?;
    out.write_char(' ')?;
    write_styled(out, palette.gutter, palette.reset, "|")?;
    out.write_char(' ')?;

    let mut prefix = String::new();
    if window.left_ellipsis {
        prefix.push_str("   ");
    }
    let vis_start = hl_start.clamp(window.start, window.end);
    for &c in &chars[..vis_start - window.start] {
        if c == '\t' {
            prefix.push('\t');
        } else {
            prefix.push(' ');
        }
    }
    if !window.right_ellipsis && hl_start > window.end {
        for _ in 0..(hl_start - window.end) {
            prefix.push(' ');
        }
    }

    let vis_end = hl_end.clamp(vis_start, window.end);
    let underline_len = vis_end.saturating_sub(vis_start).max(1);
    let mark = match ann.style {
        LabelStyle::Primary => '^',
        LabelStyle::Secondary => '-',
    };
    let ann_style = palette.label_style(ann.style, severity);

    out.write_str(&prefix)?;
    out.write_str(ann_style)?;
    for _ in 0..underline_len {
        out.write_char(mark)?;
    }
    if let Some(message) = ann.message {
        out.write_char(' ')?;
        let mut cont = String::new();
        cont.push_str(pad);
        cont.push_str(" | ");
        cont.push_str(&prefix);
        for _ in 0..=underline_len {
            cont.push(' ');
        }
        write_sanitized_multiline_styled(out, message, &cont, ann_style, palette)?;
    }
    out.write_str(palette.reset)?;
    out.write_char('\n')
}

fn labeled(label: Label, message: String) -> Label {
    if message.is_empty() {
        label
    } else {
        label.with_message(message)
    }
}

/// Returns `true` for Unicode control characters and bidirectional formatting
/// controls that could distort plain-text diagnostic rendering or spoof labels.
fn should_escape_inline(c: char) -> bool {
    c.is_control()
        || matches!(
            c,
            '\u{061C}' | '\u{200E}' | '\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}'
        )
}

/// Writes `text` while escaping Unicode control and bidirectional formatting
/// characters so diagnostics cannot emit raw terminal escape sequences or
/// reorder surrounding text.
fn write_sanitized_inline(
    out: &mut impl fmt::Write,
    text: &str,
    allow_newline: bool,
) -> fmt::Result {
    for c in text.chars() {
        if c == '\t' || (allow_newline && c == '\n') || !should_escape_inline(c) {
            out.write_char(c)?;
        } else {
            write!(out, "{}", c.escape_default())?;
        }
    }
    Ok(())
}

/// Writes `text` with control/BiDi sanitization, indenting lines after `\n`
/// using `continuation_prefix`.
fn write_sanitized_multiline(
    out: &mut impl fmt::Write,
    text: &str,
    continuation_prefix: &str,
) -> fmt::Result {
    for (idx, line) in text.split('\n').enumerate() {
        if idx > 0 {
            out.write_char('\n')?;
            out.write_str(continuation_prefix)?;
        }
        write_sanitized_inline(out, line, false)?;
    }
    Ok(())
}

/// Like [`write_sanitized_multiline`], but resets and re-applies `text_style`
/// around gutter continuation prefixes when ANSI colors are active.
fn write_sanitized_multiline_styled(
    out: &mut impl fmt::Write,
    text: &str,
    continuation_prefix: &str,
    text_style: &str,
    palette: Palette,
) -> fmt::Result {
    for (idx, line) in text.split('\n').enumerate() {
        if idx > 0 {
            out.write_str(palette.reset)?;
            out.write_char('\n')?;
            if let Some((before_bar, after_bar)) = continuation_prefix.split_once('|') {
                out.write_str(before_bar)?;
                write_styled(out, palette.gutter, palette.reset, "|")?;
                out.write_str(after_bar)?;
            } else {
                out.write_str(continuation_prefix)?;
            }
            out.write_str(text_style)?;
        }
        write_sanitized_inline(out, line, false)?;
    }
    Ok(())
}

fn push_sanitized_char(chars: &mut Vec<char>, c: char, tab_width: Option<usize>, column: usize) {
    if c == '\t' {
        match tab_width {
            Some(w) => {
                let spaces = w - (column % w);
                chars.extend(std::iter::repeat_n(' ', spaces));
            }
            None => chars.push('\t'),
        }
    } else if should_escape_inline(c) {
        chars.extend(c.escape_default());
    } else {
        chars.push(c);
    }
}

// A batch shares sparse indexes, never the expanded text of an entire line.
// Each checkpoint covers at most STRIDE Unicode scalars, even with tabs.
const STRIDE: usize = 64;
#[derive(Default)]
struct LineCache<'a>(HashMap<(SourceId, usize), LineIndex<'a>>);

impl<'a> LineCache<'a> {
    fn get(
        &mut self,
        file: &'a SourceFile,
        line: usize,
        options: &RenderOptions,
    ) -> &LineIndex<'a> {
        self.0.entry((file.id(), line)).or_insert_with(|| {
            LineIndex::new(
                file.line_text(line).unwrap_or(""),
                options.effective_tab_width(),
            )
        })
    }

    fn position(
        &mut self,
        file: &'a SourceFile,
        offset: u32,
        options: &RenderOptions,
    ) -> Option<LineCol> {
        let (line, prefix) = file.line_prefix(offset)?;
        let column = self.get(file, line, options).column(prefix.len());
        Some(LineCol {
            line: u32::try_from(line).ok()?.checked_add(1)?,
            column: u32::try_from(column).ok()?.checked_add(1)?,
        })
    }
}

struct LineIndex<'a> {
    raw: &'a str,
    tab_width: Option<usize>,
    // (source byte, display column) at every STRIDE-th scalar
    checkpoints: Vec<(usize, usize)>,
    len: usize,
    width: usize,
    indent: usize,
}

fn display_width(c: char, column: usize, tab_width: Option<usize>) -> usize {
    if c == '\t' {
        tab_width.map_or(1, |w| w - column % w)
    } else if should_escape_inline(c) {
        c.escape_default().count()
    } else {
        1
    }
}

impl<'a> LineIndex<'a> {
    fn new(raw: &'a str, tab_width: Option<usize>) -> Self {
        let mut checkpoints = vec![(0, 0)];
        let mut len = 0;
        let mut width = 0usize;
        let mut indent = 0;
        for (byte, c) in raw.char_indices() {
            if len > 0 && len % STRIDE == 0 {
                checkpoints.push((byte, width));
            }
            if indent == len && c.is_whitespace() {
                indent += 1;
            }
            len += 1;
            width = width.saturating_add(display_width(c, width, tab_width));
        }
        Self {
            raw,
            tab_width,
            checkpoints,
            len,
            width,
            indent,
        }
    }

    fn column(&self, byte: usize) -> usize {
        let i = self.checkpoints.partition_point(|&(b, _)| b <= byte) - 1;
        i * STRIDE + self.raw[self.checkpoints[i].0..byte].chars().count()
    }

    fn map_col(&self, col: usize) -> usize {
        if col >= self.len {
            return self.width.saturating_add(col - self.len);
        }
        let (byte, width) = self.checkpoints[col / STRIDE];
        self.raw[byte..]
            .chars()
            .take(col % STRIDE)
            .fold(width, |w, c| {
                w.saturating_add(display_width(c, w, self.tab_width))
            })
    }

    fn window(&self, window: LineWindow) -> Vec<char> {
        let i = self
            .checkpoints
            .partition_point(|&(_, w)| w <= window.start)
            - 1;
        let (byte, width) = self.checkpoints[i];
        let mut chars = Vec::new();
        for c in self.raw[byte..].chars() {
            let column = width.saturating_add(chars.len());
            if column >= window.end {
                break;
            }
            push_sanitized_char(&mut chars, c, self.tab_width, column);
        }
        chars.truncate(window.end - width);
        chars.drain(..window.start - width);
        chars
    }

    fn continuation(&self, end: usize) -> (usize, usize) {
        if self.indent < end {
            (self.indent, end - self.indent)
        } else {
            (0, end)
        }
    }

    fn map_range(&self, start_col: usize, span_chars: usize) -> (usize, usize) {
        let end_col = start_col.saturating_add(span_chars);
        let vis_start = self.map_col(start_col);
        let vis_end = self.map_col(end_col);
        (vis_start, vis_end)
    }
}

/// One highlighted line segment belonging to a resolved label.
struct LabelSegment {
    line_idx: usize,
    start_col: usize,
    span_chars: usize,
    attach_message: bool,
}

/// A label resolved against a [`SourceFile`], potentially spanning multiple lines.
struct ResolvedLabel<'a> {
    file: &'a SourceFile,
    start_line: u32,
    start_col: u32,
    start_line_idx: usize,
    end_line_idx: usize,
    segments: Vec<LabelSegment>,
}

impl<'a> ResolvedLabel<'a> {
    fn resolve(
        sources: &'a SourceMap,
        label: &Label,
        options: &RenderOptions,
        lines: &mut LineCache<'a>,
    ) -> Option<Self> {
        let file = sources.get(label.span.source)?;
        let pos = lines.position(file, label.span.start, options)?;
        let start_line_idx = pos.line.checked_sub(1)? as usize;
        let _ = file.line_text(start_line_idx)?;
        let start_col = pos.column.checked_sub(1)? as usize;

        if !options.multiline_spans {
            // Underline the part of the span on its first line, at least one column.
            // LF, CRLF, and bare CR all terminate lines, matching `SourceFile`.
            let line = lines.get(file, start_line_idx, options);
            let start_byte = file.line_start(start_line_idx)?;
            let span_chars = file.slice(label.span).map_or(0, |_| {
                line.column(((label.span.end - start_byte) as usize).min(line.raw.len()))
                    .saturating_sub(start_col)
            });
            return Some(Self {
                file,
                start_line: pos.line,
                start_col: pos.column,
                start_line_idx,
                end_line_idx: start_line_idx,
                segments: vec![LabelSegment {
                    line_idx: start_line_idx,
                    start_col,
                    span_chars,
                    attach_message: true,
                }],
            });
        }

        let Some(slice) = file.slice(label.span) else {
            return Some(Self {
                file,
                start_line: pos.line,
                start_col: pos.column,
                start_line_idx,
                end_line_idx: start_line_idx,
                segments: vec![LabelSegment {
                    line_idx: start_line_idx,
                    start_col,
                    span_chars: 0,
                    attach_message: true,
                }],
            });
        };

        // Strip a single trailing line terminator so a span ending right after
        // a newline does not highlight column 1 of the next untouched line.
        let trimmed = slice
            .strip_suffix("\r\n")
            .or_else(|| slice.strip_suffix(['\n', '\r']))
            .unwrap_or(slice);

        let end_byte = label
            .span
            .start
            .checked_add(u32::try_from(trimmed.len()).ok()?)?;
        let end_pos = lines.position(file, end_byte, options)?;
        let end_line_idx = end_pos.line.checked_sub(1)? as usize;

        if end_line_idx <= start_line_idx {
            let span_chars = end_pos.column.saturating_sub(pos.column) as usize;
            return Some(Self {
                file,
                start_line: pos.line,
                start_col: pos.column,
                start_line_idx,
                end_line_idx: start_line_idx,
                segments: vec![LabelSegment {
                    line_idx: start_line_idx,
                    start_col,
                    span_chars,
                    attach_message: true,
                }],
            });
        }

        let end_col = end_pos.column.checked_sub(1)? as usize;
        let total_lines = (end_line_idx - start_line_idx).saturating_add(1);
        let max_lines = options.effective_max_multiline_lines();

        let line_indices: Vec<usize> = if total_lines <= max_lines {
            (start_line_idx..=end_line_idx).collect()
        } else {
            let head = max_lines.div_ceil(2);
            let tail = max_lines - head;
            let tail_start = end_line_idx + 1 - tail;
            let mut indices = Vec::with_capacity(max_lines);
            indices.extend(start_line_idx..(start_line_idx + head));
            indices.extend(tail_start..=end_line_idx);
            indices
        };

        let mut segments = Vec::with_capacity(line_indices.len());
        for line_idx in line_indices {
            let line = lines.get(file, line_idx, options);
            let line_chars = line.len;
            if line_idx == start_line_idx {
                segments.push(LabelSegment {
                    line_idx,
                    start_col,
                    span_chars: line_chars.saturating_sub(start_col),
                    attach_message: false,
                });
            } else if line_idx == end_line_idx {
                let (seg_start, seg_len) = line.continuation(end_col);
                segments.push(LabelSegment {
                    line_idx,
                    start_col: seg_start,
                    span_chars: seg_len,
                    attach_message: true,
                });
            } else {
                let (seg_start, seg_len) = line.continuation(line_chars);
                segments.push(LabelSegment {
                    line_idx,
                    start_col: seg_start,
                    span_chars: seg_len,
                    attach_message: false,
                });
            }
        }

        Some(Self {
            file,
            start_line: pos.line,
            start_col: pos.column,
            start_line_idx,
            end_line_idx,
            segments,
        })
    }

    fn trailing_context_end(&self, context_lines: usize) -> usize {
        let last_real = last_non_phantom_line(self.file);
        self.end_line_idx
            .saturating_add(context_lines)
            .min(last_real.max(self.end_line_idx))
    }

    fn max_display_line(&self, context_lines: usize) -> usize {
        self.trailing_context_end(context_lines) + 1
    }
}

/// Returns the 0-based index of the last real line in `file`, excluding the
/// empty trailing line produced solely by a final line terminator at EOF.
fn last_non_phantom_line(file: &SourceFile) -> usize {
    let count = file.line_count();
    if count >= 2
        && file.text().ends_with(['\n', '\r'])
        && file.line_text(count - 1).is_some_and(str::is_empty)
    {
        count - 2
    } else {
        count.saturating_sub(1)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::span::SourceId;

    #[test]
    fn sparse_windows_match_full_sanitization_across_checkpoints() {
        let raw = "量\t🙂\u{1b} a".repeat(80);
        for tab_width in [None, Some(4), Some(64)] {
            let line = LineIndex::new(&raw, tab_width);
            let mut full = Vec::new();
            for (col, (byte, c)) in raw.char_indices().enumerate() {
                let width = full.len();
                assert_eq!(line.column(byte), col);
                assert_eq!(line.map_col(col), width);
                push_sanitized_char(&mut full, c, tab_width, width);
            }
            assert_eq!(line.width, full.len());
            for focus in (0..=full.len()).step_by(13) {
                let w = compute_window(full.len(), focus, 120);
                assert_eq!(line.window(w), full[w.start..w.end]);
            }
        }
    }

    #[test]
    fn builders() {
        let span = Span::new(SourceId::ROOT, 0, 3);
        let d = Diagnostic::error("bad thing")
            .with_code("Q2X001")
            .with_primary_label(span, "here")
            .with_secondary_label(Span::DUMMY, "")
            .with_note("try again");
        assert!(d.is_error());
        assert!(!d.is_warning());
        assert!(!d.is_note());
        assert_eq!(d.code.as_deref(), Some("Q2X001"));
        assert_eq!(d.labels.len(), 2);
        assert_eq!(d.labels[0].message.as_deref(), Some("here"));
        assert_eq!(d.labels[1].message, None);
        assert_eq!(d.primary_span(), Some(span));
        let warn = Diagnostic::warning("w");
        assert!(!warn.is_error());
        assert!(warn.is_warning());
        assert!(!warn.is_note());
        let note = Diagnostic::note("n");
        assert_eq!(note.severity, Severity::Note);
        assert!(note.is_note());
        assert!(!note.is_error());
        assert!(!note.is_warning());
    }

    #[test]
    fn policy_severity() {
        assert_eq!(DiagnosticPolicy::Allow.severity(), None);
        assert_eq!(DiagnosticPolicy::Warn.severity(), Some(Severity::Warning));
        assert_eq!(DiagnosticPolicy::Error.severity(), Some(Severity::Error));
    }

    #[test]
    fn render_primary_secondary_and_notes() {
        let mut map = SourceMap::new();
        let id = map
            .add_file("main.qasm", "OPENQASM 2.0;\r\nqreg q[1];\nqreg q[2];\n")
            .unwrap();
        let d = Diagnostic::error("duplicate declaration of `q`")
            .with_code("Q2S002")
            .with_primary_label(Span::new(id, 31, 32), "redeclared here")
            .with_secondary_label(Span::new(id, 20, 21), "first declared here")
            .with_note("names share one global namespace");
        let expected = "\
error[Q2S002]: duplicate declaration of `q`
 --> main.qasm:3:6
  |
3 | qreg q[2];
  |      ^ redeclared here
 ::: main.qasm:2:6
  |
2 | qreg q[1];
  |      - first declared here
  |
  = note: names share one global namespace
";
        assert_eq!(d.render(&map), expected);
        assert!(!d.render(&map).contains('\u{1b}'));
    }

    #[test]
    fn render_multibyte_and_multiline_span() {
        let mut map = SourceMap::new();
        let id = map.add_file("u.qasm", "// é\ngate é a\n{ }").unwrap();
        // Span starting at 'é' (byte 11) and running onto the next line.
        let d = Diagnostic::warning("odd").with_primary_label(Span::new(id, 11, 18), "");
        let expected = "\
warning: odd
 --> u.qasm:2:6
  |
2 | gate é a
  |      ^^^
";
        assert_eq!(d.render(&map), expected);
    }

    #[test]
    fn render_unresolvable_labels() {
        let map = SourceMap::new();
        let d = Diagnostic::error("synthetic")
            .with_primary_label(Span::DUMMY, "from builder")
            .with_note("n");
        assert_eq!(
            d.render(&map),
            "error: synthetic\n = from builder\n = note: n\n"
        );
        let bare = Diagnostic::error("plain");
        assert_eq!(bare.render(&map), "error: plain\n");
    }

    #[test]
    fn render_empty_span_at_eof() {
        let mut map = SourceMap::new();
        let id = map.add_file("e.qasm", "qreg q[1]").unwrap();
        let d = Diagnostic::error("expected `;`").with_primary_label(Span::new(id, 9, 9), "");
        assert!(d.render(&map).ends_with("1 | qreg q[1]\n  |          ^\n"));
    }

    #[test]
    fn render_bare_carriage_return_breaks_lines() {
        let mut map = SourceMap::new();
        let eof_cr = map.add_file("cr1.qasm", "ab\r").unwrap();
        let d1 = Diagnostic::error("eof").with_primary_label(Span::new(eof_cr, 3, 3), "");
        assert!(d1.render(&map).ends_with("2 | \n  | ^\n"));

        let mid_cr = map.add_file("cr2.qasm", "ab\rc").unwrap();
        let d2 = Diagnostic::error("bad").with_primary_label(Span::new(mid_cr, 0, 4), "");
        assert!(d2.render(&map).ends_with("1 | ab\n  | ^^\n"));
        assert!(!d2.render(&map).contains('\r'));

        let crlf = map.add_file("crlf.qasm", "ab\r\nc").unwrap();
        let d3 = Diagnostic::error("line").with_primary_label(Span::new(crlf, 0, 3), "");
        assert!(d3.render(&map).ends_with("1 | ab\n  | ^^\n"));
    }

    #[test]
    fn render_sorts_primary_first_aligns_multidigit_gutter_and_handles_invalid_spans() {
        let mut map = SourceMap::new();
        let text = "l1\nl2\nl3\nl4\nl5\nl6\nl7\nl8\nl9\né😀\n";
        let id = map.add_file("g.qasm", text).unwrap();
        let line2 = text.find("l2").unwrap() as u32;
        let line10 = text.find('é').unwrap() as u32;
        let d = Diagnostic::note("ordered")
            .with_secondary_label(Span::new(id, line2, line2 + 2), "sec")
            .with_primary_label(Span::new(id, line10, line10 + 6), "pri")
            .with_secondary_label(Span::new(id, line10 + 1, line10 + 2), "mid-char")
            .with_secondary_label(
                Span {
                    source: id,
                    start: line2 + 2,
                    end: line2,
                },
                "reversed",
            );
        let rendered = d.render(&map);
        let expected = "\
note: ordered
  --> g.qasm:10:1
   |
10 | é😀
   | ^^ pri
  ::: g.qasm:2:1
   |
 2 | l2
   | -- sec
   = mid-char
  ::: g.qasm:2:3
   |
 2 | l2
   |   - reversed
";
        assert_eq!(rendered, expected);
    }

    #[test]
    fn render_preserves_tab_alignment_and_escapes_control_chars() {
        let mut map = SourceMap::new();
        let tab_id = map.add_file("tab.qasm", "\t\tqreg q[1];").unwrap();
        let tab_diag = Diagnostic::error("here").with_primary_label(Span::new(tab_id, 2, 6), "");
        assert!(
            tab_diag
                .render(&map)
                .ends_with("1 | \t\tqreg q[1];\n  | \t\t^^^^\n")
        );

        let esc_src = "\u{1b}[31mx\u{9b}y";
        let esc_id = map.add_file("e\u{1b}f.qasm", esc_src).unwrap();
        let x_off = esc_src.find('x').unwrap() as u32;
        let esc_diag = Diagnostic::error("bad\u{1b}[0m")
            .with_code("Q2\u{0}X")
            .with_primary_label(Span::new(esc_id, x_off, x_off + 1), "lbl\u{1b}")
            .with_secondary_label(Span::new(esc_id, 0, 1), "esc")
            .with_note("note\u{9b}");
        let rendered = esc_diag.render(&map);
        assert!(
            !rendered
                .chars()
                .any(|c| c.is_control() && c != '\n' && c != '\t'),
            "rendered output contained raw control character: {rendered:?}"
        );
        assert!(rendered.contains("1 | \\u{1b}[31mx\\u{9b}y\n  |           ^ lbl\\u{1b}\n"));
        assert!(rendered.contains("1 | \\u{1b}[31mx\\u{9b}y\n  | ------ esc\n"));

        let bidi_src = "a\u{202e}b";
        let bidi_id = map.add_file("b\u{2066}i.qasm", bidi_src).unwrap();
        let b_off = bidi_src.find('b').unwrap() as u32;
        let bidi_diag = Diagnostic::error("msg\u{202e}end")
            .with_primary_label(Span::new(bidi_id, b_off, b_off + 1), "lbl\u{200f}")
            .with_note("note\u{061c}");
        let bidi_rendered = bidi_diag.render(&map);
        for ch in ['\u{202e}', '\u{2066}', '\u{200f}', '\u{061c}'] {
            assert!(
                !bidi_rendered.contains(ch),
                "raw BiDi char escaped: {bidi_rendered:?}"
            );
        }
        assert!(bidi_rendered.contains("1 | a\\u{202e}b\n  |          ^ lbl\\u{200f}\n"));
    }

    fn strip_ansi(s: &str) -> String {
        let mut out = String::with_capacity(s.len());
        let mut chars = s.chars().peekable();
        while let Some(c) = chars.next() {
            if c == '\x1b' && chars.peek() == Some(&'[') {
                chars.next();
                for ch in chars.by_ref() {
                    if ch == 'm' {
                        break;
                    }
                }
            } else {
                out.push(c);
            }
        }
        out
    }

    #[test]
    fn render_options_presets_setters_and_clamping() {
        assert_eq!(RenderOptions::default(), RenderOptions::plain());
        let plain = RenderOptions::plain();
        assert!(!plain.color);
        assert_eq!(plain.context_lines, 0);
        assert_eq!(plain.tab_width, None);
        assert_eq!(plain.max_line_chars, None);
        assert!(!plain.multiline_spans);
        assert!(!plain.group_labels);
        assert!(!plain.summary);

        let rich = RenderOptions::rich();
        assert!(!rich.color);
        assert_eq!(rich.context_lines, 1);
        assert_eq!(rich.tab_width, Some(RenderOptions::DEFAULT_TAB_WIDTH));
        assert_eq!(
            rich.max_line_chars,
            Some(RenderOptions::DEFAULT_MAX_LINE_CHARS)
        );
        assert!(rich.multiline_spans);
        assert!(rich.group_labels);
        assert!(!rich.summary);

        let term = RenderOptions::terminal();
        assert_eq!(term, rich.with_color(true).with_summary(true));

        let custom = RenderOptions::plain()
            .with_color(true)
            .with_context_lines(3)
            .with_tab_width(Some(0))
            .with_max_line_chars(Some(5))
            .with_multiline_spans(true)
            .with_max_multiline_span_lines(1)
            .with_group_labels(true)
            .with_summary(true);
        assert_eq!(custom.effective_tab_width(), None);
        assert_eq!(
            custom.effective_max_line_chars(),
            Some(RenderOptions::MIN_MAX_LINE_CHARS)
        );
        assert_eq!(custom.effective_max_multiline_lines(), 2);
        assert_eq!(
            RenderOptions::plain()
                .with_tab_width(Some(usize::MAX))
                .effective_tab_width(),
            Some(RenderOptions::MAX_TAB_WIDTH)
        );
    }

    #[test]
    fn render_context_lines_and_gutter_growth() {
        let mut map = SourceMap::new();
        let src = "l1\nl2\nl3\nl4\nl5\nl6\nl7\nl8\nqreg q[0];\nh q[0];\n";
        let id = map.add_file("ctx.qasm", src).unwrap();
        let off = src.find("q[0]").unwrap() as u32;
        let d = Diagnostic::error("bad index")
            .with_code("Q2S007")
            .with_primary_label(Span::new(id, off, off + 4), "out of bounds");
        let opts = RenderOptions::plain().with_context_lines(1);
        let expected = "\
error[Q2S007]: bad index
  --> ctx.qasm:9:6
   |
 8 | l8
 9 | qreg q[0];
   |      ^^^^ out of bounds
10 | h q[0];
";
        assert_eq!(d.render_with(&map, &opts), expected);

        // Extreme context_lines clamps to file bounds without overflow.
        let huge = d.render_with(&map, &RenderOptions::plain().with_context_lines(usize::MAX));
        assert!(huge.contains(" 1 | l1\n"));
        assert!(huge.contains("10 | h q[0];\n"));
    }

    #[test]
    fn render_tab_expansion_aligns_columns_and_underlines_tabs() {
        let mut map = SourceMap::new();
        let id = map.add_file("t.qasm", "ab\tx;\n\tqreg q[1];").unwrap();
        let d_x = Diagnostic::error("after tab").with_primary_label(Span::new(id, 3, 4), "here");
        let opts = RenderOptions::plain().with_tab_width(Some(4));
        assert_eq!(
            d_x.render_with(&map, &opts),
            "\
error: after tab
 --> t.qasm:1:4
  |
1 | ab  x;
  |     ^ here
"
        );

        // Highlighting the tab character itself underlines its full expanded width.
        let d_tab = Diagnostic::warning("tab").with_primary_label(Span::new(id, 6, 7), "indent");
        assert_eq!(
            d_tab.render_with(&map, &opts),
            "\
warning: tab
 --> t.qasm:2:1
  |
2 |     qreg q[1];
  | ^^^^ indent
"
        );

        // `Some(0)` falls back to preserving raw `\t`.
        let d_raw = Diagnostic::error("raw").with_primary_label(Span::new(id, 7, 11), "");
        assert!(
            d_raw
                .render_with(&map, &RenderOptions::plain().with_tab_width(Some(0)))
                .ends_with("2 | \tqreg q[1];\n  | \t^^^^\n")
        );
    }

    #[test]
    fn render_multiline_spans_and_elision() {
        let mut map = SourceMap::new();
        let src = "OPENQASM 2.0;\ngate bad a {\n    measure a -> c;\n  }\nqreg q[1];\n";
        let id = map.add_file("ml.qasm", src).unwrap();
        let start = src.find("gate").unwrap() as u32;
        let end = (src.find("  }\n").unwrap() + 4) as u32; // includes trailing `\n`
        let d = Diagnostic::error("invalid gate")
            .with_code("Q2P011")
            .with_primary_label(Span::new(id, start, end), "declared here");
        let opts = RenderOptions::plain().with_multiline_spans(true);
        let expected = "\
error[Q2P011]: invalid gate
 --> ml.qasm:2:1
  |
2 | gate bad a {
  | ^^^^^^^^^^^^
3 |     measure a -> c;
  |     ^^^^^^^^^^^^^^^
4 |   }
  |   ^ declared here
";
        assert_eq!(d.render_with(&map, &opts), expected);

        // Large 200-line span elides middle lines without iterating all 200 lines.
        let mut big = String::new();
        for i in 1..=200 {
            big.push_str(&format!("  line_{i};\n"));
        }
        let big_id = map.add_file("big.qasm", &big).unwrap();
        let big_d = Diagnostic::error("huge")
            .with_primary_label(Span::new(big_id, 2, big.len() as u32), "spans all");
        let elided = big_d.render_with(
            &map,
            &RenderOptions::plain()
                .with_multiline_spans(true)
                .with_max_multiline_span_lines(4),
        );
        assert!(elided.contains("  1 |   line_1;\n"));
        assert!(elided.contains("  2 |   line_2;\n"));
        assert!(elided.contains("    ...\n"));
        assert!(elided.contains("199 |   line_199;\n"));
        assert!(elided.contains("200 |   line_200;\n"));
        assert!(elided.contains("^^^^^^^^^ spans all\n"));
        assert!(!elided.contains("line_100"));

        // Span ending on a blank line (`a\n\nb` -> `0..3`) underlines the blank line.
        let blank_id = map.add_file("blank.qasm", "a\n\nb").unwrap();
        let blank_d =
            Diagnostic::warning("blank").with_primary_label(Span::new(blank_id, 0, 3), "ends");
        assert_eq!(
            blank_d.render_with(&map, &opts),
            "\
warning: blank
 --> blank.qasm:1:1
  |
1 | a
  | ^
2 | 
  | ^ ends
"
        );
    }

    #[test]
    fn render_grouped_labels_same_line_same_file_and_cross_file() {
        let mut map = SourceMap::new();
        let main_src = "\
OPENQASM 2.0;
qreg q[2];
cx q[0], q[0];
h q[0];
x q[0];
y q[0];
z q[0];
qreg q[3];
";
        let inc_src = "gate foo a { U(0,0,0) a; }\n";
        let main_id = map.add_file("main.qasm", main_src).unwrap();
        let inc_id = map.add_file("inc.inc", inc_src).unwrap();

        // Same-line primary + secondary labels print the source line once.
        let first_q0 = main_src.find("q[0]").unwrap() as u32;
        let second_q0 = main_src.rfind("q[0]").unwrap() as u32;
        // Pick the second q[0] on line 3.
        let line3_start = main_src.find("cx ").unwrap();
        let second_on_l3 =
            (line3_start + main_src[line3_start..].find(", q[0]").unwrap() + 2) as u32;
        assert_ne!(first_q0, second_on_l3);
        let _ = second_q0;
        let dup_q = Diagnostic::error("duplicate qubit argument `q[0]`")
            .with_code("Q2S011")
            .with_secondary_label(
                Span::new(main_id, first_q0, first_q0 + 4),
                "first used here",
            )
            .with_primary_label(
                Span::new(main_id, second_on_l3, second_on_l3 + 4),
                "duplicate",
            );
        let same_line = dup_q.render_with(&map, &RenderOptions::rich().with_context_lines(0));
        assert_eq!(
            same_line,
            "\
error[Q2S011]: duplicate qubit argument `q[0]`
 --> main.qasm:3:10
  |
3 | cx q[0], q[0];
  |          ^^^^ duplicate
  |    ---- first used here
"
        );

        // Same file distant lines + secondary file + unresolved label.
        let q1 = main_src.find("qreg q[2]").unwrap() as u32 + 5;
        let q2 = main_src.find("qreg q[3]").unwrap() as u32 + 5;
        let redecl = Diagnostic::error("duplicate declaration of `q`")
            .with_code("Q2S002")
            .with_secondary_label(Span::new(main_id, q1, q1 + 1), "first declared here")
            .with_primary_label(Span::new(main_id, q2, q2 + 1), "redeclared here")
            .with_secondary_label(Span::new(inc_id, 5, 8), "related include")
            .with_secondary_label(Span::DUMMY, "synthetic context")
            .with_note("names share one global namespace");
        let grouped = redecl.render_with(&map, &RenderOptions::rich());
        let expected = "\
error[Q2S002]: duplicate declaration of `q`
 --> main.qasm:8:6
  |
1 | OPENQASM 2.0;
2 | qreg q[2];
  |      - first declared here
3 | cx q[0], q[0];
  ...
7 | z q[0];
8 | qreg q[3];
  |      ^ redeclared here
 ::: inc.inc:1:6
  |
1 | gate foo a { U(0,0,0) a; }
  |      --- related include
  = synthetic context
  |
  = note: names share one global namespace
";
        assert_eq!(grouped, expected);
    }

    #[test]
    fn render_long_line_windowing_and_far_apart_same_line_labels() {
        let mut map = SourceMap::new();
        let mut line = String::new();
        line.push_str("alpha ");
        line.push_str(&"x".repeat(100));
        let mid_start = line.len() as u32;
        line.push_str("TARGET");
        let mid_end = line.len() as u32;
        line.push_str(&"y".repeat(100));
        let end_start = line.len() as u32;
        line.push_str("TAIL");
        let end_end = line.len() as u32;
        let id = map.add_file("wide.qasm", &line).unwrap();

        let opts = RenderOptions::plain().with_max_line_chars(Some(40));

        // Middle target shows both ellipses and aligns carets directly underneath `TARGET`.
        let mid_d =
            Diagnostic::error("mid").with_primary_label(Span::new(id, mid_start, mid_end), "here");
        let mid_out = mid_d.render_with(&map, &opts);
        let mid_lines: Vec<&str> = mid_out.lines().collect();
        let src_row = mid_lines[3].strip_prefix("1 | ").unwrap();
        let ann_row = mid_lines[4].strip_prefix("  | ").unwrap();
        assert!(src_row.starts_with("..."));
        assert!(src_row.ends_with("..."));
        assert!(src_row.chars().count() <= 40);
        let target_col = src_row.find("TARGET").unwrap();
        let caret_col = ann_row.find("^^^^^^").unwrap();
        assert_eq!(target_col, caret_col);

        // Tail target at EOF shows left ellipsis only and aligns with `TAIL`.
        let tail_d =
            Diagnostic::error("tail").with_primary_label(Span::new(id, end_start, end_end), "");
        let tail_out = tail_d.render_with(&map, &opts);
        let tail_lines: Vec<&str> = tail_out.lines().collect();
        let tail_src = tail_lines[3].strip_prefix("1 | ").unwrap();
        let tail_ann = tail_lines[4].strip_prefix("  | ").unwrap();
        assert!(tail_src.starts_with("..."));
        assert!(!tail_src.ends_with("..."));
        assert_eq!(
            tail_src.find("TAIL").unwrap(),
            tail_ann.find("^^^^").unwrap()
        );

        // Two far-apart labels on the same long line in grouped mode each get a focused window.
        let both_d = Diagnostic::error("both")
            .with_primary_label(Span::new(id, 0, 5), "start")
            .with_secondary_label(Span::new(id, end_start, end_end), "end");
        let both_out = both_d.render_with(&map, &opts.with_group_labels(true));
        assert!(both_out.contains("alpha"));
        assert!(both_out.contains("^^^^^ start"));
        assert!(both_out.contains("TAIL"));
        assert!(both_out.contains("---- end"));
    }

    #[test]
    fn render_ansi_color_matches_plain_when_stripped_and_sanitizes_untrusted_escapes() {
        let mut map = SourceMap::new();
        let id = map
            .add_file("c\u{1b}f.qasm", "qreg q[1];\n\u{1b}[31mfoo\u{202e} q[0];\n")
            .unwrap();
        let d = Diagnostic::warning("bad\u{1b}[0m\nline two")
            .with_code("Q2W\u{1b}1")
            .with_primary_label(Span::new(id, 11, 20), "primary\ncontinued")
            .with_secondary_label(Span::new(id, 5, 6), "secondary")
            .with_note("first note line\nsecond note line");

        let plain_rich = d.render_with(&map, &RenderOptions::rich());
        let color_rich = d.render_with(&map, &RenderOptions::rich().with_color(true));

        assert!(!plain_rich.contains('\x1b'));
        assert!(color_rich.contains("\x1b[1;33m"));
        assert!(color_rich.contains("\x1b[1;34m"));
        assert!(color_rich.contains("\x1b[0m"));
        assert_eq!(strip_ansi(&color_rich), plain_rich);
        // Untrusted escape sequences are still escaped as literal `\u{...}` text.
        assert!(color_rich.contains("\\u{1b}"));
        assert!(color_rich.contains("\\u{202e}"));
        // Multiline message, label message, and note stay indented cleanly.
        assert!(plain_rich.contains("warning[Q2W\\u{1b}1]: bad\\u{1b}[0m\n  line two\n"));
        assert!(plain_rich.contains("  = note: first note line\n          second note line\n"));
    }

    #[test]
    fn render_batch_separators_and_summary() {
        let mut map = SourceMap::new();
        let id = map.add_file("b.qasm", "qreg q[1];\nh q[1];\n").unwrap();

        assert_eq!(
            render_diagnostics_with(&[], &map, &RenderOptions::terminal()),
            ""
        );

        let e1 = Diagnostic::error("err one")
            .with_code("Q2S007")
            .with_primary_label(Span::new(id, 13, 17), "oob");
        let w1 = Diagnostic::warning("warn one")
            .with_code("Q2S016")
            .with_primary_label(Span::new(id, 5, 6), "dup");
        let n1 = Diagnostic::note("info one");

        let single = render_diagnostics_with(
            std::slice::from_ref(&e1),
            &map,
            &RenderOptions::plain().with_summary(true),
        );
        assert!(single.ends_with("\nerror: 1 error emitted\n"));

        let batch = render_diagnostics_with(
            &[e1.clone(), e1.clone(), w1.clone(), n1.clone()],
            &map,
            &RenderOptions::plain().with_summary(true),
        );
        assert!(batch.ends_with("\nerror: 2 errors, 1 warning, 1 note emitted\n"));
        assert_eq!(batch.matches("error[Q2S007]").count(), 2);

        let warns = render_diagnostics_with(
            &[w1.clone(), w1],
            &map,
            &RenderOptions::plain().with_summary(true),
        );
        assert!(warns.ends_with("\nwarning: 2 warnings emitted\n"));

        let notes =
            render_diagnostics_with(&[n1], &map, &RenderOptions::plain().with_summary(true));
        assert!(notes.ends_with("\nnote: 1 note emitted\n"));

        let mut streamed = String::new();
        write_diagnostics_with(&mut streamed, &[e1], &map, &RenderOptions::terminal()).unwrap();
        assert_eq!(
            streamed,
            render_diagnostics_with(
                &[Diagnostic::error("err one")
                    .with_code("Q2S007")
                    .with_primary_label(Span::new(id, 13, 17), "oob")],
                &map,
                &RenderOptions::terminal(),
            )
        );
    }
}
