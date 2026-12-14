"""Single-buffer editor support for OpenQASM 2 and 3."""

from bisect import bisect_left, bisect_right
from dataclasses import dataclass
from typing import Literal

from . import _native as _n


@dataclass(frozen=True)
class EditorStatement:
    """An immutable top-level statement in a specific document revision.

    Attributes:
        start: Inclusive document byte offset.
        end: Exclusive document byte offset.
        node: Native syntax subtree in its original parse snapshot. Use
            byte_range() to map its descendants into this revision.
    """

    start: int
    end: int
    node: _n.SyntaxNode

    def byte_range(self, node: _n.SyntaxNode) -> tuple[int, int] | None:
        """Map a descendant's snapshot span to document bytes, or None if absent.

        Pass a node from this subtree. Out-of-range spans raise ValueError.
        """
        if not isinstance(node, _n.SyntaxNode):
            raise TypeError("expected a SyntaxNode")
        if not self.node._same_tree(node):
            raise ValueError("node belongs to a different parse tree")
        span = node.span
        base = self.node.span
        if span is None or base is None:
            return None
        if not base.start <= span.start <= span.end <= base.end:
            raise ValueError("span outside statement")
        shift = self.start - base.start
        return span.start + shift, span.end + shift


def _statements(result: _n.SyntaxResult) -> tuple[EditorStatement, ...]:
    if result.root is None:
        return ()
    return tuple(
        EditorStatement(span.start, span.end, node)
        for node in result.root.children
        if node.role == "statement" and (span := node.span) is not None
    )


def _header_end(result: _n.SyntaxResult) -> int:
    header = result.root.child("header") if result.root else None
    return header.span.end if header and header.span else 0


def _index(value: int) -> None:
    if type(value) is not int:
        raise TypeError("expected an integer coordinate")
    if value < 0:
        raise ValueError("negative coordinate")


