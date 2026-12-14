//! Immutable projections of frontend binding tables, including partial analyses.
use crate::{Snapshot, Span, frontend::Output};
use pyo3::{
    exceptions::{PyIndexError, PyRuntimeError},
    prelude::*,
    types::PyTuple,
};
use qasmkit_qasm2::resolved as q2;
use qasmkit_qasm3::semantic as q3;
use std::sync::Arc;

/// Type of an expression, declaration or callable in its source dialect.
#[derive(Clone, Default, PartialEq, Eq, Hash)]
#[pyclass(frozen, eq, hash, module = "qasmkit", skip_from_py_object)]
pub(crate) struct SemanticType {
    /// Scalar element or callable type name.
    #[pyo3(get)]
    pub(crate) name: &'static str,
    /// Bit width or register length, when specified.
    #[pyo3(get)]
    width: Option<usize>,
    /// True for a single scalar, including a scalar qubit.
    #[pyo3(get)]
    scalar: bool,
    shape: Vec<usize>,
    /// Number of non-quantum parameters, or None for data.
    #[pyo3(get)]
    parameters: Option<usize>,
    /// Number of quantum operands, or None for data.
    #[pyo3(get)]
    qubits: Option<usize>,
}

#[pymethods]
impl SemanticType {
    /// Array dimensions in declaration order, empty for non-arrays.
    #[getter]
    fn shape<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyTuple>> {
        PyTuple::new(py, &self.shape)
    }
}

impl SemanticType {
    pub(crate) fn data(name: &'static str, width: Option<usize>, scalar: bool) -> Self {
        Self {
            name,
            width,
            scalar,
            ..Self::default()
        }
    }
    fn callable(name: &'static str, parameters: usize, qubits: usize) -> Self {
        Self {
            name,
            parameters: Some(parameters),
            qubits: Some(qubits),
            ..Self::default()
        }
    }
    pub(crate) fn value(v: q3::Value) -> Self {
        use q3::ScalarType as S;
        let element = match v {
            q3::Value::Array { element, .. } => Some(element),
            _ => v.scalar_type(),
        };
        let mut ty = match element {
            Some(S::Bool) => Self::data("bool", None, true),
            Some(S::Integer(w, u)) => Self::data(if u { "uint" } else { "int" }, w, true),
            Some(S::Float(w)) => Self::data("float", Some(w), true),
            Some(S::Angle(w)) => Self::data("angle", w, true),
            Some(S::Complex(w)) => Self::data("complex", w, true),
            Some(S::Bits(w, s)) => Self::data("bit", Some(w), s),
            Some(S::Duration) => Self::data("duration", None, true),
            None if matches!(v, q3::Value::Stretch) => Self::data("stretch", None, true),
            None => Self::data("error", None, false),
        };
        if let q3::Value::Array { shape, .. } = v {
            ty.shape.extend(shape.dims.iter().take(shape.rank));
            ty.scalar = false;
        }
        ty
    }
}

/// A declaration. Its ID indexes symbols in this model only.
#[derive(Clone)]
#[pyclass(frozen, module = "qasmkit", skip_from_py_object)]
struct Symbol {
    /// Zero-based index in this model’s symbols tuple.
    #[pyo3(get)]
    id: usize,
    /// Spelling in the source program.
    #[pyo3(get)]
    name: String,
    /// Declaration category such as quantum, gate or value.
    #[pyo3(get)]
    kind: &'static str,
    /// OpenQASM 3 expansion instance, or None in OpenQASM 2.
    #[pyo3(get)]
    instance: Option<usize>,
    /// Owning gate ID for OpenQASM 2 formals, otherwise None.
    #[pyo3(get)]
    parent_id: Option<usize>,
    span: Option<qasmkit_common::Span>,
    owner: Arc<Snapshot>,
    ty: SemanticType,
}

#[pymethods]
impl Symbol {
    /// Declared type or callable arity.
    #[getter]
    fn r#type(&self) -> SemanticType {
        self.ty.clone()
    }
    /// Original source range, if available.
    #[getter]
    fn span(&self) -> Option<Span> {
        self.owner.span(self.span?)
    }
}

