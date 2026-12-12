use std::cell::Cell;

use qasmkit_common::{
    IncludeError, IncludeResolver, LabelStyle, MemoryIncludeResolver, ResolvedInclude, SourceId,
    SourceMap, Span,
};
use qasmkit_qasm2::ast::{Program, Stmt};
use qasmkit_qasm2::{
    AnalyzeOptions, ExpandOptions, ParseOptions, Qelib1, Qelib1Precedence, analyze_with_options,
    diagnostic as diag, expand, parse_in_source,
};

struct CountingResolver<R> {
    inner: R,
    calls: Cell<usize>,
}

impl<R> CountingResolver<R> {
    fn new(inner: R) -> Self {
        Self {
            inner,
            calls: Cell::new(0),
        }
    }

    fn calls(&self) -> usize {
        self.calls.get()
    }
}

impl<R: IncludeResolver> IncludeResolver for CountingResolver<R> {
    fn resolve(
        &self,
        path: &str,
        requester_id: Option<&str>,
    ) -> Result<ResolvedInclude, IncludeError> {
        self.calls.set(self.calls.get() + 1);
        self.inner.resolve(path, requester_id)
    }
}

fn expand_root(
    root_id: &str,
    root_src: &str,
    resolver: &dyn IncludeResolver,
    parse_opts: &ParseOptions,
    expand_opts: &ExpandOptions,
) -> (
    SourceMap,
    SourceId,
    qasmkit_qasm2::ParseOutput,
    qasmkit_qasm2::ExpandOutput,
) {
    let mut sources = SourceMap::new();
    let root = sources.add_file(root_id, root_src).expect("add root");
    let parsed = parse_in_source(root, root_src, parse_opts);
    let expanded = expand(
        root_id,
        &parsed.program,
        &mut sources,
        resolver,
        parse_opts,
        expand_opts,
    );
    (sources, root, parsed, expanded)
}

fn qreg_names(stmts: &[Stmt]) -> Vec<&str> {
    stmts
        .iter()
        .filter_map(|s| match s {
            Stmt::QReg { name, .. } => Some(name.name.as_str()),
            _ => None,
        })
        .collect()
}

#[test]
fn depth_first_order_edges_and_root_output_separation() {
    let mut resolver = MemoryIncludeResolver::new();
    resolver.insert(
        "a.inc",
        "// a comment\nqreg a1[1];\ninclude \"b.inc\";\nqreg a2[1];\n",
    );
    resolver.insert("b.inc", "// b comment\nqreg b1[1];\n");

    let root_src =
        "// root comment\nOPENQASM 2.0;\nqreg r1[1];\ninclude \"a.inc\";\nqreg r2[1];\n;";
    let (sources, root, parsed, expanded) = expand_root(
        "main.qasm",
        root_src,
        &resolver,
        &ParseOptions::strict(),
        &ExpandOptions::default(),
    );
    // Root has `Q2P006` for redundant `;` and its own comment; `expand` must not duplicate either.
    assert_eq!(parsed.comments.len(), 1);
    assert_eq!(parsed.diagnostics.len(), 1);
    assert!(!expanded.has_errors());
    assert!(expanded.diagnostics.is_empty());
    assert_eq!(
        qreg_names(&expanded.statements),
        ["r1", "a1", "b1", "a2", "r2"]
    );
    assert_eq!(
        expanded.version.as_ref().map(|v| v.raw.as_str()),
        Some("2.0")
    );

    let comment_texts: Vec<&str> = expanded.comments.iter().map(|c| c.text.as_str()).collect();
    assert_eq!(comment_texts, ["// a comment", "// b comment"]);

    assert_eq!(expanded.include_edges.len(), 2);
    let e0 = &expanded.include_edges[0];
    let e1 = &expanded.include_edges[1];
    assert_eq!(e0.from, root);
    assert_eq!(e0.raw_path, "a.inc");
    assert_eq!(e0.canonical_id, "a.inc");
    assert_eq!(sources.slice(e0.span), Some("include \"a.inc\";"));
    assert_eq!(e1.from, e0.to);
    assert_eq!(e1.raw_path, "b.inc");
    assert_eq!(sources.slice(e1.span), Some("include \"b.inc\";"));

    // One-shot analysis merges root comment and diagnostic exactly once.
    let full = analyze_with_options(
        "main.qasm",
        root_src,
        &resolver,
        &AnalyzeOptions::default().with_parse(ParseOptions::strict()),
    );
    let all_comments: Vec<&str> = full.comments().iter().map(|c| c.text.as_str()).collect();
    assert_eq!(
        all_comments,
        ["// root comment", "// a comment", "// b comment"]
    );
    assert_eq!(full.diagnostics().len(), 1);
    assert_eq!(full.diagnostics()[0].code.as_deref(), Some(diag::Q2P006));
    assert!(full.verified().is_none());
}

#[test]
fn same_basename_in_distinct_directories_is_not_a_cycle() {
    let mut resolver = MemoryIncludeResolver::new();
    resolver.insert(
        "dir_a/part.inc",
        "include \"../dir_b/part.inc\";\nqreg a[1];\n",
    );
    resolver.insert("dir_b/part.inc", "qreg b[1];\n");

    let (_, _, _, expanded) = expand_root(
        "main.qasm",
        "OPENQASM 2.0;\ninclude \"dir_a/part.inc\";\n",
        &resolver,
        &ParseOptions::strict(),
        &ExpandOptions::default(),
    );
    assert!(!expanded.has_errors(), "{:?}", expanded.diagnostics);
    assert_eq!(qreg_names(&expanded.statements), ["b", "a"]);
    assert_eq!(expanded.include_edges.len(), 2);
    assert_ne!(expanded.include_edges[0].to, expanded.include_edges[1].to);
}

