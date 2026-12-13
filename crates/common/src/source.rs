//! Source files and the source map used to resolve spans into positions.

use std::error::Error;
use std::fmt;

use crate::span::{LineCol, SourceId, Span, Utf16Position};

/// Error returned when a source file cannot be registered.
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SourceTooLargeError {
    /// The source text is longer than `u32::MAX` bytes.
    FileTooLarge {
        /// Display name of the rejected source file.
        name: String,
        /// Actual byte length of the rejected source text.
        len: usize,
    },
    /// No more source ids are available (the synthetic id is reserved).
    TooManyFiles,
}

impl fmt::Display for SourceTooLargeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::FileTooLarge { name, len } => write!(
                f,
                "source `{name}` is {len} bytes, exceeding the limit of {} bytes",
                u32::MAX
            ),
            Self::TooManyFiles => f.write_str("too many source files"),
        }
    }
}

impl Error for SourceTooLargeError {}

/// A single source file with precomputed line starts.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SourceFile {
    id: SourceId,
    name: String,
    text: String,
    line_starts: Vec<u32>,
    is_ascii: bool,
    /// Per-chunk `(byte_offset, scalar_col, utf16_col)` checkpoints within a line,
    /// populated only when `!is_ascii` and the file is large enough to benefit.
    checkpoints: Vec<(u32, u32, u32)>,
}

const CHECKPOINT_STRIDE: usize = 512;

impl SourceFile {
    /// Creates a source file, rejecting texts longer than `u32::MAX` bytes.
    pub fn new(
        id: SourceId,
        name: impl Into<String>,
        text: impl Into<String>,
    ) -> Result<Self, SourceTooLargeError> {
        let name = name.into();
        let text = text.into();
        if u32::try_from(text.len()).is_err() {
            return Err(SourceTooLargeError::FileTooLarge {
                name,
                len: text.len(),
            });
        }
        let mut line_starts = vec![0u32];
        let bytes = text.as_bytes();
        let mut is_ascii = true;
        let mut i = 0;
        // Every offset fits into `u32` because the length was checked above.
        // LF (`\n`), CRLF (`\r\n`), and bare CR (`\r`) all terminate a line.
        while i < bytes.len() {
            let b = bytes[i];
            if b >= 0x80 {
                is_ascii = false;
            }
            match b {
                b'\n' => {
                    i += 1;
                    line_starts.push(i as u32);
                }
                b'\r' => {
                    i += if bytes.get(i + 1) == Some(&b'\n') {
                        2
                    } else {
                        1
                    };
                    line_starts.push(i as u32);
                }
                _ => i += 1,
            }
        }
        let mut checkpoints = Vec::new();
        if !is_ascii && text.len() >= CHECKPOINT_STRIDE {
            let mut scalar_col = 0u32;
            let mut utf16_col = 0u32;
            let mut next_mark = CHECKPOINT_STRIDE;
            let mut line_idx = 0usize;
            for (offset, ch) in text.char_indices() {
                while line_idx + 1 < line_starts.len()
                    && offset >= line_starts[line_idx + 1] as usize
                {
                    line_idx += 1;
                    scalar_col = 0;
                    utf16_col = 0;
                    next_mark = (line_starts[line_idx] as usize).saturating_add(CHECKPOINT_STRIDE);
                }
                if offset >= next_mark {
                    checkpoints.push((offset as u32, scalar_col, utf16_col));
                    next_mark = offset.saturating_add(CHECKPOINT_STRIDE);
                }
                if ch != '\n' && ch != '\r' {
                    scalar_col = scalar_col.saturating_add(1);
                    utf16_col = utf16_col.saturating_add(ch.len_utf16() as u32);
                }
            }
        }
        Ok(Self {
            id,
            name,
            text,
            line_starts,
            is_ascii,
            checkpoints,
        })
    }

    /// Returns the id of this file.
    pub fn id(&self) -> SourceId {
        self.id
    }

    /// Returns the display name of this file.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// Returns the full source text.
    pub fn text(&self) -> &str {
        &self.text
    }

    /// Returns the number of lines (a trailing `\n`, `\r\n`, or `\r` starts a
    /// new, empty line).
    pub fn line_count(&self) -> usize {
        self.line_starts.len()
    }

    /// Returns the starting UTF-8 byte offset of the 0-based `line`.
    pub fn line_start(&self, line: usize) -> Option<u32> {
        self.line_starts.get(line).copied()
    }

