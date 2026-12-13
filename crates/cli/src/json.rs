//! Hand-written zero-dependency bounded RFC 8259 JSON v1 serializer.

use std::collections::HashMap;
use std::fmt::{self, Write as _};
use std::io::Write;

use qasmkit_common::{Diagnostic, LabelStyle, LineCol, SourceFile, SourceId, SourceMap};

use crate::error::ExitStatus;
use crate::output::{BoundedString, OutputBudgetError, write_stdout_parts};

/// JSON v1 schema version emitted in every `--format json` envelope.
pub const SCHEMA_VERSION: u32 = 1;

const HEX_LOWER: &[u8; 16] = b"0123456789abcdef";

// At most one checkpoint per complete KiB of referenced source. Keep these
// across diagnostics, including when labels jump backwards or between files.
const COLUMN_STRIDE: usize = 1024;

#[derive(Default)]
struct DiagnosticPositions {
    files: HashMap<SourceId, Vec<LineCol>>,
}

impl DiagnosticPositions {
    // The caller has validated the span with SourceFile::slice.
    fn lookup(
        &mut self,
        file: &SourceFile,
        offset: u32,
    ) -> Result<Option<LineCol>, OutputBudgetError> {
        let block = offset as usize / COLUMN_STRIDE;
        if block == 0 {
            return Ok(file.line_col(offset));
        }
        if !self.files.contains_key(&file.id()) {
            self.files
                .try_reserve(1)
                .map_err(|_| OutputBudgetError::AllocationFailed)?;
        }
        let points = self.files.entry(file.id()).or_default();
        points
            .try_reserve(block.saturating_sub(points.len()))
            .map_err(|_| OutputBudgetError::AllocationFailed)?;
        let boundary = |i: usize| file.text().floor_char_boundary(i * COLUMN_STRIDE);
        let position = |i: usize, end: usize, points: &[LineCol]| {
            let tail = file.text().get(boundary(i)..end)?;
            // Delegate line breaks (including positions inside CRLF) to the
            // source map. The new line's prefix fits within this block.
            if i == 0 || tail.contains(['\r', '\n']) {
                return file.line_col(end as u32);
            }
            let base = points[i - 1];
            Some(LineCol {
                line: base.line,
                column: base.column.checked_add(tail.chars().count() as u32)?,
            })
        };
        while points.len() < block {
            let i = points.len();
            let Some(point) = position(i, boundary(i + 1), points) else {
                return Ok(None);
            };
            points.push(point);
        }
        Ok(position(block, offset as usize, points))
    }
}

/// Bounded RFC 8259 JSON writer backed by [`BoundedString`].
pub struct JsonWriter {
    out: BoundedString,
}

impl JsonWriter {
    /// Creates an empty JSON writer capped at `max_bytes` UTF-8 bytes.
    pub const fn new(max_bytes: usize) -> Self {
        Self {
            out: BoundedString::new(max_bytes),
        }
    }

    /// Returns the number of UTF-8 bytes written so far.
    pub fn len(&self) -> usize {
        self.out.len()
    }

    /// Appends raw pre-validated JSON syntax tokens (such as `{`, `}`, `,`, `:`, `\n`).
    pub fn write_raw(&mut self, s: &str) -> Result<(), OutputBudgetError> {
        self.out.push_str(s)
    }

    /// Writes a JSON boolean literal (`true` or `false`).
    pub fn write_bool(&mut self, value: bool) -> Result<(), OutputBudgetError> {
        self.out.push_str(if value { "true" } else { "false" })
    }

    /// Writes the JSON `null` literal.
    pub fn write_null(&mut self) -> Result<(), OutputBudgetError> {
        self.out.push_str("null")
    }

    /// Writes an unsigned 32-bit integer as a JSON number.
    pub fn write_u32(&mut self, value: u32) -> Result<(), OutputBudgetError> {
        let _ = write!(self.out, "{value}");
        self.out.check_error()
    }

