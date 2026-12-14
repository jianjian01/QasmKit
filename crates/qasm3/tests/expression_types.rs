use qasmkit_common::MemoryIncludeResolver;
use qasmkit_qasm3::{
    AnalyzeOptions, analyze_with_options,
    ast::{Expr, ExprId},
    semantic::{
        ExpressionType::{Classical, Quantum},
        ScalarType, Value,
    },
};

#[test]
fn contextual_expressions_have_types_without_changing_the_evaluator() {
    let src = r#"OPENQASM 3.1;
include "stdgates.inc";
array[int[8], 2, 2] a = {{1,2}, {3,4}};
qubit[3] q;
int i;
bit[2] b = measure q[0:1];
b[0] = measure q[i];
b[1] = b[0];
x[2ns] q[{0,2}];
for int j in [0:1:1] { a[j,1] = i; }
for int j in {0,1} { b[j] = b[1]; }
def read(qubit r) -> bit { return measure r; }
defcal x $0 {}
defcal y r {}
"#;
    let out = analyze_with_options(
        "test",
        src,
        &MemoryIncludeResolver::new(),
        &AnalyzeOptions {
            dynamic_qubit_indices: true,
            ..AnalyzeOptions::default()
        },
    );
    let checked = out
        .verified()
        .unwrap_or_else(|| panic!("{:?}", out.diagnostics));
    let mut ranks = Vec::new();
    let mut widths = Vec::new();
    for (i, e) in out.expansion().files[0].program.exprs.iter().enumerate() {
        let id = ExprId(i);
        let ty = out
            .resolved()
            .expression_type(0, id)
            .unwrap_or_else(|| panic!("{e:?}"));
        if &src[e.span.start as usize..e.span.end as usize] == "q[i]" {
            assert_eq!(
                ty,
                Quantum {
                    width: 1,
                    scalar: true
                }
            );
            assert!(checked.view(0, id).is_none());
        }
        match (&e.kind, ty) {
            (Expr::Array(_), Classical(Value::Array { element, shape })) => {
                assert_eq!(element, ScalarType::Integer(Some(8), false));
                assert_eq!(shape.dims[..shape.rank], vec![2; shape.rank]);
                ranks.push(shape.rank);
            }
            (Expr::Measure(_), Classical(Value::Bits { width, scalar })) => {
                widths.push((width, scalar));
                assert!(checked.value(0, id).is_none());
            }
            _ => {}
        }
    }
    assert_eq!(ranks, [1, 1, 2]);
    assert_eq!(widths, [(2, false), (1, true), (1, true)]);
}

#[test]
fn include_occurrences_and_scopes_keep_partial_types_separate() {
    let mut files = MemoryIncludeResolver::new();
    files.insert("use.inc", "v;");
    let out = analyze_with_options(
        "root",
        r#"OPENQASM 3.1;
include "use.inc";
int v;
include "use.inc";
if (true) { bool v; v; }
v;
"#,
        &files,
        &AnalyzeOptions::default(),
    );
    assert_eq!(out.diagnostics.len(), 1, "{:?}", out.diagnostics);
    let span = out.diagnostics[0].labels[0].span;
    assert_eq!((span.start, span.end), (0, 1));
    let types = out.resolved();
    assert_eq!(types.expression_type(1, ExprId(0)), None);
    assert_eq!(
        types.expression_type(2, ExprId(0)),
        Some(Classical(Value::Int(None)))
    );
    assert_eq!(
        types.expression_type(0, ExprId(1)),
        Some(Classical(Value::Bool(None)))
    );
    assert_eq!(
        types.expression_type(0, ExprId(2)),
        Some(Classical(Value::Int(None)))
    );
    assert_eq!(types.expression_type(usize::MAX, ExprId(0)), None);
    assert_eq!(types.expression_type(0, ExprId(usize::MAX)), None);
}