    /// Returns the text of the 0-based `line`, without its `\r\n`, `\n`, or `\r`
    /// line terminator.
    pub fn line_text(&self, line: usize) -> Option<&str> {
        let start = *self.line_starts.get(line)? as usize;
        let end = match self.line_starts.get(line + 1) {
            Some(&next) => next as usize,
            None => return self.text.get(start..),
        };
        let raw = self.text.get(start..end)?;
        Some(
            raw.strip_suffix("\r\n")
                .or_else(|| raw.strip_suffix(['\n', '\r']))
                .unwrap_or(raw),
        )
    }

    /// Returns the byte [`Span`] covering the 0-based `line` without its line
    /// terminator, matching [`SourceFile::line_text`].
    pub fn line_span(&self, line: usize) -> Option<Span> {
        let start = self.line_start(line)?;
        let len = u32::try_from(self.line_text(line)?.len()).ok()?;
        let end = start.checked_add(len)?;
        Some(Span::new(self.id, start, end))
    }

    /// Converts a byte offset into a 1-based line and Unicode scalar column.
    ///
    /// Returns `None` if the offset is out of bounds or not on a char boundary.
    pub fn line_col(&self, byte_offset: u32) -> Option<LineCol> {
        let (line, prefix) = self.line_prefix(byte_offset)?;
        let column = if self.is_ascii {
            prefix.len() as u32
        } else {
            self.column_from_prefix(line, prefix, false)
        };
        Some(LineCol {
            line: u32::try_from(line).ok()?.checked_add(1)?,
            column: column.checked_add(1)?,
        })
    }

    /// Converts a byte offset into a 0-based line and UTF-16 code unit offset.
    ///
    /// Returns `None` if the offset is out of bounds or not on a char boundary.
    pub fn utf16_position(&self, byte_offset: u32) -> Option<Utf16Position> {
        let (line, prefix) = self.line_prefix(byte_offset)?;
        let character = if self.is_ascii {
            prefix.len() as u32
        } else {
            self.column_from_prefix(line, prefix, true)
        };
        Some(Utf16Position {
            line: u32::try_from(line).ok()?,
            character,
        })
    }

    fn column_from_prefix(&self, line: usize, prefix: &str, utf16: bool) -> u32 {
        let line_start = self.line_starts[line];
        let target_end = line_start.saturating_add(prefix.len() as u32);
        if !self.checkpoints.is_empty() {
            let idx = self
                .checkpoints
                .partition_point(|&(off, _, _)| off <= target_end);
            if idx > 0 {
                let (cp_off, cp_scalar, cp_utf16) = self.checkpoints[idx - 1];
                if cp_off >= line_start {
                    let rel = (cp_off - line_start) as usize;
                    let base = if utf16 { cp_utf16 } else { cp_scalar };
                    let tail = &prefix[rel..];
                    let extra = if utf16 {
                        count_columns(tail, |c| c.len_utf16() as u32)
                    } else {
                        count_columns(tail, |_| 1)
                    };
                    return base.saturating_add(extra);
                }
            }
        }
        if utf16 {
            count_columns(prefix, |c| c.len_utf16() as u32)
        } else {
            count_columns(prefix, |_| 1)
        }
    }

    /// Returns the text covered by `span`, validating source id, bounds and
    /// UTF-8 boundaries.
    pub fn slice(&self, span: Span) -> Option<&str> {
        if span.source != self.id {
            return None;
        }
        self.text.get(span.start as usize..span.end as usize)
    }

    /// Returns the 0-based line index and the visible line text preceding
    /// `byte_offset`. If `byte_offset` falls between `\r` and `\n` of a `\r\n`
    /// terminator, that trailing `\r` is stripped.
    pub(crate) fn line_prefix(&self, byte_offset: u32) -> Option<(usize, &str)> {
        let offset = byte_offset as usize;
        if offset > self.text.len() || !self.text.is_char_boundary(offset) {
            return None;
        }
        let line = match self.line_starts.binary_search(&byte_offset) {
            Ok(exact) => exact,
            Err(insert) => insert.checked_sub(1)?,
        };
        let start = *self.line_starts.get(line)? as usize;
        let raw = self.text.get(start..offset)?;
        // A bare `\r` always begins a new line in `line_starts`, so a trailing
        // `\r` here can only be the first byte of a `\r\n` terminator.
        Some((line, raw.strip_suffix('\r').unwrap_or(raw)))
    }
}