/// A bound name use, linked to a declaration by symbol_id.
#[derive(Clone)]
#[pyclass(frozen, module = "qasmkit", skip_from_py_object)]
struct Reference {
    /// Index of the referenced declaration in this model’s symbols tuple.
    #[pyo3(get)]
    symbol_id: usize,
    /// OpenQASM 3 expansion instance, or None in OpenQASM 2.
    #[pyo3(get)]
    instance: Option<usize>,
    span: qasmkit_common::Span,
    owner: Arc<Snapshot>,
}
#[pymethods]
impl Reference {
    /// Original source range, if available.
    #[getter]
    fn span(&self) -> Option<Span> {
        self.owner.span(self.span)
    }
}

/// A deferred obligation for a backend executing an OpenQASM 3 program.
#[pyclass(frozen, module = "qasmkit")]
struct RuntimeCheck {
    /// Predicate category, such as bounds or nonzero_step.
    #[pyo3(get)]
    kind: &'static str,
    /// Dimension length for bounds checks, otherwise None.
    #[pyo3(get)]
    width: Option<usize>,
    /// Expansion occurrence to which this check belongs.
    #[pyo3(get)]
    instance: usize,
    /// Location requiring this check.
    #[pyo3(get)]
    span: Option<Py<Span>>,
}

/// Declarations and successfully resolved uses in one analysis snapshot.
#[pyclass(frozen, module = "qasmkit")]
pub(crate) struct SemanticModel {
    symbols: Vec<Symbol>,
    references: Vec<Reference>,
    expressions: crate::expressions::Index,
}

#[pymethods]
impl SemanticModel {
    /// Dynamic bounds, stride, distinctness and timing obligations in analysis order.
    #[getter]
    fn runtime_checks<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyTuple>> {
        use q3::RuntimeCheckKind::*;
        let owner = self.expressions.owner();
        let Snapshot::Analysis(Output::V3(out)) = &**owner else {
            return Ok(PyTuple::empty(py));
        };
        let checks = out
            .resolved()
            .runtime_checks
            .iter()
            .map(|check| {
                let (kind, width) = match check.kind {
                    Bounds(_, n) => ("bounds", Some(n)),
                    NonzeroStep(_) => ("nonzero_step", None),
                    Distinct => ("distinct", None),
                    DeviceCycle => ("device_cycle", None),
                    TimingSchedule => ("timing_schedule", None),
                };
                Ok(RuntimeCheck {
                    kind,
                    width,
                    instance: check.instance,
                    span: owner.span(check.span).map(|s| Py::new(py, s)).transpose()?,
                })
            })
            .collect::<PyResult<Vec<_>>>()?;
        PyTuple::new(py, checks)
    }

    /// Expression occurrences sorted by source ID, start, end and expansion instance.
    #[getter]
    fn expressions<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyTuple>> {
        self.expressions.all(py)
    }

    /// Look up the expression occupying a syntax node's exact byte range.
    ///
    /// Args:
    ///     node: Node parsed from the same text in the same dialect.
    ///     source_id: Index in Analysis.sources, defaulting to the root.
    ///     instance: OpenQASM 3 expansion index for a repeated include.
    ///
    /// Returns:
    ///     The inferred type, or None for an untyped or absent expression.
    ///
    /// Raises:
    ///     ValueError: On stale text, dialect mismatch or ambiguous inference.
    ///     IndexError: On an unknown source or expansion occurrence.
    ///     OverflowError: On a negative or oversized index.
    #[pyo3(signature = (node, *, source_id=0, instance=None))]
    fn type_of(
        &self,
        node: &crate::syntax::SyntaxNode,
        source_id: u32,
        instance: Option<usize>,
    ) -> PyResult<Option<SemanticType>> {
        self.expressions.type_of(node, source_id, instance)
    }

