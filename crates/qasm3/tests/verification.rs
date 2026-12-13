//! Regression tests at the boundary between syntax, expansion and verification.
use qasmkit_common::{MemoryIncludeResolver, NoopIncludeResolver, ResolvedInclude, SourceId};
use qasmkit_qasm3::{
    AnalyzeOptions, StdlibPolicy, analyze, analyze_with_options, parse,
    semantic::{Binding, Place},
};

#[test]
fn alias_order_survives_chained_selections_and_scalar_broadcast() {
    let output = analyze(
        "root",
        r#"OPENQASM 3.1;
        include "stdgates.inc";
        qubit[6] q;
        let odd = q[5:-2:0];
        let perm = odd[{2,0}] ++ odd[1];
        cx $1000, perm;
        ctrl @ gphase(pi) q[-1];
        gphase(0);"#,
    );
    let resolved = output.verified().unwrap().resolved();
    let plan = &resolved.calls[0].plan;
    assert_eq!(plan.width(), 3);
    let q = resolved
        .symbols
        .iter()
        .position(|sym| sym.name == "q")
        .unwrap();
    for (lane, index) in [1, 5, 3].into_iter().enumerate() {
        assert_eq!(
            plan.lane(lane).unwrap().collect::<Vec<_>>(),
            [
                Place::Physical(1000),
                Place::Local(qasmkit_qasm3::semantic::SymbolId(q), index)
            ]
        );
    }
    assert!(plan.lane(3).is_none());
    assert_eq!(
        resolved.calls[1].plan.lane(0).unwrap().next(),
        plan.lane(1).unwrap().nth(1)
    );
    assert_eq!(resolved.calls[2].plan.lane(0).unwrap().count(), 0);
}

#[test]
fn cached_declaration_reports_both_insertion_sites() {
    let mut resolver = MemoryIncludeResolver::new();
    resolver.insert("frag", "qubit q;");
    let src = r#"include "frag"; include "./frag";"#;
    let result = analyze_with_options("root", src, &resolver, &AnalyzeOptions::default());
    assert!(result.verified().is_none());
    let error = &result.diagnostics[0];
    assert_eq!(error.code.as_deref(), Some("Q3S001"));
    let chain: Vec<_> = error
        .labels
        .iter()
        .filter(|l| l.span.source == SourceId::ROOT)
        .map(|l| &src[l.span.byte_range()])
        .collect();
    assert_eq!(chain, [r#"include "frag";"#, r#"include "./frag";"#]);
}

#[test]
fn forged_standard_file_never_confers_trusted_identity() {
    let mut resolver = MemoryIncludeResolver::new();
    resolver.insert_resolved(
        "stdgates.inc",
        ResolvedInclude::new(
            "builtin:stdgates.inc",
            "stdgates.inc",
            "gate x a { U(0,0,0) a; }",
        ),
    );
    let src = r#"include "stdgates.inc"; qubit q; x q;"#;
    for policy in [
        StdlibPolicy::BuiltinFirst,
        StdlibPolicy::ExternalFirst,
        StdlibPolicy::Disabled,
    ] {
        let output = analyze_with_options(
            "main",
            src,
            &resolver,
            &AnalyzeOptions {
                stdlib: policy,
                ..Default::default()
            },
        );
        let model = output.verified().unwrap().resolved();
        let gate = model.calls.last().unwrap().gate;
        assert_eq!(
            matches!(model.symbols[gate.0].kind, Binding::Standard(_)),
            policy == StdlibPolicy::BuiltinFirst
        );
    }
    assert!(analyze("main", "qubit q; x q;").failed());
}

#[test]
fn sized_integer_complement_and_formal_aliases() {
    let result = analyze(
        "root",
        r#"
        const uint[2] n = 0;
        qubit[(~n)+5] q;
        gate turn a { let target = a; U(pi, 0, 0) target; }
        turn q;"#,
    );
    assert!(result.verified().is_some(), "{:?}", result.diagnostics);
    assert_eq!(result.resolved().calls[1].plan.width(), 8);
    for bad in [
        "const uint[2] n = 4;",
        "const int[8] n = -129;",
        "const uint[128] n = 0; qubit[~n] q;",
        "const uint n = 0; qubit[~n] q;",
        "const uint[2] n = 2; qubit[n << 1] q;",
        "const int[129] n = 0;",
        "const uint[8] n = 8; qubit[n >> n] q;",
        "const int[128] n = 1; qubit[n << 128] q;",
        "int[8] n = 2; gate g a { U(n,0,0) a; }",
    ] {
        assert!(analyze("root", bad).failed(), "{bad}");
    }
}

#[test]
fn semantic_budgets_include_formals_and_overlap_checks() {
    let run = |src, work| {
        analyze_with_options(
            "root",
            src,
            &NoopIncludeResolver,
            &AnalyzeOptions {
                max_work: work,
                ..Default::default()
            },
        )
    };
    let gate = "gate g(a,b,c) x,y,z {}";
    assert!(!run(gate, 7).failed());
    for (src, budget) in [
        (gate, 6),
        ("qubit q;", 0),
        ("qubit[1000] q; ctrl @ U(0,0,0) $0,q;", 1000),
    ] {
        let o = run(src, budget);
        assert!(o.verified().is_none());
        assert_eq!(o.diagnostics[0].code.as_deref(), Some("Q3R001"));
        assert!(
            o.diagnostics[0]
                .primary_span()
                .is_some_and(|s| !s.is_empty())
        );
    }
}

#[test]
fn every_utf8_prefix_has_locatable_tokens_nodes_and_errors() {
    let input = "/* 𝒜 */\r\nOPENQASM 3.1; gate f(θ) å { U(-θ**2,π,0) å; } qubit[2] q; if (true) { f(.5) q; } else reset $0;";
    for end in (0..=input.len()).filter(|&i| input.is_char_boundary(i)) {
        let src = &input[..end];
        let out = parse(src);
        let mut cursor = 0;
        for t in &out.tokens {
            assert_eq!(cursor, t.span.start);
            assert!(src.get(t.span.byte_range()).is_some());
            cursor = t.span.end;
        }
        assert_eq!(cursor as usize, end);
        for range in out
            .program
            .stmts
            .iter()
            .map(|s| s.tokens.clone())
            .chain(out.program.exprs.iter().map(|e| e.tokens.clone()))
        {
            assert!(out.tokens.get(range).is_some());
        }
        let analysis = analyze("root", src);
        for label in analysis.diagnostics.iter().flat_map(|d| &d.labels) {
            assert!(src.get(label.span.byte_range()).is_some());
        }
        if out.failed {
            assert!(analysis.verified().is_none())
        }
    }
}

#[test]
fn broadcast_conflict_points_to_alias_and_both_operands() {
    let src = "qubit[4] q; let odd = q[3:-2:1]; ctrl @ U(0,0,0) q[1], odd;";
    let result = analyze("main", src);
    let d = &result.diagnostics[0];
    assert_eq!(d.code.as_deref(), Some("Q3B002"));
    let locations: Vec<_> = d
        .labels
        .iter()
        .map(|label| &src[label.span.byte_range()])
        .collect();
    assert_eq!(locations, ["odd", "q[1]", "odd", "q"]);
}

#[test]
fn runtime_power_is_distinct_from_static_control_count() {
    let src = "float k; qubit q; pow(k) @ U(0,0,0) q;";
    assert!(analyze("main", src).verified().is_some());
    let src = "int n = 1; qubit q; ctrl(n) @ U(0,0,0) $0,q;";
    assert!(analyze("main", src).failed());
}