    /// Writes an unsigned 64-bit integer as a JSON number.
    pub fn write_u64(&mut self, value: u64) -> Result<(), OutputBudgetError> {
        let _ = write!(self.out, "{value}");
        self.out.check_error()
    }

    /// Writes a `usize` integer as a JSON number.
    pub fn write_usize(&mut self, value: usize) -> Result<(), OutputBudgetError> {
        let _ = write!(self.out, "{value}");
        self.out.check_error()
    }

    /// Writes an unsigned 64-bit integer as a decimal JSON string (preserving full u64 precision).
    pub fn write_u64_string(&mut self, value: u64) -> Result<(), OutputBudgetError> {
        let _ = write!(self.out, "\"{value}\"");
        self.out.check_error()
    }

    /// Writes an ASCII-only `Display` value (such as a `BitString` of `'0'`/`'1'`) as a JSON string
    /// without allocating an intermediate buffer.
    pub fn write_quoted_ascii_display(
        &mut self,
        value: &impl fmt::Display,
    ) -> Result<(), OutputBudgetError> {
        self.out.push_str("\"")?;
        let _ = write!(self.out, "{value}");
        self.out.check_error()?;
        self.out.push_str("\"")
    }

    /// Writes an RFC 8259 escaped UTF-8 JSON string literal.
    pub fn write_str(&mut self, s: &str) -> Result<(), OutputBudgetError> {
        self.out.push_str("\"")?;
        let bytes = s.as_bytes();
        let mut start = 0usize;
        for (i, &b) in bytes.iter().enumerate() {
            let escaped: Option<&str> = match b {
                b'"' => Some("\\\""),
                b'\\' => Some("\\\\"),
                0x08 => Some("\\b"),
                0x0c => Some("\\f"),
                b'\n' => Some("\\n"),
                b'\r' => Some("\\r"),
                b'\t' => Some("\\t"),
                0x00..=0x1f => None,
                _ => continue,
            };
            if start < i {
                self.out.push_str(&s[start..i])?;
            }
            if let Some(esc) = escaped {
                self.out.push_str(esc)?;
            } else {
                let buf = [
                    b'\\',
                    b'u',
                    b'0',
                    b'0',
                    HEX_LOWER[(b >> 4) as usize],
                    HEX_LOWER[(b & 0x0f) as usize],
                ];
                // All 6 bytes are guaranteed ASCII.
                if let Ok(esc_str) = std::str::from_utf8(&buf) {
                    self.out.push_str(esc_str)?;
                } else {
                    self.out.push_str("\\u0000")?;
                }
            }
            start = i + 1;
        }
        if start < s.len() {
            self.out.push_str(&s[start..])?;
        }
        self.out.push_str("\"")
    }

    /// Writes a JSON string if `Some`, or `null` if `None`.
    pub fn write_opt_str(&mut self, value: Option<&str>) -> Result<(), OutputBudgetError> {
        match value {
            Some(s) => self.write_str(s),
            None => self.write_null(),
        }
    }

    /// Writes an object field separator (if needed), quoted key, and colon.
    pub fn write_key(&mut self, first: &mut bool, key: &str) -> Result<(), OutputBudgetError> {
        if !*first {
            self.write_raw(",")?;
        }
        *first = false;
        self.write_str(key)?;
        self.write_raw(":")
    }

    /// Writes a JSON object `{ ... }` populated by `body`.
    pub fn write_object<F>(&mut self, body: F) -> Result<(), OutputBudgetError>
    where
        F: FnOnce(&mut Self) -> Result<(), OutputBudgetError>,
    {
        self.write_raw("{")?;
        body(self)?;
        self.write_raw("}")
    }

    /// Writes a JSON array `[ ... ]` populated by `body`.
    pub fn write_array<F>(&mut self, body: F) -> Result<(), OutputBudgetError>
    where
        F: FnOnce(&mut Self) -> Result<(), OutputBudgetError>,
    {
        self.write_raw("[")?;
        body(self)?;
        self.write_raw("]")
    }

