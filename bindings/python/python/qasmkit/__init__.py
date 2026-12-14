"""Tokenize, parse, analyze, normalize and sample OpenQASM 2.0, 3.0 and 3.1 programs.

Use lex() for tokens, parse() for a recoverable AST, analyze() for verification,
loads() for verified text and load() for a UTF-8 file. Includes are resolved from embedded libraries and virtual files.

Examples:
    >>> import qasmkit as q
    >>> program = q.loads("OPENQASM 2.0; qreg q[1];")
    >>> program.to_ir().num_qubits
    1
"""

from collections.abc import Iterator, Mapping
from dataclasses import dataclass, field
from os import PathLike
from pathlib import Path
from typing import Literal

from . import _native
from ._native import (
    Expression, Reference, RuntimeCheck, SemanticModel, SemanticType, Symbol,
    EmitError, QasmKitError, QasmSyntaxError,
    Circuit, CircuitError, CircuitStats, Diagnostic, Label, Program, SourceFile,
    Span, SyntaxNode, SyntaxResult, Token, TokenStream, __version__,
)

from .editing import EditableAst, NodeTransformer, NodeVisitor
from .editor import EditorDocument, EditorStatement
from .extensions import ExtensionAnalysis, Frontend, RuleDiagnostic, RuleError
from .schema import SYNTAX_SCHEMA_VERSION, syntax_schema

__all__ = [
    "diagnostic_to_dict", "Expression", "Reference", "RuntimeCheck", "SemanticModel", "SemanticType", "Symbol",
    "EditableAst", "NodeTransformer", "NodeVisitor", "EditorDocument", "EditorStatement",
    "SYNTAX_SCHEMA_VERSION", "syntax_schema",
    "Frontend", "RuleDiagnostic", "ExtensionAnalysis", "RuleError",
    "EmitError", "QasmKitError", "QasmSyntaxError",
    "Analysis", "Circuit", "CircuitError", "CircuitStats",
    "Diagnostic", "Label", "Program", "QasmError", "SourceFile",
    "Span", "SyntaxNode", "SyntaxResult", "Token", "TokenStream", "lex", "parse", "walk",
    "__version__", "analyze", "load", "load_circuit", "loads", "loads_circuit",
]

_Version = Literal["auto", "2.0", "3.0", "3.1"]


@dataclass(frozen=True, slots=True)
class Analysis:
    """Read-only result of one call to analyze().

    Attributes:
        version: Effective dialect, or None if version routing failed.
        sources: Source snapshots indexed by Span.source_id, root first.
        program: Verified Program, or None if verification failed.
        diagnostics: Reported errors, warnings and notes in native order.
        diagnostics_truncated: Whether diagnostics are known to be omitted.
        ok: True if a verified program exists, even with warnings.
    """

    version: str | None
    sources: tuple[SourceFile, ...]
    program: Program | None
    diagnostics: tuple[Diagnostic, ...]
    diagnostics_truncated: bool
    ok: bool = field(init=False)

    def __post_init__(self) -> None:
        object.__setattr__(self, "ok", self.program is not None)

    @property
    def semantic(self) -> SemanticModel | None:
        """Return resolved bindings, possibly partial, or None on routing failure."""
        return self.sources[0]._semantic() if self.sources else None

    def require_program(self) -> Program:
        """Return the verified Program without repeating the analysis.

        Raises:
            QasmError: If verification failed. The analysis is attached.
        """
        if self.program is None:
            raise QasmError(self)
        return self.program


class QasmError(QasmKitError):
    """Report failed verification from load(), loads() or require_program().

    Attributes:
        analysis: Original Analysis, including all available source snapshots.
        diagnostics: The same tuple as analysis.diagnostics.
        diagnostics_truncated: Whether diagnostics are known to be omitted.
        phase: Failed stage, either dispatch or analysis.
    """

    def __init__(self, analysis: Analysis) -> None:
        self.analysis = analysis
        self.diagnostics = analysis.diagnostics
        error = next((d for d in self.diagnostics if d.severity == "error"), None)
        self.diagnostics_truncated = analysis.diagnostics_truncated
        self.phase = "dispatch" if analysis.version is None else "analysis"
        super().__init__(str(error) if error else "OpenQASM analysis failed")