#[test]
fn direct_indirect_and_alias_cycles_report_q2i002() {
    // Direct root self-include.
    let mut root_loop = MemoryIncludeResolver::new();
    root_loop.insert("main.qasm", "include \"main.qasm\";\nqreg after[1];\n");
    let (_, _, _, out) = expand_root(
        "main.qasm",
        "include \"main.qasm\";\nqreg after[1];\n",
        &root_loop,
        &ParseOptions::relaxed(),
        &ExpandOptions::default(),
    );
    assert_eq!(out.diagnostics.len(), 1);
    assert_eq!(out.diagnostics[0].code.as_deref(), Some(diag::Q2I002));
    assert!(
        out.diagnostics[0]
            .notes
            .iter()
            .any(|n| n.contains("main.qasm"))
    );
    assert_eq!(qreg_names(&out.statements), ["after"]);

    // Indirect cycle with alias (`a.inc` -> `b.inc` -> `./a.inc` sharing canonical id `uri:a`).
    let mut alias_loop = MemoryIncludeResolver::new();
    alias_loop.insert_resolved(
        "a.inc",
        ResolvedInclude::new("uri:a", "a.inc", "include \"b.inc\";\nqreg a[1];\n"),
    );
    alias_loop.insert_resolved(
        "b.inc",
        ResolvedInclude::new(
            "uri:b",
            "b.inc",
            "include \"./a.inc\";\ninclude \"alias_a.inc\";\nqreg b[1];\n",
        ),
    );
    alias_loop.insert_resolved(
        "alias_a.inc",
        ResolvedInclude::new("uri:a", "alias_a.inc", "include \"b.inc\";\nqreg a[1];\n"),
    );
    let (sources, _, _, out) = expand_root(
        "main.qasm",
        "include \"a.inc\";\nqreg tail[1];\n",
        &alias_loop,
        &ParseOptions::relaxed(),
        &ExpandOptions::default(),
    );
    assert_eq!(out.diagnostics.len(), 2);
    for d in &out.diagnostics {
        assert_eq!(d.code.as_deref(), Some(diag::Q2I002));
        let secondaries: Vec<_> = d
            .labels
            .iter()
            .filter(|l| l.style == LabelStyle::Secondary)
            .collect();
        assert_eq!(secondaries.len(), 2);
        let rendered = d.render(&sources);
        assert!(rendered.contains("a.inc"));
        assert!(rendered.contains("b.inc"));
    }
    assert_eq!(qreg_names(&out.statements), ["b", "a", "tail"]);
}

#[test]
fn resolver_failure_does_not_change_later_include_base_path() {
    let mut resolver = MemoryIncludeResolver::new();
    resolver.insert(
        "dir/sub.inc",
        "include \"missing.inc\";\ninclude \"sibling.inc\";\n",
    );
    resolver.insert("dir/sibling.inc", "qreg from_dir[1];\n");
    resolver.insert("sibling.inc", "qreg from_root[1];\n");

    let (sources, _, _, out) = expand_root(
        "main.qasm",
        "include \"dir/sub.inc\";\n",
        &resolver,
        &ParseOptions::relaxed(),
        &ExpandOptions::default(),
    );
    assert_eq!(out.diagnostics.len(), 1);
    let d = &out.diagnostics[0];
    assert_eq!(d.code.as_deref(), Some(diag::Q2I001));
    assert!(d.message.contains("missing.inc"));
    assert_eq!(
        d.primary_span().and_then(|s| sources.slice(s)),
        Some("\"missing.inc\"")
    );
    assert_eq!(d.notes, ["included from main.qasm:1:1"]);
    assert_eq!(qreg_names(&out.statements), ["from_dir"]);
}

#[test]
fn empty_nul_and_over_depth_paths_skip_resolver_completely() {
    let resolver = CountingResolver::new(MemoryIncludeResolver::new());
    let (_, _, _, out) = expand_root(
        "main.qasm",
        "include \"\";\ninclude \"bad\0path.inc\";\nqreg ok[1];\n",
        &resolver,
        &ParseOptions::relaxed(),
        &ExpandOptions::default(),
    );
    assert_eq!(resolver.calls(), 0);
    let codes: Vec<_> = out
        .diagnostics
        .iter()
        .filter_map(|d| d.code.as_deref())
        .collect();
    assert_eq!(codes, [diag::Q2I001, diag::Q2I001]);
    assert_eq!(qreg_names(&out.statements), ["ok"]);

    let mut mem = MemoryIncludeResolver::new();
    mem.insert("a.inc", "include \"b.inc\";\nqreg a[1];\n");
    mem.insert("b.inc", "qreg b[1];\n");
    let counting = CountingResolver::new(mem);
    let (_, _, _, out0) = expand_root(
        "main.qasm",
        "include \"a.inc\";\nqreg root[1];\n",
        &counting,
        &ParseOptions::relaxed(),
        &ExpandOptions::default().with_max_depth(0),
    );
    assert_eq!(counting.calls(), 0);
    assert_eq!(out0.diagnostics.len(), 1);
    assert_eq!(out0.diagnostics[0].code.as_deref(), Some(diag::Q2I003));
    assert_eq!(qreg_names(&out0.statements), ["root"]);

    let (_, _, _, out1) = expand_root(
        "main.qasm",
        "include \"a.inc\";\n",
        &counting,
        &ParseOptions::relaxed(),
        &ExpandOptions::default().with_max_depth(1),
    );
    assert_eq!(counting.calls(), 1);
    assert_eq!(out1.diagnostics.len(), 1);
    assert_eq!(out1.diagnostics[0].code.as_deref(), Some(diag::Q2I003));
    assert_eq!(
        out1.diagnostics[0].notes,
        ["maximum include depth is 1", "included from main.qasm:1:1"]
    );
    assert_eq!(qreg_names(&out1.statements), ["a"]);
}

