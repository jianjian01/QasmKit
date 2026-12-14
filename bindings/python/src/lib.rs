//! Immutable Python views over one frontend invocation.
#![forbid(unsafe_code)]

mod circuit;
mod emit;
mod expressions;
mod frontend;
mod lower;
mod route;
mod sample;
mod semantic;
mod syntax;

use circuit::{Circuit, CircuitStats};
use std::sync::Arc;

pyo3::create_exception!(
    qasmkit,
    QasmKitError,
    PyValueError,
    "Base class for failures while processing OpenQASM. Argument and I/O errors use built-ins."
);
pyo3::create_exception!(
    qasmkit,
    EmitError,
    QasmKitError,
    "Report a failure to emit canonical OpenQASM from a verified program."
);
pyo3::create_exception!(
    qasmkit,
    QasmSyntaxError,
    QasmKitError,
    "Report an unsuccessful strict syntax check.

Attributes:
    result: Original SyntaxResult, including any recovered tree.
    phase: Stage reporting the first error.
    diagnostics: Original tuple of diagnostics.
    diagnostics_truncated: Whether the syntax result was truncated."
);
pyo3::create_exception!(
    qasmkit,
    CircuitError,
    QasmKitError,
    "Report a failure after verification.

Attributes:
    phase: Failed operation ('lower', 'stats' or 'sample').
    diagnostics: Tuple of structured diagnostics for this operation.
    diagnostics_truncated: Whether the binding omitted diagnostics."
);

use pyo3::exceptions::{PyRuntimeError, PyValueError};
use pyo3::prelude::*;
use pyo3::types::PyTuple;
use qasmkit_common as common;

const MAX_BYTES: usize = 8 << 20;
const MAX_INCLUDES: usize = 256;
const MAX_DIAGNOSTICS: usize = 1024;

enum Snapshot {
    Analysis(frontend::Output),
    Syntax(common::SourceMap),
    Dispatch(common::SourceMap, common::Diagnostic),
}

impl Snapshot {
    fn sources(&self) -> &common::SourceMap {
        match self {
            Self::Analysis(out) => out.sources(),
            Self::Dispatch(map, _) | Self::Syntax(map) => map,
        }
    }

    fn span(self: &Arc<Self>, raw: common::Span) -> Option<Span> {
        self.sources().slice(raw)?;
        Some(Span {
            file: SourceFile {
                owner: Arc::clone(self),
                id: raw.source.as_u32(),
            },
            raw,
        })
    }
}

/// Source snapshot. Offsets count UTF-8 bytes.
#[pyclass(frozen, module = "qasmkit")]
struct SourceFile {
    owner: Arc<Snapshot>,
    /// Index within this analysis only, starting at zero.
    #[pyo3(get)]
    id: u32,
}

impl SourceFile {
    fn file(&self) -> PyResult<&common::SourceFile> {
        self.owner
            .sources()
            .get(common::SourceId::new(self.id))
            .ok_or_else(|| PyRuntimeError::new_err("missing source"))
    }
}

fn invalid_offset() -> PyErr {
    PyValueError::new_err("expected a UTF-8 byte boundary within the source")
}

#[pymethods]
impl SourceFile {
    fn _semantic(&self) -> PyResult<Option<semantic::SemanticModel>> {
        match &*self.owner {
            Snapshot::Analysis(_) => semantic::model(&self.owner).map(Some),
            _ => Ok(None),
        }
    }

    /// Display name for this source.
    #[getter]
    fn name(&self) -> PyResult<&str> {
        Ok(self.file()?.name())
    }
    /// Original text with line endings preserved.
    #[getter]
    fn text(&self) -> PyResult<&str> {
        Ok(self.file()?.text())
    }

    fn __repr__(&self) -> PyResult<String> {
        Ok(format!(
            "SourceFile(id={}, name={:?})",
            self.id,
            self.name()?
        ))
    }

