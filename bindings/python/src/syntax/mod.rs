//! Single-file frontend views. Python objects are created on access.
mod q2;
mod q3;
mod tokens;

use super::*;
use qasmkit_qasm2 as v2;
use qasmkit_qasm3 as v3;
use tokens::{Piece, TokenStream};

struct Node {
    kind: &'static str,
    role: &'static str,
    span: Option<common::Span>,
    value: Option<String>,
    children: Vec<usize>,
}

struct Tree {
    nodes: Vec<Node>,
}

impl Default for Tree {
    fn default() -> Self {
        Self {
            nodes: vec![Node {
                kind: "Program",
                role: "root",
                span: None,
                value: None,
                children: Vec::new(),
            }],
        }
    }
}

impl Tree {
    fn add(
        &mut self,
        parent: usize,
        role: &'static str,
        kind: &'static str,
        span: Option<common::Span>,
        value: Option<&str>,
    ) -> Result<usize, String> {
        let id = self.nodes.len();
        if id >= 500_000 {
            return Err("syntax tree exceeds 500000 nodes".into());
        }
        self.nodes
            .try_reserve(1)
            .map_err(|_| "cannot allocate syntax tree")?;
        let children = &mut self
            .nodes
            .get_mut(parent)
            .ok_or("invalid syntax parent")?
            .children;
        children
            .try_reserve(1)
            .map_err(|_| "cannot allocate syntax children")?;
        children.push(id);
        self.nodes.push(Node {
            kind,
            role,
            span,
            value: value.map(str::to_owned),
            children: Vec::new(),
        });
        Ok(id)
    }
}

/// Read-only AST node. Children preserve dialect-specific structure.
#[pyclass(frozen, module = "qasmkit")]
pub(crate) struct SyntaxNode {
    dialect: &'static str,
    owner: Arc<Snapshot>,
    tree: Arc<Tree>,
    id: usize,
}

impl SyntaxNode {
    pub(crate) fn dialect(&self) -> &'static str {
        self.dialect
    }
    fn node(&self) -> &Node {
        &self.tree.nodes[self.id]
    }
    fn view(&self, id: usize) -> Self {
        Self {
            dialect: self.dialect,
            owner: self.owner.clone(),
            tree: self.tree.clone(),
            id,
        }
    }
}

#[pymethods]
impl SyntaxNode {
    /// Whether both nodes belong to the same parse snapshot.
    fn _same_tree(&self, other: &SyntaxNode) -> bool {
        Arc::ptr_eq(&self.tree, &other.tree)
    }
    /// Dialect-specific node type, such as QReg, Declare or Call.
    #[getter]
    fn kind(&self) -> &'static str {
        self.node().kind
    }
    /// Field within the parent. Repeated fields share a role.
    #[getter]
    fn role(&self) -> &'static str {
        self.node().role
    }
    /// Identifier, literal, operator or other scalar payload, if present.
    #[getter]
    fn value(&self) -> Option<&str> {
        self.node().value.as_deref()
    }
    /// Original range, or None for fields without a native location.
    #[getter]
    pub(crate) fn span(&self) -> Option<Span> {
        self.owner.span(self.node().span?)
    }
    /// Direct children in field order, including repeated roles.
    #[getter]
    fn children(&self, py: Python<'_>) -> PyResult<Py<PyTuple>> {
        Ok(PyTuple::new(py, self.node().children.iter().map(|&id| self.view(id)))?.unbind())
    }
    /// Return the first direct child with the requested role, or None.
    ///
    /// Args:
    ///     role: Field name, for example "name" or "condition".
    fn child(&self, role: &str) -> Option<Self> {
        self.node()
            .children
            .iter()
            .find(|&&id| self.tree.nodes[id].role == role)
            .map(|&id| self.view(id))
    }
}

/// Result of lex() or parse() on a single source buffer.
#[pyclass(frozen, get_all, module = "qasmkit")]
struct SyntaxResult {
    /// Selected dialect, or None if routing failed.
    version: Option<&'static str>,
    /// Original single-file snapshot.
    source: Py<SourceFile>,
    /// Ordered tokens including trivia and excluding EOF.
    tokens: Py<TokenStream>,
    /// Recovered Program node for parse(), or None for lex() or dispatch failure.
    root: Option<Py<SyntaxNode>>,
    /// Whether this stage succeeded without errors or truncation.
    ok: bool,
    /// Dispatch or frontend diagnostics, in native order.
    diagnostics: Py<PyTuple>,
    /// Whether input, tree or diagnostics were cut short by a frontend budget.
    truncated: bool,
}