#[test]
fn file_count_and_diamond_statement_budgets_emit_q2i004_once() {
    let mut mem = MemoryIncludeResolver::new();
    mem.insert("leaf.inc", "qreg x[1];\n");
    let counting = CountingResolver::new(mem);
    let (_, _, _, out_zero) = expand_root(
        "main.qasm",
        "include \"leaf.inc\";\ninclude \"leaf.inc\";\nqreg after[1];\n",
        &counting,
        &ParseOptions::relaxed(),
        &ExpandOptions::default().with_max_included_files(0),
    );
    assert_eq!(counting.calls(), 0);
    assert_eq!(out_zero.diagnostics.len(), 1);
    assert_eq!(out_zero.diagnostics[0].code.as_deref(), Some(diag::Q2I004));
    assert!(out_zero.statements.is_empty());

    // Acyclic diamond: d0 -> 2*d1 -> 4*d2 -> ... -> 2^10 leaves (1024 statements).
    let mut diamond = MemoryIncludeResolver::new();
    for level in 0..10 {
        let next = level + 1;
        diamond.insert(
            &format!("d{level}.inc"),
            format!("include \"d{next}.inc\";\ninclude \"d{next}.inc\";\n"),
        );
    }
    diamond.insert("d10.inc", "qreg q[1];\n");
    let (_, _, _, out_diamond) = expand_root(
        "main.qasm",
        "include \"d0.inc\";\n",
        &diamond,
        &ParseOptions::relaxed(),
        &ExpandOptions::default()
            .with_max_included_files(10_000)
            .with_max_expanded_statements(25),
    );
    assert_eq!(out_diamond.diagnostics.len(), 1);
    assert_eq!(
        out_diamond.diagnostics[0].code.as_deref(),
        Some(diag::Q2I004)
    );
    assert_eq!(out_diamond.statements.len(), 25);
}

#[test]
fn repeated_include_dedup_comment_once_and_cache_notes_stay_isolated() {
    let mut resolver = MemoryIncludeResolver::new();
    resolver.insert_resolved(
        "first.inc",
        ResolvedInclude::new(
            "shared:id",
            "shared.inc",
            "// shared comment\nOPENQASM 2.0;\nqreg s[1];\n",
        ),
    );
    resolver.insert_resolved(
        "second.inc",
        ResolvedInclude::new(
            "shared:id",
            "other_name.inc",
            "// shared comment\nOPENQASM 2.0;\nqreg s[1];\n",
        ),
    );

    let root_src = "include \"first.inc\";\ninclude \"second.inc\";\n";
    let (_, _, _, repeated) = expand_root(
        "main.qasm",
        root_src,
        &resolver,
        &ParseOptions::relaxed(),
        &ExpandOptions::default().with_deduplicate_includes(false),
    );
    assert_eq!(qreg_names(&repeated.statements), ["s", "s"]);
    assert_eq!(repeated.include_edges.len(), 2);
    assert_eq!(repeated.include_edges[0].to, repeated.include_edges[1].to);
    // Comments and static lex/parse diagnostics are merged only once per canonical SourceId.
    assert_eq!(repeated.comments.len(), 1);
    assert_eq!(repeated.diagnostics.len(), 1);
    assert_eq!(repeated.diagnostics[0].code.as_deref(), Some(diag::Q2P004));
    assert_eq!(
        repeated.diagnostics[0].notes,
        ["included from main.qasm:1:1"]
    );

    let (_, _, _, deduped) = expand_root(
        "main.qasm",
        root_src,
        &resolver,
        &ParseOptions::relaxed(),
        &ExpandOptions::default().with_deduplicate_includes(true),
    );
    assert_eq!(qreg_names(&deduped.statements), ["s"]);
    // Deduplication skips re-expanding statements while preserving both resolved edges.
    assert_eq!(deduped.include_edges.len(), 2);
    assert_eq!(deduped.include_edges[0].to, deduped.include_edges[1].to);
    assert_eq!(deduped.include_edges[1].raw_path, "second.inc");
    assert_eq!(deduped.diagnostics.len(), 1);
}

#[test]
fn non_root_and_synthetic_program_source_do_not_panic() {
    let mut sources = SourceMap::new();
    let _other = sources
        .add_file("unrelated.qasm", "")
        .expect("add unrelated");
    let root_id = sources
        .add_file("display_root.qasm", "include \"bad.inc\";\n")
        .expect("add root");
    assert_ne!(root_id, SourceId::ROOT);
    let parsed = parse_in_source(root_id, "include \"bad.inc\";\n", &ParseOptions::relaxed());
    let mut resolver = MemoryIncludeResolver::new();
    resolver.insert("bad.inc", "OPENQASM 2.0;\n");
    let out = expand(
        "canonical/root.qasm",
        &parsed.program,
        &mut sources,
        &resolver,
        &ParseOptions::relaxed(),
        &ExpandOptions::default(),
    );
    assert_eq!(out.include_edges[0].from, root_id);
    assert_eq!(
        out.diagnostics[0].notes,
        ["included from display_root.qasm:1:1"]
    );

    // Synthetic / builder program falls back to displaying `root_id`.
    let synthetic = Program {
        version: None,
        statements: vec![Stmt::Include {
            path: "bad.inc".to_owned(),
            path_span: Span::DUMMY,
            span: Span::DUMMY,
        }],
        span: Span::DUMMY,
    };
    let mut empty_map = SourceMap::new();
    let syn_out = expand(
        "virtual/root.qasm",
        &synthetic,
        &mut empty_map,
        &resolver,
        &ParseOptions::relaxed(),
        &ExpandOptions::default(),
    );
    assert_eq!(syn_out.include_edges[0].from, SourceId::SYNTHETIC);
    assert_eq!(
        syn_out.diagnostics[0].notes,
        ["included from virtual/root.qasm"]
    );
}