    /// Serializes a slice of [`Diagnostic`]s in JSON v1 format.
    ///
    /// Labels with synthetic, unregistered, or invalid UTF-8 spans are omitted rather than
    /// fabricating line/column numbers. Empty label messages serialize as `null`.
    pub fn write_diagnostics(
        &mut self,
        diagnostics: &[Diagnostic],
        sources: &SourceMap,
    ) -> Result<(), OutputBudgetError> {
        let mut positions = DiagnosticPositions::default();
        self.write_array(|w| {
            for (idx, diag) in diagnostics.iter().enumerate() {
                if idx > 0 {
                    w.write_raw(",")?;
                }
                w.write_diagnostic(diag, sources, &mut positions)?;
            }
            Ok(())
        })
    }

    fn write_diagnostic(
        &mut self,
        diag: &Diagnostic,
        sources: &SourceMap,
        positions: &mut DiagnosticPositions,
    ) -> Result<(), OutputBudgetError> {
        self.write_object(|w| {
            let mut first = true;
            w.write_key(&mut first, "severity")?;
            w.write_str(diag.severity.as_str())?;

            w.write_key(&mut first, "code")?;
            w.write_opt_str(diag.code.as_deref())?;

            w.write_key(&mut first, "message")?;
            w.write_str(&diag.message)?;

            w.write_key(&mut first, "labels")?;
            w.write_array(|w| {
                let mut wrote_label = false;
                for label in &diag.labels {
                    if label.span.source.is_synthetic() {
                        continue;
                    }
                    let Some(file) = sources.get(label.span.source) else {
                        continue;
                    };
                    if file.slice(label.span).is_none() {
                        continue;
                    }
                    let Some(lc) = positions.lookup(file, label.span.start)? else {
                        continue;
                    };
                    if wrote_label {
                        w.write_raw(",")?;
                    }
                    wrote_label = true;
                    w.write_object(|w| {
                        let mut lf = true;
                        w.write_key(&mut lf, "file")?;
                        w.write_str(file.name())?;

                        w.write_key(&mut lf, "style")?;
                        w.write_str(match label.style {
                            LabelStyle::Primary => "primary",
                            LabelStyle::Secondary => "secondary",
                        })?;

                        w.write_key(&mut lf, "message")?;
                        let msg = label.message.as_deref().filter(|m| !m.is_empty());
                        w.write_opt_str(msg)?;

                        w.write_key(&mut lf, "start_byte")?;
                        w.write_u32(label.span.start)?;

                        w.write_key(&mut lf, "end_byte")?;
                        w.write_u32(label.span.end)?;

                        w.write_key(&mut lf, "line")?;
                        w.write_u32(lc.line)?;

                        w.write_key(&mut lf, "column")?;
                        w.write_u32(lc.column)
                    })?;
                }
                Ok(())
            })?;

            w.write_key(&mut first, "notes")?;
            w.write_array(|w| {
                for (i, note) in diag.notes.iter().enumerate() {
                    if i > 0 {
                        w.write_raw(",")?;
                    }
                    w.write_str(note)?;
                }
                Ok(())
            })
        })
    }

    /// Writes a single per-input JSON v1 result item.
    pub fn write_result_item<F>(
        &mut self,
        input: &str,
        ok: bool,
        diagnostics: &[Diagnostic],
        sources: &SourceMap,
        write_data: F,
    ) -> Result<(), OutputBudgetError>
    where
        F: FnOnce(&mut Self) -> Result<(), OutputBudgetError>,
    {
        self.write_object(|w| {
            let mut first = true;
            w.write_key(&mut first, "input")?;
            w.write_str(input)?;

            w.write_key(&mut first, "ok")?;
            w.write_bool(ok)?;

            w.write_key(&mut first, "diagnostics")?;
            w.write_diagnostics(diagnostics, sources)?;

            w.write_key(&mut first, "data")?;
            write_data(w)
        })
    }

    /// Finishes the buffer, returning the accumulated JSON without a trailing newline.
    pub fn into_string(self) -> Result<String, OutputBudgetError> {
        self.out.into_string()
    }

