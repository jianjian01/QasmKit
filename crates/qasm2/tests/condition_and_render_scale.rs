use qasmkit_common::{NoopIncludeResolver, RenderOptions, UnsignedInt};
use qasmkit_qasm2::{AnalyzeOptions, SemanticOptions, analyze_with_options};
use std::time::Instant;

fn analyze(src: &str, limit: Option<usize>) -> qasmkit_qasm2::FullAnalyzeOutput {
    analyze_with_options(
        "wide.qasm",
        src,
        &NoopIncludeResolver,
        &AnalyzeOptions::default()
            .with_semantic(SemanticOptions::default().with_max_condition_bit_work(limit)),
    )
}

#[test]
fn exact_condition_work_is_shared_and_preserves_following_statements() {
    let n = "340282366920938463463374607431768211456"; // 2^128
    let src = format!("creg c[128]; qreg q[1]; if(c=={n}) reset q; if(c=={n}) reset q; reset q;");
    let mut left = Some(100);
    assert_eq!(
        UnsignedInt::from_decimal_str(n)
            .unwrap()
            .exceeds_bit_width_with_budget(128, &mut left),
        Some(true)
    );
    let cost = 100 - left.unwrap();
    for limit in [None, Some(2 * cost)] {
        assert!(analyze(&src, limit).verified().is_some());
    }
    let out = analyze(&src, Some(2 * cost - 1));
    assert!(out.verified().is_none());
    let diag = out
        .diagnostics()
        .iter()
        .find(|d| d.code.as_deref() == Some("Q2S021"))
        .unwrap();
    let span = diag.primary_span().unwrap();
    assert_eq!(out.sources().slice(span), Some(n));
    assert_eq!(span.start as usize, src.rfind(n).unwrap());
    assert_eq!(out.into_parts().program.unwrap_err().operations().len(), 2);
}

#[test]
fn decimal_scale_avoids_long_division() {
    for d in [8_001, 16_001, 32_001, 64_001, 128_001, 300_001] {
        let bits = ((d - 1) as u128 * 3_321_928_094 / 1_000_000_000) + 1;
        let src = format!(
            "creg c[{bits}]; qreg q[1]; if (c == 1{}) reset q;",
            "0".repeat(d - 1)
        );
        let start = Instant::now();
        let out = qasmkit_qasm2::analyze("wide.qasm", &src);
        eprintln!("digits {d} {:?}", start.elapsed());
        assert!(out.verified().is_some());
        assert!(analyze(&src, Some(0)).verified().is_some());
        assert!(
            !out.diagnostics()
                .iter()
                .any(|d| d.code.as_deref() == Some("Q2S018"))
        );
    }
}

#[test]
fn rich_render_scale_keeps_output_proportional_to_label_count() {
    for n in [500, 1000, 2000, 4000, 8000] {
        let src = "A ".repeat(n);
        let out = qasmkit_qasm2::parse(&src);
        let start = Instant::now();
        let text = out.render_diagnostics_with("long.qasm", &src, &RenderOptions::rich());
        eprintln!("labels {n} {:?}", start.elapsed());
        assert!(text.contains(&format!("long.qasm:1:{}", 2 * n - 1)));
        assert!(text.len() < n * 1024);
    }
}