#[test]
fn qelib1_precedence_and_non_not_found_passthrough() {
    let mut user = MemoryIncludeResolver::new();
    user.insert("qelib1.inc", "gate mycustom a { U(0,0,0) a; }\n");

    let src = "OPENQASM 2.0;\ninclude \"qelib1.inc\";\nqreg q[1];\n";

    let builtin_first = analyze_with_options(
        "main.qasm",
        src,
        &user,
        &AnalyzeOptions::relaxed().with_qelib1_precedence(Qelib1Precedence::BuiltinFirst),
    );
    assert!(builtin_first.verified().is_some());
    assert_eq!(builtin_first.partial_program().gates().len(), 23);

    let legacy_builtin_first = analyze_with_options(
        "main.qasm",
        src,
        &user,
        &AnalyzeOptions::relaxed()
            .with_qelib1(Qelib1::QiskitLegacy)
            .with_qelib1_precedence(Qelib1Precedence::BuiltinFirst),
    );
    assert!(legacy_builtin_first.verified().is_some());
    assert_eq!(legacy_builtin_first.partial_program().gates().len(), 42);
    assert_eq!(
        legacy_builtin_first.include_edges()[0].canonical_id,
        qasmkit_qasm2::stdlib::QELIB1_QISKIT_LEGACY_ID
    );

    let legacy_user_first = analyze_with_options(
        "main.qasm",
        src,
        &user,
        &AnalyzeOptions::relaxed()
            .with_qelib1(Qelib1::QiskitLegacy)
            .with_qelib1_precedence(Qelib1Precedence::UserFirst),
    );
    assert!(legacy_user_first.verified().is_some());
    assert_eq!(legacy_user_first.partial_program().gates().len(), 1);
    assert_eq!(
        legacy_user_first.partial_program().gates()[0].name(),
        "mycustom"
    );

    let dedup_legacy = analyze_with_options(
        "main.qasm",
        "OPENQASM 2.0;\ninclude \"qelib1.inc\";\ninclude \"qelib1.inc\";\nqreg q[2];\nswap q[0], q[1];\n",
        &MemoryIncludeResolver::new(),
        &AnalyzeOptions::strict()
            .with_qelib1(Qelib1::QiskitLegacy)
            .with_expand(ExpandOptions::strict().with_deduplicate_includes(true)),
    );
    assert!(
        dedup_legacy.diagnostics().is_empty(),
        "{}",
        dedup_legacy.render_diagnostics()
    );
    assert!(dedup_legacy.verified().is_some());
    assert_eq!(dedup_legacy.include_edges().len(), 2);
    assert_eq!(
        dedup_legacy.include_edges()[0].to,
        dedup_legacy.include_edges()[1].to
    );

    let user_first = analyze_with_options(
        "main.qasm",
        src,
        &user,
        &AnalyzeOptions::relaxed().with_qelib1_precedence(Qelib1Precedence::UserFirst),
    );
    assert!(user_first.verified().is_some());
    let names: Vec<&str> = user_first
        .partial_program()
        .gates()
        .iter()
        .map(|g| g.name())
        .collect();
    assert_eq!(names, ["mycustom"]);

    let disabled = analyze_with_options(
        "main.qasm",
        src,
        &MemoryIncludeResolver::new(),
        &AnalyzeOptions::relaxed().with_qelib1(Qelib1::None),
    );
    assert!(disabled.verified().is_none());
    assert_eq!(
        disabled.diagnostics()[0].code.as_deref(),
        Some(diag::Q2I001)
    );

    struct DeniedResolver;
    impl IncludeResolver for DeniedResolver {
        fn resolve(&self, path: &str, _: Option<&str>) -> Result<ResolvedInclude, IncludeError> {
            Err(IncludeError::PermissionDenied {
                path: path.to_owned(),
                detail: "blocked".to_owned(),
            })
        }
    }

    let denied = analyze_with_options(
        "main.qasm",
        src,
        &DeniedResolver,
        &AnalyzeOptions::relaxed().with_qelib1_precedence(Qelib1Precedence::UserFirst),
    );
    assert!(denied.verified().is_none());
    assert_eq!(denied.diagnostics()[0].code.as_deref(), Some(diag::Q2I001));
    assert!(denied.diagnostics()[0].message.contains("qelib1.inc"));
    assert!(denied.diagnostics()[0].message.contains("blocked"));
}

#[test]
fn deep_include_chain_does_not_overflow_small_stack() {
    struct ChainGen(usize);
    impl IncludeResolver for ChainGen {
        fn resolve(&self, path: &str, _: Option<&str>) -> Result<ResolvedInclude, IncludeError> {
            let n: usize = path.parse().map_err(|_| IncludeError::NotFound {
                path: path.to_owned(),
            })?;
            let body = if n < self.0 {
                format!("include \"{}\";\n", n + 1)
            } else {
                "qreg bottom[1];\n".to_owned()
            };
            Ok(ResolvedInclude::new(format!("gen:{n}"), path, body))
        }
    }

    let handle = std::thread::Builder::new()
        .stack_size(512 * 1024)
        .spawn(|| {
            let (_, _, _, out) = expand_root(
                "root",
                "include \"1\";\n",
                &ChainGen(1_500),
                &ParseOptions::relaxed(),
                &ExpandOptions::default()
                    .with_max_depth(1_500)
                    .with_max_included_files(1_500),
            );
            assert!(!out.has_errors(), "{:?}", out.diagnostics);
            assert_eq!(qreg_names(&out.statements), ["bottom"]);
        })
        .expect("spawn thread");
    handle
        .join()
        .expect("thread finished without stack overflow");
}

