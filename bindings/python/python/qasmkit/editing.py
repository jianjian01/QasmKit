"""Visit native OpenQASM syntax trees and edit their original UTF-8 buffers."""

from ._native import MAX_BYTES, SyntaxNode, SyntaxResult, syntax


class NodeVisitor:
    """Visit a syntax tree in field order, including recovered error nodes.

    Define visit_Kind(self, node) for each kind of interest, e.g. visit_Call.
    A handler takes charge of its subtree. Call self.generic_visit(node) to
    descend into its children. Unhandled nodes descend automatically.
    """

    def visit(self, node: SyntaxNode) -> object:
        """Dispatch a SyntaxNode and return its handler's result.

        Raises TypeError for other objects, including a missing parse root.
        """
        if not isinstance(node, SyntaxNode):
            raise TypeError("visit expects a SyntaxNode")
        handler = getattr(self, f"visit_{node.kind}", self.generic_visit)
        return handler(node)

    def generic_visit(self, node: SyntaxNode) -> None:
        """Visit all direct children, discarding their return values."""
        # Bypass dispatch only for unhandled nodes with the stock visitor.
        # Subclasses overriding either traversal method must still see them.
        cls = type(self)
        if (cls.generic_visit is not NodeVisitor.generic_visit
                or cls.visit not in (NodeVisitor.visit, NodeTransformer.visit)):
            for child in node.children:
                self.visit(child)
            return
        stack = list(reversed(node.children))
        while stack:
            child = stack.pop()
            if hasattr(self, f"visit_{child.kind}"):
                self.visit(child)
            else:
                stack.extend(reversed(child.children))


class EditableAst:
    """Stage source replacements against one immutable parse snapshot.

    Pass a non-truncated parse result, including one with recoverable errors.
    Coordinates always refer to the original tree. Reparse after a batch to
    obtain fresh nodes and diagnostics. Neither operation changes the input.
    """

    def __init__(self, parsed: SyntaxResult) -> None:
        if not isinstance(parsed, SyntaxResult):
            raise TypeError("expected a SyntaxResult from parse()")
        if parsed.root is None or parsed.version is None or parsed.truncated:
            raise ValueError("editing requires a parse tree without truncation")
        self._root = parsed.root
        self._version = parsed.version
        self._filename = parsed.source.name
        self._source = parsed.source.text.encode("utf-8")
        self._edits: list[tuple[int, int, bytes]] = []
        self._replacement_bytes = 0

    @property
    def root(self) -> SyntaxNode:
        """Original Program node, unchanged by staged edits."""
        return self._root

    def replace(self, node: SyntaxNode, text: str) -> None:
        """Stage replacement OpenQASM text for the node's complete span.

        Raises TypeError for incorrect argument types and ValueError for
        foreign, unlocated or empty ranges or over 8 MiB of replacement data.
        Overlaps are checked together at rendering time.
        """
        if not isinstance(node, SyntaxNode) or not isinstance(text, str):
            raise TypeError("replace expects a SyntaxNode and a string")
        if not self._root._same_tree(node):
            raise ValueError("node belongs to a different parse tree")
        span = node.span
        if span is None or not 0 <= span.start < span.end <= len(self._source):
            raise ValueError("node has no editable source range")
        remaining = MAX_BYTES - self._replacement_bytes
        if len(text) > remaining:
            raise ValueError("replacement text exceeds 8 MiB")
        data = text.encode("utf-8")
        if len(data) > remaining:
            raise ValueError("replacement text exceeds 8 MiB")
        self._edits.append((span.start, span.end, data))
        self._replacement_bytes += len(data)

    def remove(self, node: SyntaxNode) -> None:
        """Delete the node's span, leaving surrounding trivia and separators."""
        self.replace(node, "")

    def to_source(self) -> str:
        """Render staged edits, preserving all untouched source bytes.

        Raises ValueError for overlapping edits or output beyond 8 MiB.
        No syntax or semantic validation is performed.
        """
        size = len(self._source) + self._replacement_bytes
        cursor = 0
        self._edits.sort()
        for start, end, _ in self._edits:
            if start < cursor:
                raise ValueError("overlapping syntax edits")
            size -= end - start
            cursor = end
        if size > MAX_BYTES:
            raise ValueError("edited source exceeds 8 MiB")
        result = bytearray()
        cursor = 0
        for start, end, data in self._edits:
            result.extend(self._source[cursor:start])
            result.extend(data)
            cursor = end
        result.extend(self._source[cursor:])
        return result.decode("utf-8")

    def parse(self) -> SyntaxResult:
        """Render and parse in the original dialect with the original filename.

        Syntax errors are reported on the new result. Rendering errors raise
        ValueError as in to_source().
        """
        return syntax(self.to_source(), self._version, self._filename, True)


class NodeTransformer(NodeVisitor):
    """Rewrite a parse result using visit_Kind handlers.

    Return OpenQASM text to replace a node, an empty string to delete it,
    or None to keep it. Call generic_visit to transform children in place
    of replacing their parent. Replacement text is not visited again.
    """

    _editor: EditableAst | None = None

    def visit(self, node: SyntaxNode) -> str | None:
        """Dispatch a handler and stage its replacement during transform().

        Raises TypeError if the handler returns anything except str or None.
        """
        result = super().visit(node)
        if result is not None:
            if not isinstance(result, str):
                raise TypeError("transformer handlers must return str or None")
            if self._editor is not None:
                self._editor.replace(node, result)
        return result

    def transform(self, parsed: SyntaxResult) -> SyntaxResult:
        """Visit once and return a fresh parse result, including diagnostics.

        Raises ValueError on invalid or conflicting edits. Handler exceptions
        propagate without modifying the original tree or retaining edits.
        """
        editor = EditableAst(parsed)
        previous = self._editor
        self._editor = editor
        try:
            self.visit(editor.root)
        finally:
            self._editor = previous
        return editor.parse()