    /// Return one-based line and Unicode scalar column.
    ///
    /// Args:
    ///     offset: Zero-based UTF-8 byte offset, including end of file.
    ///
    /// Raises:
    ///     ValueError: If the offset is outside the text or splits a character.
    ///     OverflowError: If the offset exceeds the signed 64-bit range.
    fn line_col(&self, offset: i64) -> PyResult<(u32, u32)> {
        let p = self
            .file()?
            .line_col(offset.try_into().map_err(|_| invalid_offset())?)
            .ok_or_else(invalid_offset)?;
        Ok((p.line, p.column))
    }

    /// Convert a zero-based UTF-16 position to a UTF-8 byte offset.
    ///
    /// Args:
    ///     line: Zero-based line index.
    ///     character: UTF-16 column before the line terminator.
    ///
    /// Raises:
    ///     ValueError: For missing lines, invalid columns or split surrogate pairs.
    ///     OverflowError: For coordinates outside signed 64-bit range.
    fn offset_at(&self, line: i64, character: i64) -> PyResult<u32> {
        let invalid = || PyValueError::new_err("expected a UTF-16 position within the source");
        let file = self.file()?;
        let line = usize::try_from(line).map_err(|_| invalid())?;
        let range = file.line_span(line).ok_or_else(invalid)?;
        let target = u32::try_from(character).map_err(|_| invalid())?;
        // UTF-16 columns are monotone at UTF-8 boundaries. Use the native
        // checkpoints even for very long lines without copying the line.
        let mut lo = range.start;
        let mut hi = range.end;
        while lo <= hi {
            let mut mid = lo + (hi - lo) / 2;
            while mid > lo && !file.text().is_char_boundary(mid as usize) {
                mid -= 1;
            }
            match file
                .utf16_position(mid)
                .ok_or_else(invalid)?
                .character
                .cmp(&target)
            {
                std::cmp::Ordering::Equal => return Ok(mid),
                std::cmp::Ordering::Greater if mid > 0 => hi = mid - 1,
                std::cmp::Ordering::Greater => break,
                std::cmp::Ordering::Less => {
                    lo = mid + 1;
                    while lo <= hi && !file.text().is_char_boundary(lo as usize) {
                        lo += 1;
                    }
                }
            }
        }
        Err(invalid())
    }

    /// Return zero-based line and UTF-16 code unit column for LSP.
    ///
    /// Args:
    ///     offset: Zero-based UTF-8 byte offset, including end of file.
    ///
    /// Raises:
    ///     ValueError: If the offset is outside the text or splits a character.
    ///     OverflowError: If the offset exceeds the signed 64-bit range.
    fn utf16_position(&self, offset: i64) -> PyResult<(u32, u32)> {
        let p = self
            .file()?
            .utf16_position(offset.try_into().map_err(|_| invalid_offset())?)
            .ok_or_else(invalid_offset)?;
        Ok((p.line, p.character))
    }
}

/// Half-open UTF-8 byte range tied to its original source snapshot.
#[pyclass(frozen, module = "qasmkit")]
struct Span {
    file: SourceFile,
    raw: common::Span,
}

#[pymethods]
impl Span {
    fn _belongs_to(&self, source: &SourceFile) -> bool {
        Arc::ptr_eq(&self.file.owner, &source.owner)
    }

    /// Index into the owning analysis’s sources tuple.
    #[getter]
    fn source_id(&self) -> u32 {
        self.file.id
    }
    /// Inclusive start offset in UTF-8 bytes.
    #[getter]
    fn start(&self) -> u32 {
        self.raw.start
    }
    /// Exclusive end offset in UTF-8 bytes.
    #[getter]
    fn end(&self) -> u32 {
        self.raw.end
    }
    /// Display name of the source containing the range.
    #[getter]
    fn filename(&self) -> PyResult<&str> {
        self.file.name()
    }
    /// One-based line of the start position.
    #[getter]
    fn line(&self) -> PyResult<u32> {
        Ok(self.file.line_col(self.start().into())?.0)
    }
    /// One-based Unicode scalar column of the start position.
    #[getter]
    fn column(&self) -> PyResult<u32> {
        Ok(self.file.line_col(self.start().into())?.1)
    }
    /// Return the exact substring from the original snapshot.
    fn text(&self) -> PyResult<&str> {
        self.file.file()?.slice(self.raw).ok_or_else(invalid_offset)
    }
}