/// Sums `width` over the characters of a terminator-free line prefix.
fn count_columns(prefix: &str, width: impl Fn(char) -> u32) -> u32 {
    prefix
        .chars()
        .fold(0u32, |total, c| total.saturating_add(width(c)))
}

/// Collection of source files addressed by [`SourceId`].
///
/// # Examples
///
/// ```
/// use qasmkit_common::SourceMap;
///
/// let mut map = SourceMap::new();
/// let id = map.add_file("main.qasm", "OPENQASM 2.0;\nqreg q[1];\n").unwrap();
/// let span = map.line_span(id, 1).unwrap();
/// assert_eq!(map.slice(span), Some("qreg q[1];"));
/// assert_eq!(map.utf16_position(span).unwrap().line, 1);
/// ```
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SourceMap {
    files: Vec<SourceFile>,
}

impl SourceMap {
    /// Creates an empty source map.
    pub fn new() -> Self {
        Self::default()
    }

    /// Registers a file and returns its id. Ids are assigned from `0` upward.
    pub fn add_file(
        &mut self,
        display_name: impl Into<String>,
        text: impl Into<String>,
    ) -> Result<SourceId, SourceTooLargeError> {
        let raw = u32::try_from(self.files.len()).map_err(|_| SourceTooLargeError::TooManyFiles)?;
        let id = SourceId::new(raw);
        if id.is_synthetic() {
            return Err(SourceTooLargeError::TooManyFiles);
        }
        self.files.push(SourceFile::new(id, display_name, text)?);
        Ok(id)
    }

    /// Returns the file registered under `id`.
    pub fn get(&self, id: SourceId) -> Option<&SourceFile> {
        self.files.get(id.as_u32() as usize)
    }

    /// Returns all registered files in id order.
    pub fn files(&self) -> &[SourceFile] {
        &self.files
    }