def analyze(
    source: str, *, version: _Version = "auto", filename: str = "<input>",
    source_id: str = "main.qasm", includes: Mapping[str, str] | None = None,
    dynamic_qubit_indices: bool = False,
) -> Analysis:
    """Tokenize, parse, analyze OpenQASM text and collect diagnostics.

    Args:
        source: Root source text, at most 8 MiB encoded as UTF-8.
        version: "auto" requires a header. "2.0", "3.0" and "3.1" allow
            headerless input and reject conflicting headers.
        filename: Display name for diagnostics, independent of include lookup.
        source_id: Relative POSIX path identifying the root in virtual storage.
        includes: Up to 256 virtual paths mapped to source text. Relative
            includes resolve from the referring file. No disk lookup occurs.
        dynamic_qubit_indices: Allow OpenQASM 3 runtime qubit indexing.
            Backends must honor semantic.runtime_checks. Defaults to False.

    Returns:
        An Analysis even for invalid syntax, missing files or version conflicts.
        Check ok before using program. Calibration bodies may be opaque.

    Raises:
        TypeError: If an argument has the wrong type.
        ValueError: If a version option, path or input size is invalid.

    Examples:
        >>> import qasmkit as q
        >>> result = q.analyze("qubit q;")
        >>> result.ok, result.diagnostics[0].code
        (False, 'PY001')
        >>> q.analyze("qubit q;", version="3.1").ok
        True
    """
    if includes is not None and not isinstance(includes, Mapping):
        raise TypeError("includes must be a mapping of virtual paths to source strings")
    files = () if includes is None else includes.items()
    result = _native.analyze(source, version, filename, source_id, files, dynamic_qubit_indices)
    return Analysis(
        result.version, result.sources, result.program, result.diagnostics,
        result.diagnostics_truncated,
    )


def loads(
    source: str, *, version: _Version = "auto", filename: str = "<input>",
    source_id: str = "main.qasm", includes: Mapping[str, str] | None = None,
    dynamic_qubit_indices: bool = False,
) -> Program:
    """Verify OpenQASM text with the same routing and limits as analyze().

    Args:
        source: Root source text.
        version: "auto" for header detection, or "2.0", "3.0" or "3.1".
        filename: Root display name for diagnostics.
        source_id: Root virtual path for include resolution.
        includes: Mapping of virtual paths to source text.
        dynamic_qubit_indices: Permit runtime qubit indices in OpenQASM 3.

    Returns:
        A verified Program. Use analyze() to also inspect warnings.

    Raises:
        QasmError: If verification fails, including a missing include.
        TypeError: If an argument has the wrong type.
        ValueError: If options or input sizes are invalid.
    """
    return analyze(
        source, version=version, filename=filename, source_id=source_id,
        includes=includes, dynamic_qubit_indices=dynamic_qubit_indices,
    ).require_program()


def load(
    path: str | PathLike[str], *, version: _Version = "auto",
    source_id: str = "main.qasm", includes: Mapping[str, str] | None = None,
    dynamic_qubit_indices: bool = False,
) -> Program:
    """Read and verify one UTF-8 file, preserving its line endings.

    Args:
        path: Root file. Its absolute path is used for diagnostics.
        version: "auto" for header detection, or "2.0", "3.0" or "3.1".
        source_id: Virtual root path, independent of the disk path.
        includes: Virtual paths mapped to text, even for adjacent files.
        dynamic_qubit_indices: Permit runtime qubit indices in OpenQASM 3.

    Returns:
        A verified Program with the root snapshot at sources[0].

    Raises:
        OSError: If the root file cannot be read.
        UnicodeDecodeError: If the root file contains invalid UTF-8.
        QasmError: If verification fails.
        TypeError: If an argument has the wrong type.
        ValueError: If options or sizes are invalid, including roots over 8 MiB.
    """
    root = Path(path)
    with root.open("rb") as stream:
        data = stream.read(_native.MAX_BYTES + 1)
    if len(data) > _native.MAX_BYTES:
        raise ValueError("root source exceeds 8 MiB")
    return loads(
        data.decode("utf-8"), version=version, filename=str(root.absolute()),
        source_id=source_id, includes=includes, dynamic_qubit_indices=dynamic_qubit_indices,
    )


def loads_circuit(
    source: str, *, version: _Version = "auto", filename: str = "<input>",
    source_id: str = "main.qasm", includes: Mapping[str, str] | None = None,
    dynamic_qubit_indices: bool = False,
) -> Circuit:
    """Verify OpenQASM text and lower it directly to a verified Circuit.

    Args:
        source: Root source text.
        version: "auto" for header detection, or "2.0", "3.0" or "3.1".
        filename: Root display name for diagnostics.
        source_id: Root virtual path for include resolution.
        includes: Mapping of virtual paths to source text.
        dynamic_qubit_indices: Permit runtime qubit indices in OpenQASM 3.

    Returns:
        A verified Circuit.

    Raises:
        QasmError: If verification fails.
        CircuitError: If lowering to IR fails.
        TypeError: If an argument has the wrong type.
        ValueError: If options, input sizes, or lowering limits are invalid.
    """
    return loads(
        source, version=version, filename=filename, source_id=source_id,
        includes=includes, dynamic_qubit_indices=dynamic_qubit_indices,
    ).to_ir()


