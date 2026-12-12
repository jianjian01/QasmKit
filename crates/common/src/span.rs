//! Source locations: file identities, byte spans and human/LSP positions.

/// Identity of a source file registered in a [`SourceMap`](crate::SourceMap).
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct SourceId(u32);

impl SourceId {
    /// Default source id used by standalone single-file parsing helpers.
    pub const ROOT: Self = Self(0);
    /// Sentinel source id reserved for synthetic nodes (e.g. produced by builders).
    pub const SYNTHETIC: Self = Self(u32::MAX);

    /// Creates a source id from its raw value.
    pub const fn new(raw: u32) -> Self {
        Self(raw)
    }

    /// Returns the raw value of this id.
    pub const fn as_u32(self) -> u32 {
        self.0
    }

    /// Returns `true` if this id is the synthetic sentinel.
    pub const fn is_synthetic(self) -> bool {
        self.0 == u32::MAX
    }
}

/// Half-open UTF-8 byte span `[start, end)` within a source file.
///
/// Use [`Span::new`] to construct an ordered span. Even if endpoints are
/// written out of order via struct literal syntax, methods such as
/// [`Span::len`], [`Span::is_empty`], [`Span::byte_range`], and [`Span::merge`]
/// never panic or underflow.
///
/// # Examples
///
/// ```
/// use qasmkit_common::{SourceId, Span};
///
/// let a = Span::new(SourceId::ROOT, 2, 5);
/// let b = Span::new(SourceId::ROOT, 7, 10);
/// assert_eq!(a.len(), 3);
/// assert_eq!(a.byte_range(), 2..5);
/// assert_eq!(a.merge(b), Some(Span::new(SourceId::ROOT, 2, 10)));
/// ```
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub struct Span {
    /// Identifier of the source file containing this span.
    pub source: SourceId,
    /// Inclusive starting UTF-8 byte offset.
    pub start: u32,
    /// Exclusive ending UTF-8 byte offset.
    pub end: u32,
}

impl Span {
    /// Placeholder span for synthetic nodes that have no source location.
    pub const DUMMY: Self = Self {
        source: SourceId::SYNTHETIC,
        start: 0,
        end: 0,
    };

    /// Creates a span; `start` and `end` are swapped if given out of order.
    pub const fn new(source: SourceId, start: u32, end: u32) -> Self {
        if start <= end {
            Self { source, start, end }
        } else {
            Self {
                source,
                start: end,
                end: start,
            }
        }
    }

    /// Returns the length of the span in bytes, or `0` if `start >= end`.
    pub const fn len(self) -> u32 {
        self.end.saturating_sub(self.start)
    }

    /// Returns `true` if the span covers no bytes (`start >= end`).
    pub const fn is_empty(self) -> bool {
        self.start >= self.end
    }

    /// Returns `true` if this span belongs to a synthetic source.
    pub const fn is_dummy(self) -> bool {
        self.source.is_synthetic()
    }

    /// Returns this span as a half-open `usize` byte range suitable for slicing.
    ///
    /// If `start > end`, returns an empty range `start..start` matching
    /// [`Span::len`] and [`Span::is_empty`].
    pub const fn byte_range(self) -> std::ops::Range<usize> {
        let start = self.start as usize;
        let end = if self.end >= self.start {
            self.end as usize
        } else {
            start
        };
        start..end
    }

    /// Returns the smallest ordered span covering both spans (normalizing
    /// reversed endpoints), or `None` if they belong to different sources.
    pub fn merge(self, other: Self) -> Option<Self> {
        if self.source != other.source {
            return None;
        }
        let a = Self::new(self.source, self.start, self.end);
        let b = Self::new(other.source, other.start, other.end);
        Some(Self {
            source: self.source,
            start: a.start.min(b.start),
            end: a.end.max(b.end),
        })
    }

    /// Like [`Span::merge`], but falls back to `self` when sources differ.
    pub fn merge_or_self(self, other: Self) -> Self {
        self.merge(other).unwrap_or(self)
    }
}

/// 1-based line and Unicode scalar column for human-facing diagnostics.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub struct LineCol {
    /// 1-based line number.
    pub line: u32,
    /// 1-based Unicode scalar value column within the line.
    pub column: u32,
}

impl LineCol {
    /// Creates a 1-based line and column position.
    pub const fn new(line: u32, column: u32) -> Self {
        Self { line, column }
    }
}

/// 0-based line and UTF-16 code unit offset for LSP integration.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub struct Utf16Position {
    /// 0-based line index.
    pub line: u32,
    /// 0-based UTF-16 code unit offset within the line.
    pub character: u32,
}

impl Utf16Position {
    /// Creates a 0-based LSP UTF-16 position.
    pub const fn new(line: u32, character: u32) -> Self {
        Self { line, character }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn root_and_synthetic_are_distinct() {
        assert_ne!(SourceId::ROOT, SourceId::SYNTHETIC);
        assert!(!SourceId::ROOT.is_synthetic());
        assert!(SourceId::SYNTHETIC.is_synthetic());
        assert!(Span::DUMMY.is_dummy());
        assert!(!Span::new(SourceId::ROOT, 0, 0).is_dummy());
    }

    #[test]
    fn source_id_round_trip() {
        assert_eq!(SourceId::new(7).as_u32(), 7);
    }

    #[test]
    fn new_normalizes_order() {
        let s = Span::new(SourceId::ROOT, 5, 2);
        assert_eq!((s.start, s.end), (2, 5));
        assert_eq!(s.len(), 3);
        assert!(!s.is_empty());
        assert!(Span::new(SourceId::ROOT, 4, 4).is_empty());
    }

    #[test]
    fn merge_same_source() {
        let a = Span::new(SourceId::ROOT, 2, 4);
        let b = Span::new(SourceId::ROOT, 8, 10);
        assert_eq!(a.merge(b), Some(Span::new(SourceId::ROOT, 2, 10)));
        assert_eq!(b.merge(a), Some(Span::new(SourceId::ROOT, 2, 10)));
        // Nested span.
        let c = Span::new(SourceId::ROOT, 3, 4);
        assert_eq!(a.merge(c), Some(a));
    }

    #[test]
    fn merge_different_sources() {
        let a = Span::new(SourceId::ROOT, 2, 4);
        let b = Span::new(SourceId::new(1), 8, 10);
        assert_eq!(a.merge(b), None);
        assert_eq!(a.merge_or_self(b), a);
        assert_eq!(a.merge(Span::DUMMY), None);
    }

    #[test]
    fn reversed_literal_span_does_not_panic() {
        let a = Span {
            source: SourceId::ROOT,
            start: 5,
            end: 2,
        };
        let b = Span {
            source: SourceId::ROOT,
            start: 6,
            end: 4,
        };
        assert_eq!(a.len(), 0);
        assert!(a.is_empty());
        assert_eq!(a.byte_range(), 5..5);
        assert_eq!(a.merge(b), Some(Span::new(SourceId::ROOT, 2, 6)));

        let normal = Span::new(SourceId::ROOT, 2, 5);
        assert_eq!(normal.byte_range(), 2..5);
        assert_eq!(LineCol::new(2, 3), LineCol { line: 2, column: 3 });
        assert_eq!(
            Utf16Position::new(1, 4),
            Utf16Position {
                line: 1,
                character: 4
            }
        );
    }
}
