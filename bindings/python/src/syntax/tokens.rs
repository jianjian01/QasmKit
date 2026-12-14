use super::*;
use pyo3::exceptions::PyIndexError;

/// One token, including its exact spelling and location.
#[pyclass(frozen, module = "qasmkit")]
pub(super) struct Token {
    /// Native dialect category, or a reconstructed trivia category.
    #[pyo3(get)]
    kind: &'static str,
    /// True for whitespace, newlines and comments.
    #[pyo3(get)]
    is_trivia: bool,
    span: Span,
}

#[pymethods]
impl Token {
    /// Half-open UTF-8 source range.
    #[getter]
    fn span(&self) -> Span {
        Span {
            file: SourceFile {
                owner: self.span.file.owner.clone(),
                id: self.span.file.id,
            },
            raw: self.span.raw,
        }
    }
    /// Exact source spelling, including delimiters.
    #[getter]
    fn text(&self) -> PyResult<&str> {
        self.span.text()
    }
}

#[derive(Clone, Copy)]
pub(super) struct Piece {
    kind: &'static str,
    span: common::Span,
    trivia: bool,
}

/// Immutable, iterable token sequence with integer indexing, including negative indices.
#[pyclass(frozen, module = "qasmkit", sequence)]
pub(super) struct TokenStream {
    pub(super) owner: Arc<Snapshot>,
    pub(super) pieces: Vec<Piece>,
}

impl TokenStream {
    pub(super) fn splice(
        &self,
        start: usize,
        end: usize,
        fragment: &Self,
        replacement_len: usize,
    ) -> PyResult<Option<Vec<Piece>>> {
        let left = self
            .pieces
            .partition_point(|p| p.span.end as usize <= start);
        let right = self
            .pieces
            .partition_point(|p| (p.span.start as usize) < end);
        let prefix = &self.pieces[..left];
        let suffix = &self.pieces[right..];
        // A pragma payload can also terminate an unbraced control-flow body.
        // Editing the following newline could extend the payload.
        if left > right
            || prefix.last().map_or(0, |p| p.span.end as usize) != start
            || prefix.last().is_some_and(|p| p.kind == "LineContent")
            || suffix.first().is_some_and(|p| p.span.start as usize != end)
        {
            return Ok(None);
        }
        // Leave headroom for the parser arena and projected syntax nodes.
        // The full frontend enforces the exact limits for larger revisions.
        let count = prefix.len() + fragment.pieces.len() + suffix.len();
        if count > 100_000 {
            return Ok(None);
        }
        let mut pieces = Vec::new();
        pieces
            .try_reserve_exact(count)
            .map_err(|_| PyValueError::new_err("cannot allocate tokens"))?;
        pieces.extend_from_slice(prefix);
        let mut append = |items: &[Piece], old_base: usize, new_base: usize| {
            pieces.extend(items.iter().copied().map(|mut p| {
                p.span.start = (p.span.start as usize - old_base + new_base) as u32;
                p.span.end = (p.span.end as usize - old_base + new_base) as u32;
                p
            }));
        };
        append(&fragment.pieces, 0, start);
        append(suffix, end, start + replacement_len);
        Ok(Some(pieces))
    }
}

#[pyclass(module = "qasmkit")]
struct TokenIterator {
    stream: Py<TokenStream>,
    next: usize,
}

#[pymethods]
impl TokenIterator {
    fn __iter__(slf: PyRef<'_, Self>) -> PyRef<'_, Self> {
        slf
    }
    fn __next__(&mut self) -> PyResult<Option<Token>> {
        let stream = self.stream.get();
        if self.next >= stream.pieces.len() {
            return Ok(None);
        }
        let token = stream.__getitem__(self.next as isize)?;
        self.next += 1;
        Ok(Some(token))
    }
}

#[pymethods]
impl TokenStream {
    fn __iter__(slf: Py<Self>) -> TokenIterator {
        TokenIterator {
            stream: slf,
            next: 0,
        }
    }