def load_circuit(
    path: str | PathLike[str], *, version: _Version = "auto",
    source_id: str = "main.qasm", includes: Mapping[str, str] | None = None,
    dynamic_qubit_indices: bool = False,
) -> Circuit:
    """Read, verify, and lower one UTF-8 OpenQASM file directly to a verified Circuit.

    Args:
        path: Root file. Its absolute path is used for diagnostics.
        version: "auto" for header detection, or "2.0", "3.0" or "3.1".
        source_id: Virtual root path, independent of the disk path.
        includes: Virtual paths mapped to text, even for adjacent files.
        dynamic_qubit_indices: Permit runtime qubit indices in OpenQASM 3.

    Returns:
        A verified Circuit.

    Raises:
        OSError: If the root file cannot be read.
        UnicodeDecodeError: If the root file contains invalid UTF-8.
        QasmError: If verification fails.
        CircuitError: If lowering to IR fails.
        TypeError: If an argument has the wrong type.
        ValueError: If options, sizes, or lowering limits are invalid.
    """
    return load(
        path, version=version, source_id=source_id, includes=includes,
        dynamic_qubit_indices=dynamic_qubit_indices,
    ).to_ir()


def lex(
    source: str, *, version: _Version = "auto", filename: str = "<input>",
) -> SyntaxResult:
    """Tokenize a single buffer without parsing or resolving names.

    Args:
        source: OpenQASM text, at most 8 MiB in UTF-8.
        version: "auto" for header detection, or "2.0", "3.0", "3.1" for
            a known dialect, including headerless snippets.
        filename: Display name used in spans and diagnostics.

    Returns:
        A SyntaxResult with tokens including trivia and no root. Check ok
        and truncated before treating the token stream as complete.

    Raises:
        TypeError: If an argument has the wrong type.
        ValueError: If options or binding resource limits are exceeded.

    Examples:
        >>> import qasmkit as q
        >>> [t.text for t in q.lex("reset q;", version="3.1").tokens]
        ['reset', ' ', 'q', ';']
    """
    return _native.syntax(source, version, filename, False)


def parse(
    source: str, *, version: _Version = "auto", filename: str = "<input>",
) -> SyntaxResult:
    """Parse one file without expanding includes or checking semantics.

    Args:
        source: OpenQASM text, at most 8 MiB in UTF-8.
        version: "auto" for header detection, or "2.0", "3.0", "3.1" for
            a known dialect, including headerless snippets.
        filename: Display name used in spans and diagnostics.

    Returns:
        A SyntaxResult with tokens and a read-only, potentially partial AST.
        Routing failure leaves root unset. Check ok before compiling.

    Raises:
        TypeError: If an argument has the wrong type.
        ValueError: If options or binding resource limits are exceeded.

    Examples:
        >>> import qasmkit as q
        >>> tree = q.parse("custom q;", version="2.0")
        >>> tree.root.child("statement").child("name").value
        'custom'
    """
    return _native.syntax(source, version, filename, True)


def walk(root: SyntaxNode) -> Iterator[SyntaxNode]:
    """Visit a node and its descendants in depth-first field order.

    Args:
        root: Program or subtree to traverse.

    Returns:
        An iterator that starts with root and includes recovered nodes.

    Raises:
        TypeError: On iteration if root is not a SyntaxNode.
    """
    if not isinstance(root, SyntaxNode):
        raise TypeError("root must be a SyntaxNode")
    stack = [root]
    while stack:
        node = stack.pop()
        yield node
        stack.extend(reversed(node.children))


def diagnostic_to_dict(diagnostic: Diagnostic | RuleDiagnostic) -> dict[str, object]:
    """Detach a diagnostic from its native snapshot for JSON or process queues.

    Args:
        diagnostic: A frontend, rule, lowering, statistics or sampling diagnostic.

    Returns:
        A dictionary of plain values with phase, severity, code, message,
        primary, labels and notes. Locations use UTF-8 byte offsets and
        one-based Unicode line and column. Source contents are excluded.

    Raises:
        TypeError: If diagnostic is neither a Diagnostic nor a RuleDiagnostic.
    """
    if not isinstance(diagnostic, (Diagnostic, RuleDiagnostic)):
        raise TypeError("expected a Diagnostic or RuleDiagnostic")

    def location(span: Span | None) -> dict[str, object] | None:
        if span is None:
            return None
        return {
            "filename": span.filename, "source_id": span.source_id,
            "start": span.start, "end": span.end, "line": span.line, "column": span.column,
        }

    return {
        "phase": diagnostic.phase, "severity": diagnostic.severity,
        "code": diagnostic.code, "message": diagnostic.message,
        "primary": location(diagnostic.primary),
        "labels": [
            {"style": label.style, "message": label.message, "span": location(label.span)}
            for label in diagnostic.labels
        ] if isinstance(diagnostic, Diagnostic) else [],
        "notes": list(diagnostic.notes) if isinstance(diagnostic, Diagnostic) else [],
    }