class EditorDocument:
    """Mutable single-file syntax and position index, without semantic analysis.

    Args:
        source: Initial source text, up to 8 MiB in UTF-8.
        version: Header routing ("auto") or an explicit dialect.
        filename: Display name used in diagnostics.

    Invalid syntax is recoverable. Invalid options or sizes raise ValueError,
    and wrong argument types raise TypeError. Retained statements and tokens
    continue to reference their own immutable snapshots after an edit.
    """

    def __init__(
        self, source: str, *, version: Literal["auto", "2.0", "3.0", "3.1"] = "auto",
        filename: str = "<input>",
    ) -> None:
        self._mode = version
        self._filename = filename
        self._result = _n.syntax(source, version, filename, True)
        self._data = source.encode()
        self._statements = _statements(self._result)
        self._reused = 0
        self._header = _header_end(self._result)
        self._fragment_bytes = 0

    @property
    def source(self) -> _n.SourceFile:
        """Current full source snapshot, including its display name."""
        return self._result.source

    @property
    def version(self) -> str | None:
        """Effective dialect, or None when dispatch failed."""
        return self._result.version

    @property
    def ok(self) -> bool:
        """Whether syntax succeeded without errors or truncation."""
        return self._result.ok

    @property
    def truncated(self) -> bool:
        """Whether frontend limits cut short this revision's results."""
        return self._result.truncated

    @property
    def diagnostics(self) -> tuple[_n.Diagnostic, ...]:
        """Current syntax diagnostics in full document coordinates."""
        return self._result.diagnostics

    @property
    def tokens(self) -> _n.TokenStream:
        """Current token stream including comments and whitespace."""
        return self._result.tokens

    @property
    def statements(self) -> tuple[EditorStatement, ...]:
        """Top-level statements in source order, excluding the version header."""
        return self._statements

    @property
    def reused_statements(self) -> int:
        """Number of native statement subtrees reused by the last edit."""
        return self._reused

    def position_at(self, offset: int) -> tuple[int, int]:
        """Convert a UTF-8 byte boundary to a zero-based UTF-16 position.

        Raise ValueError for out-of-range offsets and split code points.
        """
        _index(offset)
        if offset > len(self._data):
            raise ValueError("offset past end of source")
        return self.source.utf16_position(offset)

    def offset_at(self, line: int, character: int) -> int:
        """Convert a zero-based UTF-16 position to a UTF-8 byte offset.

        Raise ValueError for missing lines, columns past the line end and
        split surrogate pairs. End of line maps before the CR, LF or CRLF.
        """
        _index(line)
        _index(character)
        if line > len(self._data) or character > len(self._data):
            raise ValueError("position past end of source")
        return self.source.offset_at(line, character)

    def token_at(self, offset: int) -> _n.Token | None:
        """Return the token containing this byte boundary, or None at EOF or gaps."""
        self.position_at(offset)
        lo, hi = 0, len(self.tokens)
        while lo < hi:
            mid = (lo + hi) // 2
            token = self.tokens[mid]
            if token.span.end <= offset:
                lo = mid + 1
            elif token.span.start > offset:
                hi = mid
            else:
                return token
        return None

    def statement_at(self, offset: int) -> EditorStatement | None:
        """Return the enclosing top-level statement or None outside statements."""
        self.position_at(offset)
        i = bisect_right(self.statements, offset, key=lambda s: s.start) - 1
        if i >= 0 and offset < self.statements[i].end:
            return self.statements[i]
        return None

    def apply_edit(self, start_byte: int, end_byte: int, text: str) -> None:
        """Replace a half-open UTF-8 range atomically, retaining recovered syntax.

        Relex and reparse the affected top-level statements when their
        boundaries are stable. Otherwise parse the complete new revision.
        Bad types raise TypeError. Invalid ranges, broken UTF-8 boundaries and oversized
        inputs raise ValueError without changing the document.
        """
        self.position_at(start_byte)
        self.position_at(end_byte)
        if start_byte > end_byte:
            raise ValueError("reversed edit range")
        if not isinstance(text, str):
            raise TypeError("replacement must be str")
        available = _n.MAX_BYTES - len(self._data) + (end_byte - start_byte)
        if len(text) > available or len(replacement := text.encode()) > available:
            raise ValueError("root source exceeds 8 MiB")
        data = self._data[:start_byte] + replacement + self._data[end_byte:]
        if data == self._data:
            self._reused = len(self.statements)
            return
        partial = self._incremental(start_byte, end_byte, data)
        if partial is None:
            result = _n.syntax(data.decode(), self._mode, self._filename, True)
            statements = _statements(result)
            reused = fragment_bytes = 0
            header = _header_end(result)
        else:
            result, statements, reused, fragment_bytes = partial
            header = self._header
        self._data, self._result = data, result
        self._statements, self._reused = statements, reused
        self._header, self._fragment_bytes = header, fragment_bytes

    def _incremental(
        self, start: int, end: int, data: bytes,
    ) -> tuple[_n.SyntaxResult, tuple[EditorStatement, ...], int, int] | None:
        version = self.version
        if (not self.ok or self.diagnostics or version is None
                or start < self._header or len(self.tokens) > 100_000):
            return None
        old = self.statements
        first = bisect_right(old, start, key=lambda s: s.end)
        last = bisect_left(old, end, key=lambda s: s.start)
        # Start just after a closed statement. Include trivia on both sides
        # so inserted or deleted text can split and merge trivia tokens.
        left = old[first - 1].end if first else self._header
        right = old[last].start if last < len(old) else len(self._data)
        tight = (last == first + 1 and old[first].start < start
                 and end < old[first].end and old[first].node.kind != "Pragma")
        if tight:
            left, right = old[first].start, old[first].end

        delta = len(data) - len(self._data)
        fragment_bytes = self._fragment_bytes + right + delta - left
        # Old nodes keep their original source and arena alive. Periodically
        # consolidate revisions even when only a few nodes survive each edit.
        if fragment_bytes > _n.MAX_BYTES:
            return None
        text = data[left:right + delta].decode()
        parsed = _n.syntax(text, version, self._filename, True)
        # A trivia-only fragment is legal between statements, even though a
        # standalone strict QASM 2 program must contain a statement.
        if (version == "2.0" and len(parsed.diagnostics) == 1
                and parsed.diagnostics[0].code == "Q2P005" and (first or last < len(old))):
            parsed = _n.syntax(text, version, self._filename, False)
            if any(not token.is_trivia for token in parsed.tokens):
                return None
        if not parsed.ok or parsed.diagnostics or _header_end(parsed):
            return None
        parts = _statements(parsed)
        if right < len(self._data) and parsed.tokens:
            tail = parsed.tokens[-1]
            # A line comment or pragma could swallow the unchanged suffix.
            # For an interior edit the final delimiter must also survive.
            if tail.kind in {"LineComment", "LineContent"} or (tight and tail.is_trivia):
                return None
        result = self._result._splice(data.decode(), left, right, parsed)
        if result is None:
            return None
        changed = tuple(
            EditorStatement(s.start + left, s.end + left, s.node) for s in parts
        )
        suffix = old[last:]
        if delta:
            suffix = tuple(
                EditorStatement(s.start + delta, s.end + delta, s.node) for s in suffix
            )
        return result, old[:first] + changed + suffix, first + len(suffix), fragment_bytes