#[test]
fn deduplicate_includes_does_not_charge_file_limit_and_zero_limit_skips_resolver() {
    let mut mem = MemoryIncludeResolver::new();
    mem.insert("a.inc", "qreg a[1];\n");
    mem.insert("b.inc", "qreg b[1];\n");

    let (_, _, _, ok_out) = expand_root(
        "main.qasm",
        "include \"a.inc\";\ninclude \"a.inc\";\nqreg tail[1];\n",
        &mem,
        &ParseOptions::relaxed(),
        &ExpandOptions::default()
            .with_deduplicate_includes(true)
            .with_max_included_files(1),
    );
    assert!(ok_out.diagnostics.is_empty(), "{:?}", ok_out.diagnostics);
    assert_eq!(qreg_names(&ok_out.statements), ["a", "tail"]);

    let (_, _, _, over_out) = expand_root(
        "main.qasm",
        "include \"a.inc\";\ninclude \"a.inc\";\ninclude \"b.inc\";\nqreg tail[1];\n",
        &mem,
        &ParseOptions::relaxed(),
        &ExpandOptions::default()
            .with_deduplicate_includes(true)
            .with_max_included_files(1),
    );
    assert_eq!(over_out.diagnostics.len(), 1);
    assert_eq!(over_out.diagnostics[0].code.as_deref(), Some(diag::Q2I004));
    assert_eq!(qreg_names(&over_out.statements), ["a"]);

    let counting = CountingResolver::new(mem);
    let (_, _, _, zero_out) = expand_root(
        "main.qasm",
        "include \"a.inc\";\n",
        &counting,
        &ParseOptions::relaxed(),
        &ExpandOptions::default()
            .with_deduplicate_includes(true)
            .with_max_included_files(0),
    );
    assert_eq!(counting.calls(), 0);
    assert_eq!(zero_out.diagnostics.len(), 1);
    assert_eq!(zero_out.diagnostics[0].code.as_deref(), Some(diag::Q2I004));
}

#[test]
fn statement_budget_counts_gate_body_operations() {
    let body = "U(0, 0, 0) a;\n".repeat(100);
    let mut mem = MemoryIncludeResolver::new();
    mem.insert("big.inc", format!("gate big a {{\n{body}}}\n"));

    let (_, _, _, out) = expand_root(
        "main.qasm",
        "include \"big.inc\";\ninclude \"big.inc\";\ninclude \"big.inc\";\n",
        &mem,
        &ParseOptions::relaxed(),
        &ExpandOptions::default().with_max_expanded_statements(1_000),
    );
    assert_eq!(out.diagnostics.len(), 1);
    assert_eq!(out.diagnostics[0].code.as_deref(), Some(diag::Q2I004));
    // `gate big a` has weight 1 (decl) + 1 (qubit) + 100 * (1 + 3 expr nodes) = 402,
    // so two copies fit (804 <= 1_000) and the third halts (1_206 > 1_000).
    assert_eq!(out.statements.len(), 2);

    let (_, _, _, tight) = expand_root(
        "main.qasm",
        "include \"big.inc\";\n",
        &mem,
        &ParseOptions::relaxed(),
        &ExpandOptions::default().with_max_expanded_statements(3),
    );
    assert_eq!(tight.diagnostics.len(), 1);
    assert_eq!(tight.diagnostics[0].code.as_deref(), Some(diag::Q2I004));
    assert!(tight.statements.is_empty());
}

#[test]
fn include_diagnostics_format_path_once_escaped_and_truncated() {
    let long_name = format!("{}.inc", "p".repeat(300));
    let root_src =
        format!("include \"{long_name}\";\ninclude \"bad\0path.inc\";\ninclude \"missing.inc\";\n");
    let resolver = MemoryIncludeResolver::new();
    let (_, _, _, out) = expand_root(
        "main.qasm",
        &root_src,
        &resolver,
        &ParseOptions::relaxed(),
        &ExpandOptions::default(),
    );
    assert_eq!(out.diagnostics.len(), 3);
    assert!(out.diagnostics[0].message.len() < 120);
    assert!(out.diagnostics[0].message.contains("..."));
    assert!(!out.diagnostics[1].message.contains('\0'));
    assert!(out.diagnostics[1].message.contains("\\0"));
    assert_eq!(out.diagnostics[2].message.matches("missing.inc").count(), 1);
}

#[test]
fn multilevel_include_chain_order_isolation_render_and_nested_versions() {
    let mut mem = MemoryIncludeResolver::new();
    mem.insert("a.inc", "include \"b.inc\";\n");
    mem.insert("c.inc", "include \"b.inc\";\n");
    mem.insert("b.inc", "qreg q[;\n");

    let (sources, _, _, out) = expand_root(
        "main.qasm",
        "include \"a.inc\";\ninclude \"c.inc\";\n",
        &mem,
        &ParseOptions::relaxed(),
        &ExpandOptions::default(),
    );
    // Static parse errors in `b.inc` are merged once along its first expansion chain (innermost-first).
    assert_eq!(out.diagnostics.len(), 1);
    assert_eq!(
        out.diagnostics[0].notes,
        ["included from a.inc:1:1", "included from main.qasm:1:1"]
    );
    let rendered = out.diagnostics[0].render(&sources);
    assert!(rendered.contains("b.inc"));
    assert!(rendered.contains("a.inc:1:1"));
    assert!(rendered.contains("main.qasm:1:1"));

    let mut ver_mem = MemoryIncludeResolver::new();
    ver_mem.insert(
        "outer.inc",
        "OPENQASM 3.0;\ninclude \"inner.inc\";\nqreg o[1];\n",
    );
    ver_mem.insert("inner.inc", "OPENQASM 2.0;\nqreg i[1];\n");
    let full = analyze_with_options(
        "main.qasm",
        "OPENQASM 2.0;\ninclude \"outer.inc\";\n",
        &ver_mem,
        &AnalyzeOptions::strict(),
    );
    let codes: Vec<_> = full
        .diagnostics()
        .iter()
        .filter_map(|d| d.code.as_deref())
        .collect();
    assert_eq!(codes, [diag::Q2P004, diag::Q2P004]);
    assert_eq!(full.diagnostics()[0].notes, ["included from main.qasm:2:1"]);
    assert_eq!(
        full.diagnostics()[1].notes,
        ["included from outer.inc:2:1", "included from main.qasm:2:1"]
    );
    assert_eq!(full.include_edges().len(), 2);
    assert!(full.verified().is_none());
}