/// A verified program. Its source views keep the native analysis alive.
#[pyclass(frozen, module = "qasmkit")]
struct Program {
    owner: Arc<Snapshot>,
    /// Effective version string (2.0, 3.0 or 3.1).
    #[pyo3(get)]
    version: &'static str,
    /// Source snapshots in source ID order, root first.
    #[pyo3(get)]
    sources: Py<PyTuple>,
}

#[pymethods]
impl Program {
    /// Declarations, types and resolved references of this verified program.
    #[getter]
    fn semantic(&self) -> PyResult<semantic::SemanticModel> {
        semantic::model(&self.owner)
    }

    /// Locations of opaque cal and defcal statements, including those in includes.
    ///
    /// The frontend checks surrounding OpenQASM syntax but does not validate the
    /// calibration language inside these bodies. A grammar directive alone
    /// contributes no entry.
    #[getter]
    fn opaque_calibrations<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyTuple>> {
        use qasmkit_qasm3::semantic::CalibrationKind;
        let Snapshot::Analysis(frontend::Output::V3(out)) = &*self.owner else {
            return Ok(PyTuple::empty(py));
        };
        let sites = out
            .resolved()
            .calibrations
            .iter()
            .filter(|c| matches!(c.kind, CalibrationKind::Cal | CalibrationKind::Defcal))
            .filter_map(|c| self.owner.span(c.span))
            .collect::<Vec<_>>();
        PyTuple::new(py, sites)
    }

    /// Return canonical root text with include directives preserved.
    ///
    /// Pass the original source_id and includes to loads() when reloading.
    ///
    /// Raises:
    ///     EmitError: If emission fails or the output exceeds the limit
    ///         (8 MiB for OpenQASM 2 or 4 MiB for OpenQASM 3).
    fn to_source(&self, py: Python<'_>) -> PyResult<String> {
        let Snapshot::Analysis(out) = &*self.owner else {
            return Err(PyRuntimeError::new_err("missing verified program"));
        };
        py.detach(|| emit::render(out, self.version))
            .map_err(EmitError::new_err)
    }

    /// Return a verified Circuit without inserting implicit resets.
    ///
    /// Raises:
    ///     CircuitError: If lowering fails, for example when OpenQASM 3
    ///         uses an uninitialized qubit or unsupported timing syntax.
    fn to_ir(&self, py: Python<'_>) -> PyResult<Circuit> {
        let Snapshot::Analysis(out) = &*self.owner else {
            return Err(PyRuntimeError::new_err("missing verified program"));
        };
        let ir = py
            .detach(|| lower::lower(out))
            .map_err(|ds| stage_error(py, &self.owner, "lower", &ds))?;
        Ok(Circuit {
            ir,
            owner: Arc::clone(&self.owner),
        })
    }

    fn __repr__(&self, py: Python<'_>) -> String {
        format!(
            "Program(version={:?}, source_count={})",
            self.version,
            self.sources.bind(py).len()
        )
    }
}

/// A primary or secondary annotation attached to a diagnostic.
#[pyclass(frozen, get_all, module = "qasmkit")]
struct Label {
    /// Annotation role, either primary or secondary.
    style: &'static str,
    /// Optional explanatory text for this label.
    message: Option<String>,
    /// Annotated source range, or None if unavailable.
    span: Option<Py<Span>>,
}