#[pymethods]
impl SyntaxResult {
    // EditorDocument validates statement boundaries and retains the ASTs.
    // Construct a fresh source and token snapshot without scanning unchanged text.
    fn _splice(
        &self,
        py: Python<'_>,
        source: &str,
        start: usize,
        end: usize,
        fragment: &SyntaxResult,
    ) -> PyResult<Option<Self>> {
        let old = self.source.get();
        let text = old.text()?;
        let replacement = fragment.source.get().text()?;
        if !self.ok
            || !fragment.ok
            || self.version != fragment.version
            || source.len() > MAX_BYTES
            || start > end
            || end > text.len()
            || source.get(..start) != text.get(..start)
            || source.get(start..start + replacement.len()) != Some(replacement)
            || source.get(start + replacement.len()..) != text.get(end..)
            || !text.is_char_boundary(start)
            || !text.is_char_boundary(end)
        {
            return Ok(None);
        }
        let Some(pieces) =
            self.tokens
                .get()
                .splice(start, end, fragment.tokens.get(), replacement.len())?
        else {
            return Ok(None);
        };
        let mut map = common::SourceMap::new();
        let id = map
            .add_file(old.name()?, source)
            .map_err(|e| PyValueError::new_err(e.to_string()))?;
        let owner = Arc::new(Snapshot::Syntax(map));
        Ok(Some(Self {
            version: self.version,
            source: Py::new(
                py,
                SourceFile {
                    owner: owner.clone(),
                    id: id.as_u32(),
                },
            )?,
            tokens: Py::new(py, TokenStream { owner, pieces })?,
            root: None,
            ok: true,
            diagnostics: PyTuple::empty(py).unbind(),
            truncated: false,
        }))
    }

    /// Return a complete parse tree without running the parser again.
    ///
    /// Returns:
    ///     The same SyntaxNode as root on successful parse().
    ///
    /// Raises:
    ///     QasmSyntaxError: On invalid or truncated input. Inspect result for recovery.
    ///     ValueError: If called on a successful lex() result, which has no tree.
    fn require_root(slf: &Bound<'_, Self>) -> PyResult<Py<SyntaxNode>> {
        let py = slf.py();
        let result = slf.get();
        if result.ok {
            return result
                .root
                .as_ref()
                .map(|root| root.clone_ref(py))
                .ok_or_else(|| {
                    PyValueError::new_err("lex() has no syntax tree. Use parse() instead.")
                });
        }
        let mut phase = if result.root.is_some() {
            "parse"
        } else {
            "lex"
        };
        let mut message = "incomplete OpenQASM syntax result".to_owned();
        for item in result.diagnostics.bind(py).iter() {
            let diagnostic = item.cast::<Diagnostic>()?.get();
            if diagnostic.severity == "error" {
                phase = diagnostic.phase;
                message = diagnostic.__str__()?;
                break;
            }
        }
        let err = QasmSyntaxError::new_err(message);
        let value = err.value(py);
        value.setattr("result", slf)?;
        value.setattr("phase", phase)?;
        value.setattr("diagnostics", &result.diagnostics)?;
        value.setattr("diagnostics_truncated", result.truncated)?;
        Err(err)
    }
}

#[derive(Default)]
struct Output {
    tokens: Vec<Piece>,
    tree: Option<Tree>,
    diagnostics: Vec<common::Diagnostic>,
    failed: bool,
    truncated: bool,
}

fn run(source: &str, version: &str, parse: bool) -> Result<Output, String> {
    let mut out = Output::default();
    if version == "2.0" {
        let opts = v2::ParseOptions::strict()
            .with_allow_missing_version(true)
            .with_max_tokens(crate::frontend::MAX_Q2_TOKENS);
        let check_limit = |diagnostics: &[common::Diagnostic]| {
            if diagnostics
                .iter()
                .any(|d| d.code.as_deref() == Some(v2::diagnostic::Q2L010))
            {
                return Err(tokens::limit_error());
            }
            Ok(())
        };
        let limit =
            std::num::NonZeroUsize::new(MAX_DIAGNOSTICS + 1).ok_or("invalid diagnostic limit")?;
        let (tokens, comments) = if parse {
            let (p, tokens) = v2::parse_with_tokens_limited(source, &opts, limit);
            check_limit(&p.diagnostics)?;
            let mut tree = Tree::default();
            q2::project(&mut tree, &p.program)?;
            out.tree = Some(tree);
            out.failed = p.has_errors();
            out.diagnostics = p.diagnostics;
            (tokens, p.comments)
        } else {
            let l = v2::lex_limited(source, &opts, limit);
            check_limit(&l.diagnostics)?;
            out.failed = l.has_errors();
            out.diagnostics = l.diagnostics;
            (l.tokens, l.comments)
        };
        out.tokens = tokens::from_v2(source, tokens, comments)?;
    } else {
        let opts = v3::ParseOptions {
            default_version: common::Version::new(3, u32::from(version == "3.1")),
            max_bytes: MAX_BYTES,
            ..Default::default()
        };
        let tokens = if parse {
            let p = v3::parse_with_options(source, &opts);
            let mut tree = Tree::default();
            q3::project(&mut tree, &p.program)?;
            out.tree = Some(tree);
            out.diagnostics = p.diagnostics;
            out.failed = p.failed;
            out.truncated = p.truncated;
            p.tokens
        } else {
            let l = v3::lex_with_options(source, &opts);
            out.diagnostics = l.diagnostics;
            out.failed = l.failed;
            out.truncated = l.truncated;
            l.tokens
        };
        out.tokens = tokens::from_v3(tokens)?;
    }
    if let Some(tree) = &mut out.tree {
        tree.nodes[0].span = Some(common::Span::new(
            common::SourceId::ROOT,
            0,
            source.len() as u32,
        ));
    }
    out.truncated |= out.diagnostics.len() > MAX_DIAGNOSTICS;
    Ok(out)
}