#[test]
fn root_statements_exempt_from_include_weight_and_heavy_ast_nodes_charged() {
    let resolver = MemoryIncludeResolver::new();
    let root_src = "qreg q0[1];\nqreg q1[1];\nqreg q2[1];\nqreg q3[1];\nqreg q4[1];\n";
    let (_, _, _, root_only) = expand_root(
        "main.qasm",
        root_src,
        &resolver,
        &ParseOptions::relaxed(),
        &ExpandOptions::default().with_max_expanded_statements(1),
    );
    assert!(
        root_only.diagnostics.is_empty(),
        "{:?}",
        root_only.diagnostics
    );
    assert_eq!(root_only.statements.len(), 5);

    // Heavy angle expression inside an included `U` call is weighted by its expression node count.
    let mut heavy_expr = MemoryIncludeResolver::new();
    let sum = format!("1{}", " + 1".repeat(50)); // 101 expr nodes
    heavy_expr.insert("expr.inc", format!("U({sum}, 0, 0) q[0];\n"));
    let (_, _, _, expr_out) = expand_root(
        "main.qasm",
        "include \"expr.inc\";\ninclude \"expr.inc\";\n",
        &heavy_expr,
        &ParseOptions::relaxed(),
        &ExpandOptions::default().with_max_expanded_statements(150),
    );
    assert_eq!(expr_out.diagnostics.len(), 1);
    assert_eq!(expr_out.diagnostics[0].code.as_deref(), Some(diag::Q2I004));
    assert_eq!(expr_out.statements.len(), 1);

    // Wide `barrier` operand list is weighted by operand count.
    let mut wide_barrier = MemoryIncludeResolver::new();
    let args = vec!["q[0]"; 60].join(", ");
    wide_barrier.insert("bar.inc", format!("barrier {args};\n"));
    let (_, _, _, bar_out) = expand_root(
        "main.qasm",
        "include \"bar.inc\";\ninclude \"bar.inc\";\n",
        &wide_barrier,
        &ParseOptions::relaxed(),
        &ExpandOptions::default().with_max_expanded_statements(100),
    );
    assert_eq!(bar_out.diagnostics.len(), 1);
    assert_eq!(bar_out.diagnostics[0].code.as_deref(), Some(diag::Q2I004));
    assert_eq!(bar_out.statements.len(), 1);
}

#[test]
fn repeated_zero_statement_diagnostic_file_reports_once_and_empty_root_id_avoids_false_cycle() {
    let mut mem = MemoryIncludeResolver::new();
    mem.insert("bad.inc", "/**/".repeat(100));
    for level in 0..8 {
        let next = level + 1;
        mem.insert(
            &format!("c{level}.inc"),
            format!("include \"c{next}.inc\";\n"),
        );
    }
    mem.insert("c8.inc", "include \"bad.inc\";\n".repeat(40));
    let (_, _, _, out) = expand_root(
        "main.qasm",
        "include \"c0.inc\";\n",
        &mem,
        &ParseOptions::relaxed(),
        &ExpandOptions::default(),
    );
    assert_eq!(out.diagnostics.len(), 100);
    assert!(
        out.diagnostics
            .iter()
            .all(|d| d.code.as_deref() == Some(diag::Q2L007))
    );

    struct EmptyIdResolver;
    impl IncludeResolver for EmptyIdResolver {
        fn resolve(
            &self,
            _path: &str,
            _req: Option<&str>,
        ) -> Result<ResolvedInclude, IncludeError> {
            Ok(ResolvedInclude::new("", "anon.inc", "qreg ok[1];\n"))
        }
    }
    let (_, _, _, anon_out) = expand_root(
        "",
        "include \"anything.inc\";\n",
        &EmptyIdResolver,
        &ParseOptions::relaxed(),
        &ExpandOptions::default(),
    );
    assert!(
        anon_out.diagnostics.is_empty(),
        "{:?}",
        anon_out.diagnostics
    );
    assert_eq!(qreg_names(&anon_out.statements), ["ok"]);
}

#[test]
fn file_limit_fast_fail_vs_dedup_on_self_cycle_and_source_map_retry() {
    use std::cell::Cell;

    struct CountingResolver {
        inner: MemoryIncludeResolver,
        calls: Cell<usize>,
    }

    impl IncludeResolver for CountingResolver {
        fn resolve(
            &self,
            path: &str,
            requester_id: Option<&str>,
        ) -> Result<ResolvedInclude, IncludeError> {
            self.calls.set(self.calls.get() + 1);
            self.inner.resolve(path, requester_id)
        }
    }

    let mut inner = MemoryIncludeResolver::new();
    inner.insert("a.inc", "include \"a.inc\";\nqreg q[1];\n");
    let resolver = CountingResolver {
        inner,
        calls: Cell::new(0),
    };
    let root_src = "OPENQASM 2.0;\ninclude \"a.inc\";\nqreg after[1];\n";

    // Without deduplication, hitting `max_included_files = 1` stops before resolving the nested include.
    let mut sources = SourceMap::new();
    let root_id = sources.add_file("main.qasm", root_src).unwrap();
    let parsed = parse_in_source(root_id, root_src, &ParseOptions::strict());
    let no_dedup = ExpandOptions::strict()
        .with_max_included_files(1)
        .with_deduplicate_includes(false);
    let out = expand(
        "main.qasm",
        &parsed.program,
        &mut sources,
        &resolver,
        &ParseOptions::strict(),
        &no_dedup,
    );
    assert_eq!(resolver.calls.get(), 1);
    assert_eq!(sources.len(), 2);
    assert!(out.statements.is_empty());
    assert_eq!(out.diagnostics.len(), 1);
    assert_eq!(out.diagnostics[0].code.as_deref(), Some(diag::Q2I004));

    // Retrying with the same SourceMap appends a fresh entry for `a.inc` without invalidating spans.
    let retry = expand(
        "main.qasm",
        &parsed.program,
        &mut sources,
        &resolver,
        &ParseOptions::strict(),
        &no_dedup.with_max_included_files(2),
    );
    assert_eq!(sources.len(), 3);
    assert_eq!(qreg_names(&retry.statements), ["q", "after"]);
    assert_eq!(retry.diagnostics[0].code.as_deref(), Some(diag::Q2I002));

    // With deduplication enabled, the nested include is resolved, caught as a cycle, and expansion continues.
    resolver.calls.set(0);
    let (_, _, _, dedup_out) = expand_root(
        "main.qasm",
        root_src,
        &resolver,
        &ParseOptions::strict(),
        &ExpandOptions::strict()
            .with_max_included_files(1)
            .with_deduplicate_includes(true),
    );
    assert_eq!(resolver.calls.get(), 2);
    assert_eq!(qreg_names(&dedup_out.statements), ["q", "after"]);
    assert_eq!(dedup_out.diagnostics.len(), 1);
    assert_eq!(dedup_out.diagnostics[0].code.as_deref(), Some(diag::Q2I002));
}