/// A message from one processing phase, with optional source locations.
#[pyclass(frozen, get_all, module = "qasmkit")]
struct Diagnostic {
    /// Processing stage (dispatch, lex, parse, analysis, lower, stats or sample).
    phase: &'static str,
    /// Message level (error, warning or note).
    severity: &'static str,
    /// Diagnostic code, or None if the producer supplied no code.
    code: Option<String>,
    /// Human-readable explanation. Use code for programmatic checks.
    message: String,
    /// Primary source range, or None if unavailable.
    primary: Option<Py<Span>>,
    /// Tuple of primary and secondary annotations.
    labels: Py<PyTuple>,
    /// Tuple of additional explanatory strings.
    notes: Py<PyTuple>,
}

#[pymethods]
impl Diagnostic {
    fn __str__(&self) -> PyResult<String> {
        let mut text = String::new();
        if let Some(span) = &self.primary {
            let span = span.get();
            text = format!("{}:{}:{}: ", span.filename()?, span.line()?, span.column()?);
        }
        if let Some(code) = &self.code {
            text.push_str(&format!("[{code}] "));
        }
        text.push_str(&self.message);
        Ok(text)
    }
}

fn stage_error(
    py: Python<'_>,
    owner: &Arc<Snapshot>,
    phase: &'static str,
    raw: &[common::Diagnostic],
) -> PyErr {
    let build = || -> PyResult<PyErr> {
        let diagnostics = raw
            .iter()
            .take(MAX_DIAGNOSTICS)
            .map(|d| project(py, owner, phase, d))
            .collect::<PyResult<Vec<_>>>()?;
        let message = match diagnostics
            .iter()
            .find(|d| d.severity == "error")
            .or(diagnostics.first())
        {
            Some(d) => d.__str__()?,
            None => format!("{phase} failed"),
        };
        let err = CircuitError::new_err(message);
        let value = err.value(py);
        value.setattr("phase", phase)?;
        value.setattr("diagnostics", PyTuple::new(py, diagnostics)?)?;
        value.setattr("diagnostics_truncated", raw.len() > MAX_DIAGNOSTICS)?;
        Ok(err)
    };
    build().unwrap_or_else(|err| err)
}

fn project(
    py: Python<'_>,
    owner: &Arc<Snapshot>,
    phase: &'static str,
    d: &common::Diagnostic,
) -> PyResult<Diagnostic> {
    let span = |s| owner.span(s).map(|value| Py::new(py, value)).transpose();
    let labels = d
        .labels
        .iter()
        .map(|label| {
            Ok(Label {
                style: match label.style {
                    common::LabelStyle::Primary => "primary",
                    common::LabelStyle::Secondary => "secondary",
                },
                message: label.message.clone(),
                span: span(label.span)?,
            })
        })
        .collect::<PyResult<Vec<_>>>()?;
    Ok(Diagnostic {
        phase,
        severity: d.severity.as_str(),
        code: d.code.clone(),
        message: d.message.clone(),
        primary: d.primary_span().map(span).transpose()?.flatten(),
        labels: PyTuple::new(py, labels)?.unbind(),
        notes: PyTuple::new(py, &d.notes)?.unbind(),
    })
}

#[pyclass(frozen, get_all)]
struct ResultView {
    version: Option<&'static str>,
    sources: Py<PyTuple>,
    program: Option<Py<Program>>,
    diagnostics: Py<PyTuple>,
    diagnostics_truncated: bool,
}

fn dispatch_error(
    id: common::SourceId,
    start: usize,
    end: usize,
    message: &str,
) -> common::Diagnostic {
    common::Diagnostic::error(message)
        .with_code("PY001")
        .with_label(common::Label::primary(common::Span::new(
            id,
            start as u32,
            end as u32,
        )))
}

