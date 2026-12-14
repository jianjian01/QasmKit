//! Index expression occurrences lazily. Retain native IDs, not duplicate value payloads.
use crate::{Snapshot, Span, frontend::Output, semantic::SemanticType, syntax::SyntaxNode};
use pyo3::{
    exceptions::{PyIndexError, PyValueError},
    prelude::*,
    types::PyTuple,
};
use qasmkit_common::{SourceId, Span as Range};
use qasmkit_qasm3::{ast::ExprId, semantic::ExpressionType};
use std::sync::{Arc, Mutex, OnceLock, Weak};

#[derive(Clone, Copy)]
struct Entry {
    span: Range,
    instance: Option<usize>,
    index: usize,
}

impl Entry {
    fn key(&self) -> (SourceId, u32, u32) {
        (self.span.source, self.span.start, self.span.end)
    }

    fn infer(&self, owner: &Snapshot) -> Option<SemanticType> {
        match owner {
            Snapshot::Analysis(Output::V2(out)) => {
                use qasmkit_qasm2::resolved::ExprType;
                match out.partial_program().expressions().get(self.index)?.ty {
                    ExprType::Angle => Some(SemanticType::data("angle", None, true)),
                    ExprType::Error => None,
                }
            }
            Snapshot::Analysis(Output::V3(out)) => {
                match out
                    .resolved()
                    .expression_type(self.instance?, ExprId(self.index))?
                {
                    ExpressionType::Classical(v) => Some(SemanticType::value(v)),
                    ExpressionType::Quantum { width, scalar } => {
                        Some(SemanticType::data("qubit", Some(width), scalar))
                    }
                }
            }
            _ => None,
        }
    }
}

/// An expression occurrence in an analyzed source, including its expansion site.
#[pyclass(frozen, module = "qasmkit")]
pub(crate) struct Expression {
    entry: Entry,
    owner: Arc<Snapshot>,
}

#[pymethods]
impl Expression {
    /// Original range of the expression in the analyzed file.
    #[getter]
    fn span(&self) -> Option<Span> {
        self.owner.span(self.entry.span)
    }

    /// OpenQASM 3 expansion index, or None for OpenQASM 2.
    #[getter]
    fn instance(&self) -> Option<usize> {
        self.entry.instance
    }

    /// Inferred type at this occurrence, or None when inference failed or was skipped.
    #[getter]
    fn r#type(&self) -> Option<SemanticType> {
        self.entry.infer(&self.owner)
    }
}

pub(crate) struct Index {
    owner: Arc<Snapshot>,
    entries: OnceLock<Vec<Entry>>,
    // Validate a separately parsed AST once per file rather than rescanning
    // the entire buffer for every expression in a visitor.
    checked: Mutex<Vec<Weak<Snapshot>>>,
}

impl Index {
    pub(crate) fn new(owner: &Arc<Snapshot>) -> Self {
        Self {
            owner: owner.clone(),
            entries: OnceLock::new(),
            checked: Mutex::default(),
        }
    }

    pub(crate) fn owner(&self) -> &Arc<Snapshot> {
        &self.owner
    }

    fn entries(&self) -> &[Entry] {
        self.entries.get_or_init(|| {
            let mut entries = Vec::new();
            match &*self.owner {
                Snapshot::Analysis(Output::V2(out)) => {
                    entries.extend(out.partial_program().expressions().iter().enumerate().map(
                        |(index, e)| Entry {
                            span: e.span,
                            index,
                            instance: None,
                        },
                    ));
                }
                Snapshot::Analysis(Output::V3(out)) => {
                    let exp = out.expansion();
                    for (instance, site) in exp.instances.iter().enumerate() {
                        if let Some(file) = exp.files.get(site.file) {
                            entries.extend(file.program.exprs.iter().enumerate().map(
                                |(index, e)| Entry {
                                    span: e.span,
                                    index,
                                    instance: Some(instance),
                                },
                            ));
                        }
                    }
                }
                _ => {}
            }
            entries.sort_unstable_by_key(|e| (e.key(), e.instance, e.index));
            entries
        })
    }

    pub(crate) fn all<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyTuple>> {
        PyTuple::new(
            py,
            self.entries().iter().map(|&entry| Expression {
                entry,
                owner: self.owner.clone(),
            }),
        )
    }