    /// Appends the required trailing LF and returns the completed JSON document.
    pub fn finish_line(mut self) -> Result<String, OutputBudgetError> {
        self.write_raw("\n")?;
        self.out.into_string()
    }
}

/// Encodes a complete single-input JSON v1 envelope (with trailing newline) within `max_bytes`.
#[allow(clippy::too_many_arguments)]
pub fn encode_single_result<F>(
    command: &str,
    input: &str,
    ok: bool,
    diagnostics: &[Diagnostic],
    sources: &SourceMap,
    max_bytes: usize,
    write_data: F,
) -> Result<String, OutputBudgetError>
where
    F: FnOnce(&mut JsonWriter) -> Result<(), OutputBudgetError>,
{
    let mut w = JsonWriter::new(max_bytes);
    w.write_object(|w| {
        let mut first = true;
        w.write_key(&mut first, "schema_version")?;
        w.write_u32(SCHEMA_VERSION)?;

        w.write_key(&mut first, "command")?;
        w.write_str(command)?;

        w.write_key(&mut first, "ok")?;
        w.write_bool(ok)?;

        w.write_key(&mut first, "results")?;
        w.write_array(|w| w.write_result_item(input, ok, diagnostics, sources, write_data))
    })?;
    w.finish_line()
}

/// Bounded streaming accumulator for multi-input JSON v1 envelopes (used by `check --format json`).
///
/// Each input is encoded immediately into the bounded buffer so callers can drop source texts,
/// ASTs, and `SourceMap`s before moving to the next input.
pub struct JsonResultsBuffer {
    command: &'static str,
    max_bytes: usize,
    min_overhead: usize,
    items: JsonWriter,
    count: usize,
    all_ok: bool,
}

impl JsonResultsBuffer {
    /// Creates an empty bounded results accumulator for `command` capped at `max_bytes`.
    pub fn new(command: &'static str, max_bytes: usize) -> Result<Self, OutputBudgetError> {
        let prefix_true = envelope_prefix(command, true);
        let suffix = envelope_suffix();
        let min_overhead = prefix_true.len().saturating_add(suffix.len());
        if max_bytes < min_overhead {
            return Err(OutputBudgetError::TooLarge {
                limit: max_bytes,
                attempted: min_overhead,
            });
        }
        Ok(Self {
            command,
            max_bytes,
            min_overhead,
            items: JsonWriter::new(max_bytes - min_overhead),
            count: 0,
            all_ok: true,
        })
    }

    /// Appends one encoded input item, returning an exact [`OutputBudgetError`] if the full
    /// JSON envelope would exceed `max_bytes`.
    pub fn push_item<F>(
        &mut self,
        input: &str,
        ok: bool,
        diagnostics: &[Diagnostic],
        sources: &SourceMap,
        write_data: F,
    ) -> Result<(), OutputBudgetError>
    where
        F: FnOnce(&mut JsonWriter) -> Result<(), OutputBudgetError>,
    {
        self.all_ok &= ok;
        if self.count > 0 {
            self.items
                .write_raw(",")
                .map_err(|err| self.remap_budget_error(err))?;
        }
        self.items
            .write_result_item(input, ok, diagnostics, sources, write_data)
            .map_err(|err| self.remap_budget_error(err))?;
        self.count += 1;

        let total = self.current_total_bytes();
        if total > self.max_bytes {
            return Err(OutputBudgetError::TooLarge {
                limit: self.max_bytes,
                attempted: total,
            });
        }
        Ok(())
    }

    /// Writes the completed JSON v1 envelope to `stdout` without allocating a duplicate copy.
    pub fn write_to_stdout(
        self,
        stdout: &mut dyn Write,
        stderr: &mut dyn Write,
    ) -> Result<ExitStatus, OutputBudgetError> {
        let prefix = envelope_prefix(self.command, self.all_ok);
        let suffix = envelope_suffix();
        let overhead = self.overhead_for(self.all_ok);
        let max_bytes = self.max_bytes;
        let body = self
            .items
            .into_string()
            .map_err(|err| remap_error(err, max_bytes, overhead))?;
        let total = prefix
            .len()
            .saturating_add(body.len())
            .saturating_add(suffix.len());
        if total > max_bytes {
            return Err(OutputBudgetError::TooLarge {
                limit: max_bytes,
                attempted: total,
            });
        }
        Ok(write_stdout_parts(
            stdout,
            stderr,
            &[&prefix, &body, suffix],
        ))
    }