    /// Look up an expression by exact UTF-8 bounds in the analyzed revision.
    ///
    /// Args:
    ///     start: Inclusive byte offset.
    ///     end: Exclusive byte offset.
    ///     source_id: Index in Analysis.sources, defaulting to the root.
    ///     instance: OpenQASM 3 expansion index, optional for unambiguous results.
    ///
    /// Returns:
    ///     The inferred type or None if no typed expression has these bounds.
    ///
    /// Raises:
    ///     ValueError: On invalid boundaries, ambiguity or a QASM 2 instance.
    ///     IndexError: On an unknown source or expansion occurrence.
    ///     OverflowError: On a negative or oversized index.
    #[pyo3(signature = (start, end, *, source_id=0, instance=None))]
    fn type_at(
        &self,
        start: u32,
        end: u32,
        source_id: u32,
        instance: Option<usize>,
    ) -> PyResult<Option<SemanticType>> {
        self.expressions.type_at(start, end, source_id, instance)
    }

    /// Tuple of declarations in symbol ID order.
    #[getter]
    fn symbols<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyTuple>> {
        PyTuple::new(py, self.symbols.iter().cloned())
    }
    /// Tuple of uses with resolved declarations.
    #[getter]
    fn references<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyTuple>> {
        PyTuple::new(py, self.references.iter().cloned())
    }
    /// Find all declarations with this spelling, including shadowed names.
    fn symbols_named<'py>(&self, py: Python<'py>, name: &str) -> PyResult<Bound<'py, PyTuple>> {
        PyTuple::new(
            py,
            self.symbols
                .iter()
                .filter(|s| s.name == name)
                .cloned()
                .collect::<Vec<_>>(),
        )
    }
    /// Return the uses of one declaration in this model.
    ///
    /// Args:
    ///     symbol_id: Index in symbols, obtained from Symbol.id.
    ///
    /// Raises:
    ///     IndexError: If the ID does not exist.
    ///     OverflowError: If the integer is outside the platform index range.
    fn references_to<'py>(
        &self,
        py: Python<'py>,
        symbol_id: isize,
    ) -> PyResult<Bound<'py, PyTuple>> {
        let symbol_id =
            usize::try_from(symbol_id).map_err(|_| PyIndexError::new_err("unknown symbol ID"))?;
        if symbol_id >= self.symbols.len() {
            return Err(PyIndexError::new_err("unknown symbol ID"));
        }
        PyTuple::new(
            py,
            self.references
                .iter()
                .filter(|r| r.symbol_id == symbol_id)
                .cloned()
                .collect::<Vec<_>>(),
        )
    }
}

fn binding(b: &q3::Binding) -> (&'static str, SemanticType) {
    use q3::Binding::*;
    match b {
        Gate { parameters, qubits } => {
            ("gate", SemanticType::callable("gate", *parameters, *qubits))
        }
        Standard(g) => (
            "standard_gate",
            SemanticType::callable("gate", g.parameters, g.qubits),
        ),
        Quantum(v) => (
            "quantum",
            SemanticType::data("qubit", Some(v.len()), v.is_scalar()),
        ),
        Classical(v) => (
            "classical",
            SemanticType::data("bit", Some(v.len()), v.is_scalar()),
        ),
        Value(v) => ("value", SemanticType::value(*v)),
        Subroutine(sig) | Extern(sig) => {
            let kind = if sig.is_extern {
                "extern"
            } else {
                "subroutine"
            };
            let qubits = sig
                .params
                .iter()
                .filter(|p| matches!(p, q3::RoutineParam::Quantum { .. }))
                .count();
            (
                kind,
                SemanticType::callable(kind, sig.params.len() - qubits, qubits),
            )
        }
    }
}