#[test]
fn provenance_belongs_only_to_internal_library_declarations() {
    use qasmkit_qasm2::{
        CustomGateSig, Qelib1Resolver, SemanticOptions, analyze_program, qelib1_source,
    };
    let src = r#"include "wrapper.inc"; gate local a { h a; }"#;
    let mut user = MemoryIncludeResolver::new();
    user.insert(
        "wrapper.inc",
        r#"include "qelib1.inc"; gate wrapper a { h a; }"#,
    );
    for variant in [Qelib1::Spec, Qelib1::QiskitLegacy] {
        let opts = AnalyzeOptions::relaxed()
            .with_qelib1(variant)
            .with_qelib1_precedence(Qelib1Precedence::UserFirst)
            .with_semantic(
                SemanticOptions::relaxed()
                    .with_custom_gates(vec![CustomGateSig::new("injected", 0, 1)]),
            );
        let out = analyze_with_options("main", src, &user, &opts);
        let prog = out.verified().unwrap().as_resolved();
        assert_eq!(
            prog.gate_by_name("h").unwrap().embedded_qelib1(),
            Some(variant)
        );
        for name in ["local", "wrapper", "injected"] {
            assert_eq!(prog.gate_by_name(name).unwrap().embedded_qelib1(), None);
        }
        let parsed = parse_in_source(
            out.include_edges()[1].to,
            qelib1_source(variant).unwrap(),
            &opts.parse,
        );
        let public = analyze_program(None, &parsed.program.statements, &opts.semantic);
        assert!(
            public
                .verified()
                .unwrap()
                .as_resolved()
                .gates()
                .iter()
                .all(|g| g.embedded_qelib1().is_none())
        );
        for configured in [variant, Qelib1::None] {
            let wrapped = CountingResolver::new(Qelib1Resolver::new(variant));
            let external = analyze_with_options(
                "main",
                r#"include "qelib1.inc";"#,
                &wrapped,
                &opts.clone().with_qelib1(configured),
            );
            assert!(
                external
                    .verified()
                    .unwrap()
                    .as_resolved()
                    .gates()
                    .iter()
                    .all(|g| g.embedded_qelib1().is_none())
            );
        }
    }
}

