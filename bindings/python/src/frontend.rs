//! Python-independent analysis over a closed set of virtual files.
use std::cell::Cell;

use qasmkit_common::{
    Diagnostic, IncludeError, IncludeResolver, MemoryIncludeResolver, ResolvedInclude, SourceMap,
    Version,
};
use qasmkit_qasm2 as q2;
use qasmkit_qasm3 as q3;

pub(crate) const MAX_Q2_TOKENS: usize = 500_000;

pub(crate) enum Output {
    V2(Box<q2::FullAnalyzeOutput>),
    V3(Box<q3::FullAnalyzeOutput>),
}

impl Output {
    pub(crate) fn sources(&self) -> &SourceMap {
        match self {
            Self::V2(out) => out.sources(),
            Self::V3(out) => &out.expansion().sources,
        }
    }

    pub(crate) fn diagnostics(&self) -> &[Diagnostic] {
        match self {
            Self::V2(out) => out.diagnostics(),
            Self::V3(out) => &out.diagnostics,
        }
    }

    pub(crate) fn ok(&self) -> bool {
        match self {
            Self::V2(out) => out.verified().is_some(),
            Self::V3(out) => out.verified().is_some(),
        }
    }

    pub(crate) fn truncated(&self) -> bool {
        match self {
            // QASM 2 exposes no truncation flag for its merged diagnostics.
            Self::V2(_) => false,
            Self::V3(out) => out.truncated,
        }
    }
}

const MAX_PATH_BYTES: usize = 4096;

pub(crate) fn validate_paths(source_id: &str, includes: &[(String, String)]) -> Result<(), String> {
    // Use the resolver's own normalized keys for both collision and traversal checks.
    let mut keys = MemoryIncludeResolver::new();
    for path in std::iter::once(source_id).chain(includes.iter().map(|(key, _)| key.as_str())) {
        if path.is_empty()
            || path.len() > MAX_PATH_BYTES
            || path.starts_with('/')
            || path.contains(['\0', '\\', ':'])
            || matches!(path.rsplit('/').next(), Some("" | "." | ".."))
        {
            return Err(format!(
                "expected a relative virtual file path of at most {MAX_PATH_BYTES} bytes"
            ));
        }
        if keys.contains(path) {
            return Err(format!(
                "duplicate virtual path after normalization: {path}"
            ));
        }
        keys.insert(path, "");
    }
    if keys.iter().any(|(key, _)| key.starts_with("../")) {
        return Err("virtual file path escapes the root".into());
    }
    Ok(())
}

// The frontends account for expanded bytes after resolution. Also bound repeated
// copies made by the resolver, including cycles and rejected expansions.
struct Snapshot {
    files: MemoryIncludeResolver,
    remaining: Cell<usize>,
}

impl IncludeResolver for Snapshot {
    fn resolve(
        &self,
        path: &str,
        requester: Option<&str>,
    ) -> Result<ResolvedInclude, IncludeError> {
        if path.len() > MAX_PATH_BYTES {
            return Err(IncludeError::InvalidPath {
                path: String::new(),
                detail: "include path exceeds 4096 bytes".into(),
            });
        }
        if self.remaining.get() > 0 {
            let file = self.files.resolve(path, requester)?;
            if let Some(left) = self.remaining.get().checked_sub(file.content.len()) {
                self.remaining.set(left);
                return Ok(file);
            }
            self.remaining.set(0);
        }
        Err(IncludeError::Other {
            path: path.into(),
            detail: "virtual include read budget exceeded".into(),
        })
    }
}

#[cfg(test)]
pub(crate) fn analyze(
    version: &str,
    filename: &str,
    source_id: &str,
    source: &str,
    includes: Vec<(String, String)>,
) -> Result<Output, String> {
    analyze_with_options(version, filename, source_id, source, includes, false)
}