    /// Iterates over all registered files in id order.
    pub fn iter(&self) -> std::slice::Iter<'_, SourceFile> {
        self.files.iter()
    }

    /// Returns the number of registered files.
    pub fn len(&self) -> usize {
        self.files.len()
    }

    /// Returns `true` if no file is registered.
    pub fn is_empty(&self) -> bool {
        self.files.is_empty()
    }

    /// Returns the byte [`Span`] covering the 0-based `line` (without its line
    /// terminator) of the file identified by `id`.
    pub fn line_span(&self, id: SourceId, line: usize) -> Option<Span> {
        self.get(id)?.line_span(line)
    }

    /// Returns the 1-based line/column of the start of `span`.
    pub fn line_col(&self, span: Span) -> Option<LineCol> {
        self.get(span.source)?.line_col(span.start)
    }

    /// Returns the 0-based UTF-16 position of the start of `span`.
    pub fn utf16_position(&self, span: Span) -> Option<Utf16Position> {
        self.get(span.source)?.utf16_position(span.start)
    }

    /// Returns the text covered by `span`.
    pub fn slice(&self, span: Span) -> Option<&str> {
        self.get(span.source)?.slice(span)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(text: &str) -> SourceFile {
        SourceFile::new(SourceId::ROOT, "test.qasm", text).unwrap()
    }

    fn lc(line: u32, column: u32) -> Option<LineCol> {
        Some(LineCol { line, column })
    }

    fn u16p(line: u32, character: u32) -> Option<Utf16Position> {
        Some(Utf16Position { line, character })
    }

    #[test]
    fn line_starts_and_line_text() {
        let f = file("ab\ncd\r\n\nlast");
        assert_eq!(f.line_count(), 4);
        assert_eq!(f.line_text(0), Some("ab"));
        assert_eq!(f.line_text(1), Some("cd"));
        assert_eq!(f.line_text(2), Some(""));
        assert_eq!(f.line_text(3), Some("last"));
        assert_eq!(f.line_text(4), None);
        assert_eq!(file("x\n").line_text(1), Some(""));
    }

    #[test]
    fn line_col_ascii_and_crlf() {
        let f = file("ab\r\ncd");
        assert_eq!(f.line_col(0), lc(1, 1));
        assert_eq!(f.line_col(1), lc(1, 2));
        assert_eq!(f.line_col(2), lc(1, 3)); // at '\r'
        assert_eq!(f.line_col(3), lc(1, 3)); // at '\n', '\r' ignored
        assert_eq!(f.line_col(4), lc(2, 1));
        assert_eq!(f.line_col(6), lc(2, 3)); // end of input
        assert_eq!(f.line_col(7), None);
        // A bare '\r' terminates a line (matching LSP line endings).
        let g = file("a\rb");
        assert_eq!(g.line_count(), 2);
        assert_eq!(g.line_text(0), Some("a"));
        assert_eq!(g.line_text(1), Some("b"));
        assert_eq!(g.line_col(1), lc(1, 2)); // at '\r'
        assert_eq!(g.line_col(2), lc(2, 1)); // at 'b'
        assert_eq!(g.utf16_position(2), u16p(1, 0));
        let trailing_cr = file("ab\r");
        assert_eq!(trailing_cr.line_count(), 2);
        assert_eq!(trailing_cr.line_text(0), Some("ab"));
        assert_eq!(trailing_cr.line_text(1), Some(""));
        assert_eq!(trailing_cr.line_col(3), lc(2, 1));
        let mixed = file("ab\r\r\nc\n\r");
        assert_eq!(mixed.line_count(), 5);
        assert_eq!(mixed.line_text(0), Some("ab"));
        assert_eq!(mixed.line_text(1), Some(""));
        assert_eq!(mixed.line_text(2), Some("c"));
        assert_eq!(mixed.line_text(3), Some(""));
        assert_eq!(mixed.line_text(4), Some(""));
    }

    #[test]
    fn line_col_multibyte() {
        // 'é' is 2 bytes / 1 UTF-16 unit; '😀' is 4 bytes / 2 UTF-16 units.
        let f = file("é😀x\n😀y");
        assert_eq!(f.line_col(2), lc(1, 2));
        assert_eq!(f.line_col(6), lc(1, 3));
        assert_eq!(f.utf16_position(6), u16p(0, 3));
        assert_eq!(f.utf16_position(7), u16p(0, 4)); // at '\n'
        assert_eq!(f.utf16_position(12), u16p(1, 2)); // at 'y'
        assert_eq!(f.line_col(12), lc(2, 2));
    }

    #[test]
    fn non_char_boundary_returns_none() {
        let f = file("é😀");
        assert_eq!(f.line_col(1), None);
        assert_eq!(f.utf16_position(3), None);
        assert_eq!(f.line_col(u32::MAX), None);
    }

    #[test]
    fn slice_validates_source_and_bounds() {
        let f = file("é😀x");
        assert_eq!(f.slice(Span::new(SourceId::ROOT, 0, 2)), Some("é"));
        assert_eq!(f.slice(Span::new(SourceId::ROOT, 0, 1)), None);
        assert_eq!(f.slice(Span::new(SourceId::ROOT, 6, 8)), None);
        assert_eq!(f.slice(Span::new(SourceId::new(1), 0, 2)), None);
        assert_eq!(f.slice(Span::DUMMY), None);
    }

    #[test]
    fn empty_file() {
        let f = file("");
        assert_eq!(f.line_count(), 1);
        assert_eq!(f.line_col(0), lc(1, 1));
        assert_eq!(f.utf16_position(0), u16p(0, 0));
        assert_eq!(f.line_text(0), Some(""));
    }

    #[test]
    fn source_map_assigns_sequential_ids() {
        let mut map = SourceMap::new();
        assert!(map.is_empty());
        let a = map.add_file("a.qasm", "OPENQASM 2.0;").unwrap();
        let b = map.add_file("b.inc", "\nqreg q[1];").unwrap();
        assert_eq!(a, SourceId::ROOT);
        assert_eq!(b, SourceId::new(1));
        assert_eq!(map.len(), 2);
        assert_eq!(map.get(b).map(SourceFile::name), Some("b.inc"));
        assert_eq!(map.get(SourceId::SYNTHETIC), None);
        let span = Span::new(b, 1, 5);
        assert_eq!(map.slice(span), Some("qreg"));
        assert_eq!(map.line_col(span), lc(2, 1));
        assert_eq!(map.utf16_position(span), u16p(1, 0));
        assert_eq!(map.line_col(Span::DUMMY), None);
    }

    #[test]
    fn positions_are_monotonic_and_reject_interior_utf8_bytes() {
        let text = "aé中😀\r\n\n\r\nx\ry\r\n";
        let f = file(text);
        let mut prev_lc = (1, 1);
        let mut prev_u16 = (0, 0);
        for offset in 0..=text.len() {
            let pos = offset as u32;
            if text.is_char_boundary(offset) {
                let lc = f.line_col(pos).unwrap();
                let u16p = f.utf16_position(pos).unwrap();
                assert!((lc.line, lc.column) >= prev_lc);
                assert!((u16p.line, u16p.character) >= prev_u16);
                assert_eq!(lc.line, u16p.line + 1);
                prev_lc = (lc.line, lc.column);
                prev_u16 = (u16p.line, u16p.character);
            } else {
                assert_eq!(f.line_col(pos), None);
                assert_eq!(f.utf16_position(pos), None);
            }
        }
        assert_eq!(f.line_text(0), Some("aé中😀"));
        assert_eq!(f.line_text(1), Some(""));
        assert_eq!(f.line_text(2), Some(""));
        assert_eq!(f.line_text(3), Some("x"));
        assert_eq!(f.line_text(4), Some("y"));
        assert_eq!(f.line_text(5), Some(""));
        assert_eq!(
            f.slice(Span {
                source: SourceId::ROOT,
                start: 3,
                end: 1,
            }),
            None
        );
    }

    #[test]
    fn line_start_line_span_and_source_map_iter() {
        let text = "aé\r\nb\rc\n";
        let mut map = SourceMap::new();
        let id = map.add_file("lines.qasm", text).unwrap();
        let f = map.get(id).unwrap();

        assert_eq!(f.line_count(), 4);
        assert_eq!(f.line_start(0), Some(0));
        assert_eq!(f.line_start(1), Some(5));
        assert_eq!(f.line_start(2), Some(7));
        assert_eq!(f.line_start(3), Some(9));
        assert_eq!(f.line_start(4), None);

        for line in 0..f.line_count() {
            let span = f.line_span(line).expect("in-bounds line span");
            assert_eq!(map.line_span(id, line), Some(span));
            assert_eq!(f.slice(span), f.line_text(line));
            assert_eq!(map.slice(span), f.line_text(line));
        }
        assert_eq!(f.line_span(4), None);
        assert_eq!(map.line_span(SourceId::SYNTHETIC, 0), None);

        let names: Vec<&str> = map.iter().map(SourceFile::name).collect();
        assert_eq!(names, ["lines.qasm"]);
    }

    #[test]
    fn long_single_line_ascii_and_unicode_positions_match_naive() {
        // Pure ASCII long line (uses O(1) fast path).
        let ascii = "cx q[0], q[1]; ".repeat(400);
        let f_ascii = SourceFile::new(SourceId::ROOT, "ascii.qasm", ascii.clone()).unwrap();
        for off in (0..=ascii.len()).step_by(97) {
            assert_eq!(
                f_ascii.utf16_position(off as u32),
                Some(Utf16Position {
                    line: 0,
                    character: off as u32
                })
            );
            assert_eq!(
                f_ascii.line_col(off as u32),
                Some(LineCol {
                    line: 1,
                    column: off as u32 + 1
                })
            );
        }

        // Mixed Unicode long line with 2-byte (`α`) and 4-byte (`🚀`, 2 UTF-16 units) chars
        // spanning multiple checkpoint strides, followed by a second line.
        let mut uni = "aα🚀b".repeat(300);
        uni.push('\n');
        uni.push_str(&"🚀βx".repeat(200));
        let f_uni = SourceFile::new(SourceId::ROOT, "uni.qasm", uni.clone()).unwrap();
        let mut line = 0u32;
        let mut scalar_col = 0u32;
        let mut utf16_col = 0u32;
        for (byte_off, ch) in uni.char_indices() {
            assert_eq!(
                f_uni.line_col(byte_off as u32),
                Some(LineCol {
                    line: line + 1,
                    column: scalar_col + 1
                }),
                "line_col mismatch at byte {byte_off}"
            );
            assert_eq!(
                f_uni.utf16_position(byte_off as u32),
                Some(Utf16Position {
                    line,
                    character: utf16_col
                }),
                "utf16_position mismatch at byte {byte_off}"
            );
            if ch == '\n' {
                line += 1;
                scalar_col = 0;
                utf16_col = 0;
            } else {
                scalar_col += 1;
                utf16_col += ch.len_utf16() as u32;
            }
        }
        assert_eq!(
            f_uni.utf16_position(uni.len() as u32),
            Some(Utf16Position {
                line,
                character: utf16_col
            })
        );
    }
}