pub(crate) fn model(owner: &Arc<Snapshot>) -> PyResult<SemanticModel> {
    let mut symbols = Vec::new();
    let mut references = Vec::new();
    match &**owner {
        Snapshot::Analysis(Output::V3(out)) => {
            let p = out.resolved();
            for (id, s) in p.symbols.iter().enumerate() {
                let (kind, ty) = binding(&s.kind);
                symbols.push(Symbol {
                    id,
                    name: s.name.clone(),
                    kind,
                    instance: Some(s.instance),
                    parent_id: None,
                    span: (s.span != qasmkit_common::Span::DUMMY).then_some(s.span),
                    owner: owner.clone(),
                    ty,
                });
            }
            references.extend(p.references.iter().map(|r| Reference {
                symbol_id: r.symbol.0,
                instance: Some(r.instance),
                span: r.span,
                owner: owner.clone(),
            }));
        }
        Snapshot::Analysis(Output::V2(out)) => {
            let p = out.partial_program();
            let mut push = |name: &str, kind, span, ty, parent_id| {
                let id = symbols.len();
                symbols.push(Symbol {
                    id,
                    name: name.to_owned(),
                    kind,
                    span: Some(span),
                    ty,
                    instance: None,
                    parent_id,
                    owner: owner.clone(),
                });
                id
            };
            for s in p.qregs() {
                push(
                    s.name(),
                    "quantum",
                    s.span(),
                    SemanticType::data("qubit", Some(s.size()), false),
                    None,
                );
            }
            for s in p.cregs() {
                push(
                    s.name(),
                    "classical",
                    s.span(),
                    SemanticType::data("bit", Some(s.size()), false),
                    None,
                );
            }
            // Each gate occupies one slot followed by its angle and qubit formals.
            let mut gates = Vec::new();
            for g in p.gates() {
                let kind = if g.is_opaque() {
                    "opaque"
                } else if g.embedded_qelib1().is_some() {
                    "standard_gate"
                } else {
                    "gate"
                };
                let id = push(
                    g.name(),
                    kind,
                    g.span(),
                    SemanticType::callable("gate", g.num_params(), g.num_qubits()),
                    None,
                );
                gates.push(id);
                if let q2::GateKind::User { params, qubits, .. }
                | q2::GateKind::Opaque { params, qubits } = g.kind()
                {
                    for a in params {
                        push(
                            &a.name,
                            "parameter",
                            a.span,
                            SemanticType::data("angle", None, true),
                            Some(id),
                        );
                    }
                    for a in qubits {
                        push(
                            &a.name,
                            "quantum",
                            a.span,
                            SemanticType::data("qubit", Some(1), true),
                            Some(id),
                        );
                    }
                }
            }
            for r in p.references() {
                use q2::Binding::*;
                let symbol_id = match r.target {
                    QReg(q) => q.index(),
                    CReg(c) => p.qregs().len() + c.index(),
                    Gate(g) => gates[g.index()],
                    Param(g, a) => gates[g.index()] + 1 + a.index(),
                    Qubit(g, q) => {
                        gates[g.index()] + 1 + p.gates()[g.index()].num_params() + q.index()
                    }
                };
                references.push(Reference {
                    symbol_id,
                    span: r.span,
                    instance: None,
                    owner: owner.clone(),
                });
            }
        }
        _ => return Err(PyRuntimeError::new_err("missing semantic analysis")),
    }
    Ok(SemanticModel {
        symbols,
        references,
        expressions: crate::expressions::Index::new(owner),
    })
}

pub(crate) fn register(m: &Bound<'_, PyModule>) -> PyResult<()> {
    m.add_class::<crate::expressions::Expression>()?;
    m.add_class::<RuntimeCheck>()?;
    m.add_class::<SemanticModel>()?;
    m.add_class::<Symbol>()?;
    m.add_class::<Reference>()?;
    m.add_class::<SemanticType>()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn model_links_resolved_uses_and_keeps_sources_alive() {
        for (version, declaration) in [("2.0", "qreg q[2];"), ("3.1", "qubit[2] q;")] {
            let text = format!("{declaration} reset q; reset missing;");
            let out = crate::frontend::analyze(version, "test", "main", &text, vec![]).unwrap();
            assert!(!out.ok());
            let view = model(&Arc::new(Snapshot::Analysis(out))).unwrap();
            let uses = view
                .references
                .iter()
                .filter(|r| r.span().unwrap().text().unwrap() == "q")
                .collect::<Vec<_>>();
            assert_eq!(uses.len(), 1);
            let declaration = &view.symbols[uses[0].symbol_id];
            assert_eq!(declaration.name, "q");
            assert_eq!(declaration.ty.width, Some(2));
        }
    }
}