pub(crate) fn analyze_with_options(
    version: &str,
    filename: &str,
    source_id: &str,
    source: &str,
    includes: Vec<(String, String)>,
    dynamic_qubit_indices: bool,
) -> Result<Output, String> {
    validate_paths(source_id, &includes)?;
    let mut files = MemoryIncludeResolver::new();
    files.insert(source_id, source);
    for (path, content) in includes {
        files.insert(&path, content);
    }
    let resolver = Snapshot {
        files,
        remaining: Cell::new(64 << 20),
    };
    let root = resolver
        .files
        .get(source_id)
        .ok_or("missing virtual root file")?;
    match version {
        "2.0" if dynamic_qubit_indices => Err("dynamic_qubit_indices requires OpenQASM 3".into()),
        "2.0" => {
            let mut options = q2::AnalyzeOptions::strict();
            options.parse.allow_missing_version = true;
            options.parse.max_tokens = MAX_Q2_TOKENS;
            // Keep a sentinel because QASM 2 has no merged truncation flag.
            let limit = std::num::NonZeroUsize::MIN.saturating_add(crate::MAX_DIAGNOSTICS);
            options.expand.max_diagnostics = limit.get();
            Ok(Output::V2(Box::new(q2::analyze_with_root_id_limited(
                &root.id, filename, source, &resolver, &options, limit,
            ))))
        }
        "3.0" | "3.1" => {
            let mut options = q3::AnalyzeOptions {
                dynamic_qubit_indices,
                ..Default::default()
            };
            options.parse.default_version = Version::new(3, u32::from(version == "3.1"));
            options.parse.max_bytes = crate::MAX_BYTES;
            Ok(Output::V3(Box::new(q3::analyze_with_id(
                &root.id, filename, source, &resolver, &options,
            ))))
        }
        _ => Err("unsupported analysis version".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn q2_token_limit_precedes_ast_construction() {
        for item in [";", "//\n"] {
            let source = item.repeat(MAX_Q2_TOKENS + 1);
            let out = analyze("2.0", "main", "main", &source, vec![]).unwrap();
            assert!(!out.ok());
            assert_eq!(out.diagnostics().len(), 1);
            assert_eq!(out.diagnostics()[0].code.as_deref(), Some("Q2L010"));
        }
    }

    #[test]
    fn root_diagnostics_are_bounded_before_python_projection() {
        for body in ["=;", "qreg ;", "reset missing;"] {
            let source = format!("OPENQASM 2.0;{}", body.repeat(4096));
            let out = analyze("2.0", "main", "main", &source, vec![]).unwrap();
            assert!(!out.ok());
            assert_eq!(out.diagnostics().len(), crate::MAX_DIAGNOSTICS + 1);
        }
    }

    #[test]
    fn normalized_paths_are_unique_and_stay_under_root() {
        for path in [
            "",
            "/",
            "/root",
            "a/.",
            "a/..",
            "a/",
            "a/../../b",
            "a\0b",
            "a\\b",
            "builtin:q",
        ] {
            assert!(validate_paths(path, &[]).is_err(), "{path:?}");
        }
        assert!(validate_paths(&"a".repeat(MAX_PATH_BYTES + 1), &[]).is_err());
        assert!(validate_paths("p/main", &[("p//a/../main".into(), String::new())]).is_err());
        assert!(
            validate_paths(
                "main",
                &[("a".into(), String::new()), ("./a".into(), String::new())]
            )
            .is_err()
        );
    }

    #[test]
    fn normalized_root_is_a_cycle_target() {
        for (version, code) in [("2.0", "Q2I002"), ("3.0", "Q3I001")] {
            let out = analyze(
                version,
                "buffer",
                "p/./main",
                "include \"a.inc\";",
                vec![("p/a.inc".into(), "include \"main\";".into())],
            )
            .unwrap();
            assert!(!out.ok());
            assert!(
                out.diagnostics()
                    .iter()
                    .any(|d| d.code.as_deref() == Some(code)),
                "{:?}",
                out.diagnostics()
            );
            assert_eq!(out.sources().iter().next().unwrap().name(), "buffer");
        }
    }

    #[test]
    fn relative_before_fallback_and_raw_builtin_names() {
        for (version, library) in [("2.0", "qelib1.inc"), ("3.1", "stdgates.inc")] {
            let source = format!("include \"a.inc\"; include \"{library}\";");
            let files = vec![
                ("p/a.inc".into(), "include \"b.inc\";".into()),
                ("a.inc".into(), "invalid".into()),
                ("b.inc".into(), "gate mygate q { U(0,0,0) q; }".into()),
                (format!("p/{library}"), "invalid".into()),
            ];
            let out = analyze(version, "buffer", "p/main", &source, files.clone()).unwrap();
            assert!(out.ok(), "{:?}", out.diagnostics());
            assert!(!out.truncated());
            let out = analyze(
                version,
                "buffer",
                "p/main",
                &format!("include \"./{library}\";"),
                files,
            )
            .unwrap();
            assert!(!out.ok());
            assert!(
                out.sources()
                    .iter()
                    .any(|f| f.name() == format!("p/{library}"))
            );
        }
    }

    #[test]
    fn repeated_resolutions_charge_each_copy() {
        let mut files = MemoryIncludeResolver::new();
        files.insert("a", "abc");
        let resolver = Snapshot {
            files,
            remaining: Cell::new(5),
        };
        assert!(resolver.resolve("a", None).is_ok());
        assert!(resolver.resolve("a", None).is_err());
        assert_eq!(resolver.remaining.get(), 0);
    }
}