#[test]
fn canonical_identity_conflicts_precede_cache_reuse_and_deduplication() {
    use qasmkit_qasm2::{QELIB1_SPEC_ID, qelib1_source};
    let mut user = MemoryIncludeResolver::new();
    user.insert_resolved(
        "copy",
        ResolvedInclude::new(
            QELIB1_SPEC_ID,
            "qelib1.inc",
            qelib1_source(Qelib1::Spec).unwrap(),
        ),
    );
    user.insert_resolved(
        "changed",
        ResolvedInclude::new(QELIB1_SPEC_ID, "qelib1.inc", ""),
    );
    for dedup in [false, true] {
        for (first, second) in [
            ("copy", "qelib1.inc"),
            ("qelib1.inc", "copy"),
            ("copy", "changed"),
        ] {
            let src = format!(r#"include "{first}"; include "{second}";"#);
            let opts = AnalyzeOptions::relaxed()
                .with_expand(ExpandOptions::default().with_deduplicate_includes(dedup));
            let out = analyze_with_options("main", &src, &user, &opts);
            assert!(out.verified().is_none());
            assert_eq!(out.include_edges().len(), 1);
            assert_eq!(out.diagnostics().len(), 1);
            let d = &out.diagnostics()[0];
            assert_eq!(d.code.as_deref(), Some(diag::Q2I005));
            assert_eq!(
                d.primary_span().unwrap().start as usize,
                src.rfind(second).unwrap() - 1
            );
            assert_eq!(
                out.partial_program()
                    .gate_by_name("h")
                    .unwrap()
                    .embedded_qelib1(),
                (first == "qelib1.inc").then_some(Qelib1::Spec)
            );
        }
    }
}

#[test]
fn directive_budget_counts_failed_and_deduplicated_attempts_before_resolution() {
    let src = r#"include "a"; include "missing"; include "a"; include "last";"#;
    for (limit, edges) in [(0, 0), (1, 1), (2, 1), (3, 2)] {
        let mut mem = MemoryIncludeResolver::new();
        mem.insert("a", "");
        let resolver = CountingResolver::new(mem);
        let (_, _, _, out) = expand_root(
            "main",
            src,
            &resolver,
            &ParseOptions::relaxed(),
            &ExpandOptions::default()
                .with_max_include_directives(limit)
                .with_deduplicate_includes(true)
                .with_max_included_files(1),
        );
        assert_eq!(resolver.calls(), limit);
        assert_eq!(out.include_edges.len(), edges);
        let d = out.diagnostics.last().unwrap();
        assert_eq!(d.code.as_deref(), Some(diag::Q2I004));
        assert_eq!(
            d.primary_span().unwrap().start as usize,
            src.match_indices('"').nth(limit * 2).unwrap().0
        );
    }
}

#[test]
fn resolved_bytes_charge_repeats_before_comparison_and_edge_recording() {
    let mut mem = MemoryIncludeResolver::new();
    let body = "//π";
    mem.insert_resolved("a", ResolvedInclude::new("same", "a", body));
    mem.insert_resolved("b", ResolvedInclude::new("same", "b", "//β"));
    for dedup in [false, true] {
        for (path, limit, edges, code) in [
            ("a", 0, 0, Some(diag::Q2I004)),
            ("a", 2 * body.len() - 1, 1, Some(diag::Q2I004)),
            ("a", 2 * body.len(), 2, None),
            ("b", 2 * body.len() - 1, 1, Some(diag::Q2I004)),
            ("b", 2 * body.len(), 1, Some(diag::Q2I005)),
        ] {
            let src = format!(r#"include "a"; include "{path}";"#);
            let (_, _, _, out) = expand_root(
                "main",
                &src,
                &mem,
                &ParseOptions::relaxed(),
                &ExpandOptions::default()
                    .with_max_resolved_bytes(limit)
                    .with_deduplicate_includes(dedup),
            );
            assert_eq!(out.include_edges.len(), edges);
            assert_eq!(
                out.diagnostics.first().and_then(|d| d.code.as_deref()),
                code
            );
            if let Some(d) = out.diagnostics.first() {
                assert_eq!(
                    d.primary_span().unwrap().start as usize,
                    if limit == 0 { 8 } else { 21 }
                );
            }
        }
    }
}

#[test]
fn expansion_diagnostics_share_one_budget_and_never_hide_failure() {
    let mut mem = MemoryIncludeResolver::new();
    mem.insert("bad", "@ @ @");
    for limit in [0, 1, 2] {
        let opts = AnalyzeOptions::relaxed()
            .with_expand(ExpandOptions::default().with_max_diagnostics(limit));
        let out = analyze_with_options(
            "main",
            r#"include "bad"; include "missing"; include "other";"#,
            &mem,
            &opts,
        );
        assert!(out.verified().is_none());
        assert_eq!(out.diagnostics().len(), limit.max(1));
        assert!(
            out.diagnostics()[0]
                .notes
                .iter()
                .any(|n| n.contains("included from main"))
        );
    }
}

#[test]
fn repeated_failing_and_deduplicated_includes_and_cyclic_conflicts_are_bounded() {
    // 100 repeated includes of a 4 KiB file (dedup on) and 100 failing includes (dedup off)
    // must both be capped by the directive, byte, and diagnostic budgets.
    let mut mem = MemoryIncludeResolver::new();
    mem.insert("pad.inc", " ".repeat(4096));
    let src_ok = "include \"pad.inc\";\n".repeat(100);
    let counting = CountingResolver::new(mem);
    let (_, _, _, dedup_out) = expand_root(
        "main.qasm",
        &src_ok,
        &counting,
        &ParseOptions::relaxed(),
        &ExpandOptions::default()
            .with_max_depth(1)
            .with_max_included_files(1)
            .with_max_expanded_statements(1)
            .with_deduplicate_includes(true)
            .with_max_include_directives(5)
            .with_max_resolved_bytes(4096 * 3),
    );
    assert_eq!(counting.calls(), 4);
    assert_eq!(dedup_out.include_edges.len(), 3);
    assert_eq!(dedup_out.diagnostics.len(), 1);
    assert_eq!(dedup_out.diagnostics[0].code.as_deref(), Some(diag::Q2I004));

    let src_fail = "include \"missing.inc\";\n".repeat(100);
    let empty = CountingResolver::new(MemoryIncludeResolver::new());
    let (_, _, _, fail_out) = expand_root(
        "main.qasm",
        &src_fail,
        &empty,
        &ParseOptions::relaxed(),
        &ExpandOptions::default()
            .with_deduplicate_includes(false)
            .with_max_include_directives(10)
            .with_max_diagnostics(3),
    );
    assert_eq!(empty.calls(), 10);
    assert!(fail_out.include_edges.is_empty());
    assert_eq!(fail_out.diagnostics.len(), 3);
    assert!(
        fail_out
            .diagnostics
            .iter()
            .all(|d| d.code.as_deref() == Some(diag::Q2I001))
    );

    // Repeated embedded `qelib1.inc` includes also charge byte and directive budgets
    // and preserve Q2I005 detection when a user resolver conflicts with the same id.
    let qelib_src = "include \"qelib1.inc\";\n".repeat(10);
    let qelib_len = qasmkit_qasm2::qelib1_source(Qelib1::Spec).unwrap().len();
    let out_embedded = analyze_with_options(
        "main.qasm",
        &qelib_src,
        &MemoryIncludeResolver::new(),
        &AnalyzeOptions::relaxed().with_expand(
            ExpandOptions::default()
                .with_deduplicate_includes(true)
                .with_max_included_files(1)
                .with_max_resolved_bytes(qelib_len * 2),
        ),
    );
    assert!(out_embedded.verified().is_none());
    assert_eq!(out_embedded.include_edges().len(), 2);
    assert_eq!(
        out_embedded.diagnostics()[0].code.as_deref(),
        Some(diag::Q2I004)
    );
}

#[test]
fn active_identity_conflict_precedes_cycle_detection() {
    let mut user = MemoryIncludeResolver::new();
    let first = r#"include "second"; qreg q[1];"#;
    user.insert_resolved("first", ResolvedInclude::new("same", "first", first));
    user.insert_resolved("second", ResolvedInclude::new("same", "second", ""));
    let root = analyze_with_options("same", first, &user, &AnalyzeOptions::relaxed());
    assert_eq!(root.diagnostics()[0].code.as_deref(), Some(diag::Q2I005));
    for dedup in [false, true] {
        let opts = AnalyzeOptions::relaxed()
            .with_expand(ExpandOptions::default().with_deduplicate_includes(dedup));
        let out = analyze_with_options("main", r#"include "first";"#, &user, &opts);
        assert_eq!(out.include_edges().len(), 1);
        assert_eq!(out.diagnostics().len(), 1);
        let d = &out.diagnostics()[0];
        assert_eq!(d.code.as_deref(), Some(diag::Q2I005));
        assert_eq!(d.primary_span().unwrap().start, 8);
        assert_eq!(out.partial_program().total_qubits(), 1);
    }
}

#[test]
fn include_budget_defaults() {
    let opts = ExpandOptions::default();
    assert_eq!(opts.max_include_directives, 4096);
    assert_eq!(opts.max_resolved_bytes, 64 * 1024 * 1024);
    assert_eq!(opts.max_diagnostics, 1024);
}