fn validate_root(source: &str, version: &str, filename: &str) -> PyResult<()> {
    if !matches!(version, "auto" | "2.0" | "3.0" | "3.1") {
        return Err(PyValueError::new_err(
            "version must be 'auto', '2.0', '3.0' or '3.1'",
        ));
    }
    if source.len() > MAX_BYTES {
        return Err(PyValueError::new_err("root source exceeds 8 MiB"));
    }
    if filename.len() > 4096 {
        return Err(PyValueError::new_err("filename exceeds 4096 bytes"));
    }
    Ok(())
}

#[pyfunction(signature = (source, version, filename, source_id, includes, dynamic_qubit_indices=false))]
fn analyze(
    py: Python<'_>,
    source: &str,
    version: &str,
    filename: &str,
    source_id: &str,
    includes: &Bound<'_, PyAny>,
    dynamic_qubit_indices: bool,
) -> PyResult<ResultView> {
    validate_root(source, version, filename)?;
    // Mapping values may be produced lazily. Charge each before requesting more.
    let mut files = Vec::new();
    let mut remaining = 16usize << 20;
    for item in includes.try_iter()? {
        if files.len() == MAX_INCLUDES {
            return Err(PyValueError::new_err("includes exceeds 256 entries"));
        }
        let item = item?;
        let (name, text): (&str, &str) = item.extract()?;
        if name.len() > 4096 || text.len() > MAX_BYTES || text.len() > remaining {
            return Err(PyValueError::new_err("virtual include exceeds byte budget"));
        }
        remaining -= text.len();
        files.push((name.to_owned(), text.to_owned()));
    }
    let (version, snapshot) = py
        .detach(move || -> Result<_, String> {
            match route::detect(source, version) {
                Ok(v) => Ok((
                    Some(v),
                    Snapshot::Analysis(frontend::analyze_with_options(
                        v,
                        filename,
                        source_id,
                        source,
                        files,
                        dynamic_qubit_indices,
                    )?),
                )),
                Err((start, end, message)) => {
                    frontend::validate_paths(source_id, &files)?;
                    let mut map = common::SourceMap::new();
                    let id = map.add_file(filename, source).map_err(|e| e.to_string())?;
                    let diagnostic = dispatch_error(id, start, end, message);
                    Ok((None, Snapshot::Dispatch(map, diagnostic)))
                }
            }
        })
        .map_err(PyValueError::new_err)?;
    let owner = Arc::new(snapshot);
    let sources = PyTuple::new(
        py,
        owner.sources().files().iter().map(|f| SourceFile {
            owner: Arc::clone(&owner),
            id: f.id().as_u32(),
        }),
    )?
    .unbind();
    let (phase, ok, truncated, raw) = match &*owner {
        Snapshot::Syntax(_) => return Err(PyRuntimeError::new_err("expected analysis")),
        Snapshot::Analysis(out) => ("analysis", out.ok(), out.truncated(), out.diagnostics()),
        Snapshot::Dispatch(_, d) => ("dispatch", false, false, std::slice::from_ref(d)),
    };
    let diagnostics = raw
        .iter()
        .take(MAX_DIAGNOSTICS)
        .map(|d| project(py, &owner, phase, d))
        .collect::<PyResult<Vec<_>>>()?;
    let program = version
        .filter(|_| ok)
        .map(|version| {
            Py::new(
                py,
                Program {
                    owner: Arc::clone(&owner),
                    version,
                    sources: sources.clone_ref(py),
                },
            )
        })
        .transpose()?;
    Ok(ResultView {
        version,
        sources,
        program,
        diagnostics: PyTuple::new(py, diagnostics)?.unbind(),
        diagnostics_truncated: truncated || raw.len() > MAX_DIAGNOSTICS,
    })
}

