"""Per-frontend gate libraries and post-verification semantic checks."""

from collections.abc import Callable, Iterable, Mapping
from dataclasses import dataclass
from posixpath import normpath
from typing import Literal

from . import _native
from ._native import Diagnostic, Program, QasmKitError, SemanticModel, SourceFile, Span

_Dialect = Literal["2.0", "3.0", "3.1"]
_MAX_FINDINGS = 1024


@dataclass(frozen=True)
class RuleDiagnostic:
    """One finding returned by a semantic rule.

    Attributes:
        code: Nonempty identifier chosen by the rule author.
        message: Nonempty description of the finding.
        primary: Optional location in the analyzed program.
        severity: An error blocks verification. Warnings and notes do not.
    """

    code: str
    message: str
    primary: Span | None = None
    severity: Literal["error", "warning", "note"] = "error"

    def __post_init__(self) -> None:
        if not isinstance(self.code, str) or not isinstance(self.message, str):
            raise TypeError("code and message must be strings")
        if not self.code.strip() or not self.message.strip():
            raise ValueError("code and message must be nonempty")
        if self.primary is not None and not isinstance(self.primary, Span):
            raise TypeError("primary must be a Span or None")
        if not isinstance(self.severity, str):
            raise TypeError("severity must be a string")
        if self.severity not in ("error", "warning", "note"):
            raise ValueError("invalid rule severity")

    @property
    def phase(self) -> Literal["rule"]:
        """Return the extension phase."""
        return "rule"

    def __str__(self) -> str:
        p = self.primary
        prefix = "" if p is None else f"{p.filename}:{p.line}:{p.column}: "
        return f"{prefix}[{self.code}] {self.message}"


@dataclass(frozen=True)
class ExtensionAnalysis:
    """Combined result with native diagnostics followed by rule findings.

    Attributes:
        version: Effective dialect, if routing succeeded.
        sources: Original snapshots including any expanded gate library.
        program: Verified program if all checks passed.
        diagnostics: Native diagnostics and rule findings in execution order.
        diagnostics_truncated: Whether any diagnostics were omitted.
    """

    version: str | None
    sources: tuple[SourceFile, ...]
    program: Program | None
    diagnostics: tuple[Diagnostic | RuleDiagnostic, ...]
    diagnostics_truncated: bool

    @property
    def ok(self) -> bool:
        """Return whether a program passed native and extension checks."""
        return self.program is not None

    @property
    def semantic(self) -> SemanticModel | None:
        """Return native analysis tables even if a rule blocked the program."""
        return self.sources[0]._semantic() if self.sources else None

    def require_program(self) -> Program:
        """Return the verified program or raise RuleError with this result."""
        if self.program is None:
            raise RuleError(self)
        return self.program


class RuleError(QasmKitError):
    """Failure of Frontend verification, with analysis, diagnostics and phase."""

    def __init__(self, analysis: ExtensionAnalysis) -> None:
        self.analysis = analysis
        self.diagnostics = analysis.diagnostics
        self.diagnostics_truncated = analysis.diagnostics_truncated
        error = next((d for d in self.diagnostics if d.severity == "error"), None)
        self.phase = error.phase if error else "rule"
        super().__init__(str(error) if error else "Frontend verification failed")


_Rule = Callable[[Program], Iterable[RuleDiagnostic]]