    fn lookup(&self, span: Range, instance: Option<usize>) -> PyResult<Option<SemanticType>> {
        let key = (span.source, span.start, span.end);
        let entries = self.entries();
        let start = entries.partition_point(|entry| entry.key() < key);
        let mut found = entries[start..]
            .iter()
            .take_while(|entry| entry.key() == key)
            .filter(|entry| instance.is_none() || instance == entry.instance);
        let Some(first) = found.next() else {
            return Ok(None);
        };
        let ty = first.infer(&self.owner);
        if found.any(|entry| entry.infer(&self.owner) != ty) {
            return Err(PyValueError::new_err(
                "ambiguous expression type, select an expansion instance",
            ));
        }
        Ok(ty)
    }

    fn validate(
        &self,
        source_id: u32,
        instance: Option<usize>,
    ) -> PyResult<(&qasmkit_common::SourceFile, &'static str)> {
        let id = SourceId::new(source_id);
        let file = self
            .owner
            .sources()
            .get(id)
            .ok_or_else(|| PyIndexError::new_err("unknown source ID"))?;
        let dialect = match &*self.owner {
            Snapshot::Analysis(Output::V3(out)) => {
                let exp = out.expansion();
                if instance.is_some_and(|i| {
                    exp.instances
                        .get(i)
                        .is_none_or(|s| s.file != source_id as usize)
                }) {
                    return Err(PyIndexError::new_err(
                        "unknown expansion instance for source",
                    ));
                }
                match exp
                    .files
                    .get(source_id as usize)
                    .and_then(|f| f.program.version.minor)
                {
                    Some(1) => "3.1",
                    _ => "3.0",
                }
            }
            _ if instance.is_some() => {
                return Err(PyValueError::new_err("OpenQASM 2 has no instance IDs"));
            }
            _ => "2.0",
        };
        Ok((file, dialect))
    }

    pub(crate) fn type_at(
        &self,
        start: u32,
        end: u32,
        source_id: u32,
        instance: Option<usize>,
    ) -> PyResult<Option<SemanticType>> {
        let (file, _) = self.validate(source_id, instance)?;
        if file.text().get(start as usize..end as usize).is_none() {
            return Err(PyValueError::new_err(
                "expected an ordered UTF-8 byte range within the source",
            ));
        }
        self.lookup(Range::new(file.id(), start, end), instance)
    }

    pub(crate) fn type_of(
        &self,
        node: &SyntaxNode,
        source_id: u32,
        instance: Option<usize>,
    ) -> PyResult<Option<SemanticType>> {
        let (file, dialect) = self.validate(source_id, instance)?;
        if node.dialect() != dialect {
            return Err(PyValueError::new_err(
                "syntax node belongs to a different dialect",
            ));
        }
        let Some(span) = node.span() else {
            return Ok(None);
        };
        let mut checked = self.checked.lock().unwrap_or_else(|e| e.into_inner());
        let slot = source_id as usize;
        if checked.len() <= slot {
            checked.resize_with(slot + 1, Weak::new);
        }
        let candidate = Arc::downgrade(&span.file.owner);
        if !candidate.ptr_eq(&checked[slot]) {
            if file.text() != span.file.file()?.text() {
                return Err(PyValueError::new_err(
                    "syntax node belongs to a different source revision",
                ));
            }
            checked[slot] = candidate;
        }
        drop(checked);
        self.lookup(
            Range::new(file.id(), span.raw.start, span.raw.end),
            instance,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn index_is_lazy_and_ranges_are_exact() {
        for (version, text, name) in [
            ("2.0", "qreg q[1]; U(pi/2,0,0) q;", "angle"),
            ("3.1", "float x = pi/2;", "float"),
        ] {
            let out = crate::frontend::analyze(version, "test", "main", text, vec![]).unwrap();
            assert!(out.ok());
            let index = Index::new(&Arc::new(Snapshot::Analysis(out)));
            assert!(index.entries.get().is_none());
            let start = text.find("pi/2").unwrap() as u32;
            let inferred = index.type_at(start, start + 4, 0, None).unwrap().unwrap();
            assert_eq!(inferred.name, name);
            assert!(index.type_at(start, start + 3, 0, None).unwrap().is_none());
            assert!(index.type_at(start + 3, start, 0, None).is_err());
        }
    }
}