fn pep440_version(version: &str) -> String {
    let Some((base, pre)) = version.split_once('-') else {
        return version.to_owned();
    };
    for (prefix, tag) in [
        ("alpha.", "a"),
        ("alpha", "a"),
        ("beta.", "b"),
        ("beta", "b"),
        ("rc.", "rc"),
        ("rc", "rc"),
    ] {
        if let Some(num) = pre.strip_prefix(prefix)
            && !num.is_empty()
            && num.bytes().all(|b| b.is_ascii_digit())
        {
            return format!("{base}{tag}{num}");
        }
    }
    version.to_owned()
}

#[pymodule]
fn _native(m: &Bound<'_, PyModule>) -> PyResult<()> {
    syntax::register(m)?;
    semantic::register(m)?;
    m.add_function(wrap_pyfunction!(analyze, m)?)?;
    m.add_class::<SourceFile>()?;
    m.add_class::<Span>()?;
    m.add_class::<Label>()?;
    m.add_class::<Diagnostic>()?;
    m.add_class::<Program>()?;
    m.add_class::<Circuit>()?;
    m.add_class::<CircuitStats>()?;
    m.add("QasmKitError", m.py().get_type::<QasmKitError>())?;
    m.add("QasmSyntaxError", m.py().get_type::<QasmSyntaxError>())?;
    m.add("EmitError", m.py().get_type::<EmitError>())?;
    m.add("CircuitError", m.py().get_type::<CircuitError>())?;
    m.add("MAX_BYTES", MAX_BYTES)?;
    m.add("MAX_INCLUDES", MAX_INCLUDES)?;
    m.add("__version__", pep440_version(env!("CARGO_PKG_VERSION")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn native_module_projects_program_and_lowering_exception() {
        Python::initialize();
        Python::attach(|py| {
            let module = PyModule::new(py, "_native").unwrap();
            _native(&module).unwrap();
            let result = module
                .getattr("analyze")
                .unwrap()
                .call1((
                    "OPENQASM 3; qubit q; U(0,0,0) q;",
                    "auto",
                    "editor",
                    "main",
                    PyTuple::empty(py),
                ))
                .unwrap();
            let program = result.getattr("program").unwrap();
            drop(result);
            let error = program.call_method0("to_ir").unwrap_err();
            assert!(error.is_instance_of::<CircuitError>(py));
            let diagnostic = error
                .value(py)
                .getattr("diagnostics")
                .unwrap()
                .get_item(0)
                .unwrap();
            drop(error);
            assert_eq!(
                diagnostic
                    .getattr("code")
                    .unwrap()
                    .extract::<String>()
                    .unwrap(),
                "Q3C002"
            );
            let primary = diagnostic.getattr("primary").unwrap();
            assert_eq!(
                primary
                    .getattr("filename")
                    .unwrap()
                    .extract::<String>()
                    .unwrap(),
                "editor"
            );
            assert!(
                !primary
                    .call_method0("text")
                    .unwrap()
                    .extract::<String>()
                    .unwrap()
                    .is_empty()
            );
        });
    }

    #[test]
    fn pep440_version_normalizes_cargo_prereleases() {
        assert_eq!(pep440_version("0.1.0"), "0.1.0");
        assert_eq!(pep440_version("0.1.0-alpha.0"), "0.1.0a0");
        assert_eq!(pep440_version("0.1.0-beta.2"), "0.1.0b2");
        assert_eq!(pep440_version("0.1.0-rc.1"), "0.1.0rc1");
        assert_eq!(pep440_version("0.1.0-alpha0"), "0.1.0a0");
    }

    #[test]
    fn invalid_spans_do_not_escape_the_source_map() {
        let mut map = common::SourceMap::new();
        let id = map.add_file("buffer", "λ").unwrap();
        let owner = Arc::new(Snapshot::Dispatch(map, common::Diagnostic::error("test")));
        assert!(owner.span(common::Span::new(id, 0, 2)).is_some());
        assert!(owner.span(common::Span::new(id, 1, 2)).is_none());
        assert!(
            owner
                .span(common::Span::new(common::SourceId::new(1), 0, 0))
                .is_none()
        );
    }
}