class Frontend:
    """Register declarations and semantic rules for a single dialect.

    Args:
        version: Explicit dialect for declarations and source text.
        library: Virtual file path imported by the user's include directive.
    """

    def __init__(self, version: _Dialect, *, library: str = "custom.inc") -> None:
        if not isinstance(version, str) or not isinstance(library, str):
            raise TypeError("version and library must be strings")
        if (not library or len(library.encode()) > 4096 or any(c in library for c in '\\:\x00"\r\n')
                or any(part in ("", ".", "..") for part in library.split("/"))
                or library in ("qelib1.inc", "stdgates.inc")):
            raise ValueError("expected a canonical, non-standard virtual library path")
        if version not in ("2.0", "3.0", "3.1"):
            raise ValueError("expected 2.0, 3.0 or 3.1")
        self._version = version
        self._library = library
        self._gates: dict[str, str] = {}
        self._size = 0
        self._rules: list[_Rule] = []

    def register_gate(self, declaration: str) -> None:
        """Parse one headerless gate declaration for the virtual library.

        OpenQASM 2 also accepts opaque declarations. Duplicate names, extra
        statements and incomplete syntax raise ValueError. The native frontend
        checks references and types when the program imports the library.
        """
        if not isinstance(declaration, str):
            raise TypeError("declaration must be a string")
        size = len(declaration.encode("utf-8")) + bool(self._gates)
        if self._size + size > _native.MAX_BYTES:
            raise ValueError("gate library exceeds 8 MiB")
        result = _native.syntax(declaration, self._version, self._library, True)
        nodes = result.root.children if result.root is not None else ()
        if not result.ok or result.truncated or len(nodes) != 1 or nodes[0].kind not in ("Gate", "Opaque"):
            detail = str(result.diagnostics[0]) if result.diagnostics else "expected one gate declaration"
            raise ValueError(detail)
        name = nodes[0].child("name")
        if name is None or not name.value:
            raise ValueError("expected a gate name")
        if name.value in self._gates:
            raise ValueError(f"duplicate gate: {name.value}")
        self._gates[name.value] = declaration
        self._size += size

    def register_rule(self, rule: _Rule) -> None:
        """Append a callable yielding RuleDiagnostic objects for a verified Program."""
        if not callable(rule):
            raise TypeError("rule must be callable")
        self._rules.append(rule)

    def analyze(
        self, source: str, *, filename: str = "<input>", source_id: str = "main.qasm",
        includes: Mapping[str, str] | None = None, dynamic_qubit_indices: bool = False,
    ) -> ExtensionAnalysis:
        """Verify source with the registered library and run rules in order.

        The virtual path is relative to the project root. Native limits apply
        to all files together. A virtual file shadowing the registered
        library path raises ValueError. Rules run only after native success. Callback
        exceptions propagate. Exceeding 1024 findings blocks verification.
        dynamic_qubit_indices enables deferred quantum bounds checks in QASM 3.
        """
        if includes is not None and not isinstance(includes, Mapping):
            raise TypeError("includes must be a mapping")
        library = self._library
        declarations = "\n".join(self._gates.values())

        def files() -> Iterable[tuple[str, str]]:
            if declarations:
                yield library, declarations
            if includes is not None:
                for path, content in includes.items():
                    if (declarations and isinstance(path, str)
                            and normpath(path).endswith("/" + library)):
                        raise ValueError(f"virtual path shadows registered library: {path}")
                    yield path, content

        result = _native.analyze(source, self._version, filename, source_id, files(), dynamic_qubit_indices)
        program = result.program
        findings: list[RuleDiagnostic] = []
        truncated = result.diagnostics_truncated
        if program is not None:
            overflow = False
            for rule in tuple(self._rules):
                for finding in rule(program):
                    if not isinstance(finding, RuleDiagnostic):
                        raise TypeError("rules must yield RuleDiagnostic objects")
                    if finding.primary is not None and not finding.primary._belongs_to(result.sources[0]):
                        raise ValueError("rule diagnostic refers to a different analysis")
                    if len(findings) == _MAX_FINDINGS:
                        overflow = truncated = True
                        findings[-1] = RuleDiagnostic("RULE_LIMIT", "too many rule findings")
                        break
                    findings.append(finding)
                if overflow:
                    break
        if any(d.severity == "error" for d in findings):
            program = None
        return ExtensionAnalysis(
            result.version, result.sources, program, (*result.diagnostics, *findings), truncated,
        )