#[pyfunction]
fn syntax(
    py: Python<'_>,
    source: &str,
    version: &str,
    filename: &str,
    parse: bool,
) -> PyResult<SyntaxResult> {
    validate_root(source, version, filename)?;
    let (owner, version, phase, out) = py
        .detach(|| -> Result<_, String> {
            let mut map = common::SourceMap::new();
            let id = map.add_file(filename, source).map_err(|e| e.to_string())?;
            let owner = Arc::new(Snapshot::Syntax(map));
            match route::detect(source, version) {
                Ok(v) => Ok((
                    owner,
                    Some(v),
                    if parse { "parse" } else { "lex" },
                    run(source, v, parse)?,
                )),
                // A known dialect can still tokenize an unfinished header.
                // Keep the dispatch error and never override a valid conflicting header.
                Err((start, end, message))
                    if version != "auto" && route::detect(source, "auto").is_err() =>
                {
                    let v = match version {
                        "2.0" => "2.0",
                        "3.0" => "3.0",
                        _ => "3.1",
                    };
                    let mut out = run(source, v, parse)?;
                    out.failed = true;
                    out.diagnostics
                        .insert(0, dispatch_error(id, start, end, message));
                    out.truncated |= out.diagnostics.len() > MAX_DIAGNOSTICS;
                    Ok((owner, Some(v), if parse { "parse" } else { "lex" }, out))
                }
                Err((start, end, message)) => Ok((
                    owner,
                    None,
                    "dispatch",
                    Output {
                        diagnostics: vec![dispatch_error(id, start, end, message)],
                        failed: true,
                        ..Default::default()
                    },
                )),
            }
        })
        .map_err(PyValueError::new_err)?;
    let diagnostics = out
        .diagnostics
        .iter()
        .take(MAX_DIAGNOSTICS)
        .map(|d| {
            project(
                py,
                &owner,
                if d.code.as_deref() == Some("PY001") {
                    "dispatch"
                } else {
                    phase
                },
                d,
            )
        })
        .collect::<PyResult<Vec<_>>>()?;
    Ok(SyntaxResult {
        version,
        source: Py::new(
            py,
            SourceFile {
                owner: owner.clone(),
                id: common::SourceId::ROOT.as_u32(),
            },
        )?,
        tokens: Py::new(
            py,
            TokenStream {
                owner: owner.clone(),
                pieces: out.tokens,
            },
        )?,
        root: out
            .tree
            .map(|tree| {
                Py::new(
                    py,
                    SyntaxNode {
                        dialect: version
                            .ok_or_else(|| PyValueError::new_err("missing syntax dialect"))?,
                        owner,
                        tree: Arc::new(tree),
                        id: 0,
                    },
                )
            })
            .transpose()?,
        ok: !out.failed && !out.truncated,
        diagnostics: PyTuple::new(py, diagnostics)?.unbind(),
        truncated: out.truncated,
    })
}

pub(super) fn register(m: &Bound<'_, PyModule>) -> PyResult<()> {
    m.add_function(wrap_pyfunction!(self::syntax, m)?)?;
    m.add_class::<SyntaxNode>()?;
    m.add_class::<SyntaxResult>()?;
    m.add_class::<TokenStream>()?;
    m.add_class::<tokens::Token>()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn syntax_is_independent_of_semantics_and_lexing_is_lossless() {
        for (version, source) in [
            (
                "2.0",
                " \t// λ\r\ninclude \"missing.inc\"; custom q; // end",
            ),
            ("3.1", "/* λ */\r\ninclude \"missing.inc\"; custom q;"),
        ] {
            for parse in [false, true] {
                let out = run(source, version, parse).unwrap();
                assert!(!out.failed && !out.truncated);
                assert_eq!(out.tree.is_some(), parse);
                assert_eq!(tokens::reconstruct(source, &out.tokens), source);
            }
        }
    }

    #[test]
    fn diagnostic_budgets_preserve_tokens() {
        for version in ["2.0", "3.0"] {
            let source = "? ".repeat(1500);
            let out = run(&source, version, true).unwrap();
            assert!(out.failed && out.truncated);
            assert!(out.diagnostics.len() <= MAX_DIAGNOSTICS + 1);
            assert_eq!(tokens::reconstruct(&source, &out.tokens), source);
        }
    }
}
