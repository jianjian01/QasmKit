use super::*;
use qasmkit_common::{MemoryIncludeResolver, NoopIncludeResolver, ResolvedInclude, Version};

#[test]
fn aliases_reuse_parses_but_keep_distinct_occurrences() {
    let mut resolver = MemoryIncludeResolver::new();
    resolver.insert("dir/01", "qubit q;");
    let options = AnalyzeOptions::default();
    let result = expand_with_id(
        "dir/root",
        "editor",
        r#"OPENQASM 3.1; include "01"; bit c; include "./01";"#,
        &resolver,
        &options,
    );
    assert!(!result.failed, "{:?}", result.diagnostics);
    assert_eq!(result.files.len(), 2);
    assert_eq!(result.files[1].program.version, Version::new(3, 1));
    assert_eq!(result.sources.files()[0].name(), "editor");
    assert_eq!(result.instances[1].file, result.instances[2].file);
    assert_ne!(result.instances[1].parent, result.instances[2].parent);
    assert!(matches!(
        &result.items[..],
        [
            Item::Statement { instance: 1, .. },
            Item::Statement { instance: 0, .. },
            Item::Statement { instance: 2, .. }
        ]
    ));
}

#[test]
fn cycle_reports_back_edge_and_chain_then_resumes() {
    let root = r#"include "a"; include "ok";"#;
    let mut resolver = MemoryIncludeResolver::new();
    resolver
        .insert("a", r#"include "b";"#)
        .insert("b", r#"include "root";"#)
        .insert("root", root)
        .insert("ok", "bit c;");
    let result = expand("root", root, &resolver, &AnalyzeOptions::default());
    assert!(result.failed);
    let error = &result.diagnostics[0];
    assert_eq!(error.code.as_deref(), Some("Q3I001"));
    assert_eq!(error.primary_span().unwrap().source, SourceId::new(2));
    assert_eq!(error.labels.len(), 4);
    assert_eq!(result.items.len(), 1);
}

#[test]
fn inconsistent_identity_and_fragment_header_do_not_hide_later_files() {
    let mut resolver = MemoryIncludeResolver::new();
    resolver
        .insert("a", "OPENQASM 3.0; bit a;")
        .insert_resolved("b", ResolvedInclude::new("a", "other", "bit b;"))
        .insert("ok", "bit c;");
    let result = expand(
        "root",
        r#"include "a"; include "b"; include "ok";"#,
        &resolver,
        &AnalyzeOptions::default(),
    );
    assert!(result.failed);
    assert!(result.diagnostics.iter().any(|d| {
        d.primary_span()
            .is_some_and(|s| s.source == SourceId::new(1))
            && d.labels.iter().any(|l| l.span.source == SourceId::ROOT)
    }));
    assert!(
        result
            .diagnostics
            .iter()
            .any(|d| d.code.as_deref() == Some("Q3I003"))
    );
    assert!(matches!(
        result.items.last(),
        Some(Item::Statement { instance: 2, .. })
    ));
}

#[test]
fn only_builtin_policy_can_grant_library_identity() {
    const SOURCE: &str = r#"include "stdgates.inc";"#;
    let mut resolver = MemoryIncludeResolver::new();
    resolver.insert_resolved(
        "stdgates.inc",
        ResolvedInclude::new("builtin:stdgates.inc", "stdgates.inc", "bit c;"),
    );
    let mut opts = AnalyzeOptions {
        max_resolutions: 0,
        ..Default::default()
    };
    assert!(matches!(
        expand("root", SOURCE, &resolver, &opts).items[..],
        [Item::StandardLibrary { .. }]
    ));
    opts.stdlib = StdlibPolicy::ExternalFirst;
    assert!(expand("root", SOURCE, &resolver, &opts).failed);
    opts.max_resolutions = 1;
    assert!(matches!(
        expand("root", SOURCE, &resolver, &opts).items[..],
        [Item::Statement { .. }]
    ));
    assert!(matches!(
        expand("root", SOURCE, &NoopIncludeResolver, &opts).items[..],
        [Item::StandardLibrary { .. }]
    ));
    struct Denied;
    impl IncludeResolver for Denied {
        fn resolve(&self, path: &str, _: Option<&str>) -> Result<ResolvedInclude, IncludeError> {
            Err(IncludeError::PermissionDenied {
                path: path.into(),
                detail: "denied".into(),
            })
        }
    }
    assert!(expand("root", SOURCE, &Denied, &opts).failed);
    opts.stdlib = StdlibPolicy::Disabled;
    assert!(expand("root", SOURCE, &NoopIncludeResolver, &opts).failed);
    assert!(!expand("root", SOURCE, &resolver, &opts).failed);
}

#[test]
fn budgets_charge_cached_occurrences() {
    let root = r#"include "a"; include "a";"#;
    let child = "qubit q;";
    let mut resolver = MemoryIncludeResolver::new();
    resolver.insert("a", child);
    let run = |opts: &AnalyzeOptions| expand("root", root, &resolver, opts);
    let baseline = run(&AnalyzeOptions::default());
    let exact = AnalyzeOptions {
        max_files: 2,
        max_include_depth: 1,
        max_resolutions: 2,
        max_unique_bytes: root.len() + child.len(),
        max_expanded_bytes: root.len() + 2 * child.len(),
        max_expanded_nodes: baseline
            .instances
            .iter()
            .map(|i| {
                let parsed = &baseline.files[i.file];
                parsed.tokens.len() + parsed.program.stmts.len() + parsed.program.exprs.len()
            })
            .sum(),
        ..Default::default()
    };
    assert!(!run(&exact).failed);
    let fields: [fn(&mut AnalyzeOptions) -> &mut usize; 6] = [
        |o| &mut o.max_files,
        |o| &mut o.max_include_depth,
        |o| &mut o.max_resolutions,
        |o| &mut o.max_unique_bytes,
        |o| &mut o.max_expanded_bytes,
        |o| &mut o.max_expanded_nodes,
    ];
    for field in fields {
        let mut options = exact.clone();
        *field(&mut options) -= 1;
        let result = run(&options);
        assert!(result.failed);
        assert_eq!(result.diagnostics[0].code.as_deref(), Some("Q3R001"));
        *field(&mut options) = usize::MAX;
        assert!(!run(&options).failed);
        *field(&mut options) = 0;
        options.parse.max_diagnostics = 0;
        let result = run(&options);
        assert!(result.failed && result.truncated && result.diagnostics.is_empty());
    }
}

#[test]
fn exponential_dag_stops_at_resolver_limit() {
    let mut resolver = MemoryIncludeResolver::new();
    for i in 0..32 {
        resolver.insert(
            &i.to_string(),
            format!(r#"include "{0}"; include "{0}";"#, i + 1),
        );
    }
    resolver.insert("32", "");
    let opts = AnalyzeOptions {
        max_include_depth: usize::MAX,
        max_resolutions: 100,
        ..Default::default()
    };
    let result = expand("root", r#"include "0";"#, &resolver, &opts);
    assert!(result.failed);
    assert_eq!(result.instances.len(), 101);
}

#[test]
fn nested_include_never_reaches_the_resolver() {
    let opts = AnalyzeOptions {
        max_resolutions: 0,
        ..Default::default()
    };
    let output = expand(
        "root",
        r#"if (true) { include "secret"; } bit c;"#,
        &NoopIncludeResolver,
        &opts,
    );
    assert!(!output.failed, "{:?}", output.diagnostics);
    assert_eq!(output.instances.len(), 1);
    assert_eq!(output.items.len(), 2);
}

#[test]
fn cached_parse_errors_retain_both_include_sites() {
    let mut resolver = MemoryIncludeResolver::new();
    resolver.insert("a", "OPENQASM 3.0; bit a;");
    let output = expand(
        "root",
        r#"include "a"; include "a";"#,
        &resolver,
        &AnalyzeOptions::default(),
    );
    assert!(output.failed);
    assert_eq!(output.diagnostics.len(), 2);
    let first = &output.diagnostics[0];
    let second = &output.diagnostics[1];
    assert_eq!(first.primary_span(), second.primary_span());
    assert_ne!(first.labels.last(), second.labels.last());
    assert_eq!(output.items.len(), 2);
}