    fn overhead_for(&self, ok: bool) -> usize {
        if ok {
            self.min_overhead
        } else {
            // `"false"` is 1 byte longer than `"true"`.
            self.min_overhead.saturating_add(1)
        }
    }

    fn current_total_bytes(&self) -> usize {
        self.overhead_for(self.all_ok)
            .saturating_add(self.items.len())
    }

    fn remap_budget_error(&self, err: OutputBudgetError) -> OutputBudgetError {
        remap_error(err, self.max_bytes, self.overhead_for(self.all_ok))
    }
}

fn envelope_prefix(command: &str, ok: bool) -> String {
    let ok_lit = if ok { "true" } else { "false" };
    format!(
        "{{\"schema_version\":{SCHEMA_VERSION},\"command\":\"{command}\",\"ok\":{ok_lit},\"results\":["
    )
}

const fn envelope_suffix() -> &'static str {
    "]}\n"
}

fn remap_error(err: OutputBudgetError, max_bytes: usize, overhead: usize) -> OutputBudgetError {
    match err {
        OutputBudgetError::TooLarge { attempted, .. } => OutputBudgetError::TooLarge {
            limit: max_bytes,
            attempted: attempted.saturating_add(overhead),
        },
        OutputBudgetError::AllocationFailed => OutputBudgetError::AllocationFailed,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use qasmkit_common::{Label, Span};

    #[test]
    fn sparse_positions_match_source_map_across_blocks_and_files() {
        let mut sources = SourceMap::new();
        let prefix = "x".repeat(COLUMN_STRIDE - 1);
        let ids = [
            sources
                .add_file("a", format!("{prefix}😀{}", "中x".repeat(4096)))
                .unwrap(),
            sources
                .add_file("b", format!("{prefix}\r\nβ\rη\n{prefix}\r\n"))
                .unwrap(),
        ];
        let mut positions = DiagnosticPositions::default();
        for id in ids.into_iter().cycle().take(4) {
            let file = sources.get(id).unwrap();
            for offset in (0..=file.text().len()).rev() {
                if file.text().is_char_boundary(offset)
                    && (offset % COLUMN_STRIDE < 12
                        || offset % 97 == 0
                        || offset % COLUMN_STRIDE >= COLUMN_STRIDE - 2)
                {
                    assert_eq!(
                        positions.lookup(file, offset as u32).unwrap(),
                        file.line_col(offset as u32)
                    );
                }
            }
            assert_eq!(
                positions.files[&id].len(),
                file.text().len() / COLUMN_STRIDE
            );
        }
    }

    #[test]
    fn json_string_escaping_conforms_to_rfc8259_including_controls_and_unicode() {
        let mut w = JsonWriter::new(1024);
        w.write_str("a\"b\\c\x08\x0c\n\r\t\x00\x1b\x1f中文😀")
            .unwrap();
        assert_eq!(
            w.into_string().unwrap(),
            "\"a\\\"b\\\\c\\b\\f\\n\\r\\t\\u0000\\u001b\\u001f中文😀\""
        );
    }

    #[test]
    fn diagnostic_json_serializes_1_based_positions_utf8_offsets_null_empty_label_and_skips_invalid_spans()
     {
        let mut sources = SourceMap::new();
        // Line 1: "// 中文\n" -> 3 + 6 + 1 = 10 bytes.
        // Line 2: "qreg q[1];\n" -> `q` at byte 15..16, line 2, col 6.
        let file = sources
            .add_file("demo.qasm", "// 中文\nqreg q[1];\n")
            .unwrap();
        let valid_span = Span::new(file, 15, 16);
        let invalid_utf8_span = Span::new(file, 4, 5); // interior of '中'
        let oob_span = Span::new(file, 0, 999);

        let diag = Diagnostic::warning("sample warning")
            .with_code("Q2W001")
            .with_primary_label(valid_span, "") // empty label message must become null
            .with_label(Label::secondary(valid_span).with_message("ctx"))
            .with_primary_label(Span::DUMMY, "ignored synthetic")
            .with_secondary_label(invalid_utf8_span, "ignored mid-char")
            .with_secondary_label(oob_span, "ignored oob")
            .with_note("try this");

        let json = encode_single_result("check", "demo.qasm", true, &[diag], &sources, 4096, |w| {
            w.write_null()
        })
        .unwrap();

        assert!(json.ends_with('\n'));
        assert!(json.contains("\"schema_version\":1"));
        assert!(json.contains("\"command\":\"check\""));
        assert!(json.contains("\"severity\":\"warning\""));
        assert!(json.contains("\"code\":\"Q2W001\""));
        assert!(json.contains(
            "{\"file\":\"demo.qasm\",\"style\":\"primary\",\"message\":null,\"start_byte\":15,\"end_byte\":16,\"line\":2,\"column\":6}"
        ));
        assert!(json.contains(
            "{\"file\":\"demo.qasm\",\"style\":\"secondary\",\"message\":\"ctx\",\"start_byte\":15,\"end_byte\":16,\"line\":2,\"column\":6}"
        ));
        assert!(!json.contains("ignored synthetic"));
        assert!(!json.contains("ignored mid-char"));
        assert!(!json.contains("ignored oob"));
        assert!(json.contains("\"notes\":[\"try this\"]"));
    }

    #[test]
    fn json_results_buffer_enforces_exact_byte_boundary_for_true_and_false_envelopes() {
        let sources = SourceMap::new();
        let expected_ok = "{\"schema_version\":1,\"command\":\"check\",\"ok\":true,\"results\":[{\"input\":\"a.qasm\",\"ok\":true,\"diagnostics\":[],\"data\":null}]}\n";
        let exact_len = expected_ok.len();

        let mut buf = JsonResultsBuffer::new("check", exact_len).unwrap();
        buf.push_item("a.qasm", true, &[], &sources, |w| w.write_null())
            .unwrap();
        let mut out = Vec::new();
        let mut err = Vec::new();
        assert_eq!(buf.write_to_stdout(&mut out, &mut err), Ok(ExitStatus::Ok));
        assert_eq!(String::from_utf8(out).unwrap(), expected_ok);

        let mut over = JsonResultsBuffer::new("check", exact_len - 1).unwrap();
        let budget_err = over
            .push_item("a.qasm", true, &[], &sources, |w| w.write_null())
            .unwrap_err();
        assert!(matches!(
            budget_err,
            OutputBudgetError::TooLarge { limit, .. } if limit == exact_len - 1
        ));

        // Failure envelope has `"ok":false` (+1 byte longer than `"ok":true`).
        let expected_fail = "{\"schema_version\":1,\"command\":\"check\",\"ok\":false,\"results\":[{\"input\":\"a.qasm\",\"ok\":false,\"diagnostics\":[],\"data\":null}]}\n";
        let mut fail_exact = JsonResultsBuffer::new("check", expected_fail.len()).unwrap();
        fail_exact
            .push_item("a.qasm", false, &[], &sources, |w| w.write_null())
            .unwrap();
        let mut out = Vec::new();
        let mut err = Vec::new();
        assert_eq!(
            fail_exact.write_to_stdout(&mut out, &mut err),
            Ok(ExitStatus::Ok)
        );
        assert_eq!(String::from_utf8(out).unwrap(), expected_fail);

        let mut fail_one_short = JsonResultsBuffer::new("check", expected_fail.len() - 1).unwrap();
        let err = fail_one_short
            .push_item("a.qasm", false, &[], &sources, |w| w.write_null())
            .unwrap_err();
        assert_eq!(
            err,
            OutputBudgetError::TooLarge {
                limit: expected_fail.len() - 1,
                attempted: expected_fail.len(),
            }
        );
    }
}