    fn __len__(&self) -> usize {
        self.pieces.len()
    }
    fn __getitem__(&self, index: isize) -> PyResult<Token> {
        let index = if index < 0 {
            self.pieces.len().wrapping_add_signed(index)
        } else {
            index as usize
        };
        let p = self
            .pieces
            .get(index)
            .ok_or_else(|| PyIndexError::new_err("token index out of range"))?;
        Ok(Token {
            kind: p.kind,
            is_trivia: p.trivia,
            span: self.owner.span(p.span).ok_or_else(invalid_offset)?,
        })
    }
}

// Exhaustive matches make new native categories an explicit API decision.
macro_rules! categories {
    ($v:ident, $kind:expr, $($name:ident),+ $(,)?) => {
        match $kind { $($v::TokenKind::$name => stringify!($name)),+ }
    }
}
fn kind2(k: v2::TokenKind) -> &'static str {
    categories!(
        v2, k, KwOpenQasm, KwInclude, KwQReg, KwCReg, KwGate, KwOpaque, KwU, KwCx, KwMeasure,
        KwReset, KwBarrier, KwIf, KwPi, KwSin, KwCos, KwTan, KwExp, KwLn, KwSqrt, Semi, Comma,
        LParen, RParen, LBracket, RBracket, LBrace, RBrace, Arrow, EqEq, Plus, Minus, Star, Slash,
        Caret, Ident, Integer, Real, String, Unknown, Eof
    )
}
fn kind3(k: v3::TokenKind) -> &'static str {
    categories!(
        v3,
        k,
        Identifier,
        Keyword,
        Integer,
        Float,
        Imaginary,
        Timing,
        BitString,
        String,
        HardwareQubit,
        Version,
        Symbol,
        Annotation,
        LineContent,
        Whitespace,
        Newline,
        LineComment,
        BlockComment,
        CalibrationBlock,
        Error
    )
}

pub(super) fn from_v3(tokens: Vec<v3::Token>) -> Result<Vec<Piece>, String> {
    let mut pieces = Vec::new();
    pieces
        .try_reserve_exact(tokens.len())
        .map_err(|_| "cannot allocate tokens")?;
    pieces.extend(tokens.into_iter().map(|t| Piece {
        kind: kind3(t.kind),
        span: t.span,
        trivia: t.is_trivia(),
    }));
    Ok(pieces)
}

pub(super) fn limit_error() -> String {
    format!(
        "token stream exceeds {} tokens",
        crate::frontend::MAX_Q2_TOKENS
    )
}

fn push(pieces: &mut Vec<Piece>, piece: Piece) -> Result<(), String> {
    if pieces.len() >= crate::frontend::MAX_Q2_TOKENS {
        return Err(limit_error());
    }
    pieces
        .try_reserve(1)
        .map_err(|_| "cannot allocate tokens")?;
    pieces.push(piece);
    Ok(())
}

// The v2 scanner skips whitespace and unsupported block comments. Only inspect
// gaps between known token/comment boundaries, never strings or line comments.
fn gap(pieces: &mut Vec<Piece>, source: &str, mut start: u32, end: u32) -> Result<(), String> {
    while start < end {
        let s = source
            .get(start as usize..end as usize)
            .ok_or("invalid token gap")?;
        let (kind, len) = if let Some(body) = s.strip_prefix("/*") {
            ("BlockComment", body.find("*/").map_or(s.len(), |n| n + 4))
        } else if s.starts_with(['\r', '\n']) {
            (
                "Newline",
                s.len() - s.trim_start_matches(['\r', '\n']).len(),
            )
        } else {
            (
                "Whitespace",
                s.len() - s.trim_start_matches([' ', '\t']).len(),
            )
        };
        if len == 0 {
            return Err("unexpected gap in token stream".into());
        }
        let next = start + len as u32;
        push(
            pieces,
            Piece {
                kind,
                span: common::Span::new(common::SourceId::ROOT, start, next),
                trivia: true,
            },
        )?;
        start = next;
    }
    Ok(())
}

pub(super) fn from_v2(
    source: &str,
    tokens: Vec<v2::Token>,
    comments: Vec<v2::Comment>,
) -> Result<Vec<Piece>, String> {
    let mut pieces = Vec::new();
    let mut pos = 0;
    let mut comments = comments.into_iter().peekable();
    for t in tokens {
        while let Some(c) = comments.next_if(|c| c.span.start < t.span.start) {
            gap(&mut pieces, source, pos, c.span.start)?;
            push(
                &mut pieces,
                Piece {
                    kind: "LineComment",
                    span: c.span,
                    trivia: true,
                },
            )?;
            pos = c.span.end;
        }
        gap(&mut pieces, source, pos, t.span.start)?;
        if t.kind != v2::TokenKind::Eof {
            push(
                &mut pieces,
                Piece {
                    kind: kind2(t.kind),
                    span: t.span,
                    trivia: false,
                },
            )?;
        }
        pos = t.span.end;
    }
    Ok(pieces)
}

#[cfg(test)]
pub(super) fn reconstruct(source: &str, pieces: &[Piece]) -> String {
    pieces
        .iter()
        .map(|p| &source[p.span.byte_range()])
        .collect()
}
