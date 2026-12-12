//! Embedded OpenQASM 2 standard header (`qelib1.inc`).
//!
//! No filesystem access is performed; the header text is compiled straight
//! into the library with `include_str!`.

use qasmkit_common::{IncludeError, IncludeResolver, ResolvedInclude};

/// Canonical include identifier assigned to the embedded arXiv:1707.03429 `qelib1.inc`.
pub const QELIB1_SPEC_ID: &str = "builtin:qasm2/qelib1_spec.inc";

/// Canonical include identifier assigned to the embedded Qiskit legacy `qelib1.inc`.
pub const QELIB1_QISKIT_LEGACY_ID: &str = "builtin:qasm2/qelib1_qiskit_legacy.inc";

/// Logical include path matched by [`Qelib1Resolver`].
const QELIB1_PATH: &str = "qelib1.inc";

/// Embedded 23-gate standard header from Cross et al. (arXiv:1707.03429, Section 3.1).
const QELIB1_SPEC_SOURCE: &str = include_str!("../assets/qelib1_spec.inc");

/// Embedded 42-gate Qiskit legacy `qelib1.inc` (`Qiskit/qiskit`,
/// `qiskit/qasm/libs/qelib1.inc`, commit `49110f9c596fc509f189f38cfbdbb3100407bff2`).
const QELIB1_QISKIT_LEGACY_SOURCE: &str = include_str!("../assets/qelib1_qiskit_legacy.inc");

/// Selects which built-in `qelib1.inc` definition is exposed during expansion.
#[non_exhaustive]
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash, Default)]
pub enum Qelib1 {
    /// Original 23 standard gates from Cross et al. (arXiv:1707.03429, Section 3.1).
    ///
    /// Gate bodies are taken verbatim from the paper source bundle. In particular,
    /// `rz(phi) a` delegates to `u1(phi) a`, and `cu3(theta, phi, lambda) c, t`
    /// keeps the paper's 5-gate decomposition for Eq. (2)'s `SU(2)` `U` convention
    /// (later Qiskit legacy `qelib1.inc` files prepend `u1((lambda+phi)/2) c;`
    /// under a real-leading-entry `U` matrix convention, which differs by a
    /// controlled relative phase if expanded with Qiskit's `U` matrix).
    #[default]
    Spec,
    /// Qiskit legacy `qelib1.inc` containing 42 gates (`Qiskit/qiskit`,
    /// `qiskit/qasm/libs/qelib1.inc`, commit `49110f9c596fc509f189f38cfbdbb3100407bff2`,
    /// Apache-2.0 License).
    ///
    /// Includes all 23 paper gates plus 19 widely used Qiskit extensions (`u0`, `u`,
    /// `p`, `sx`, `sxdg`, `swap`, `cswap`, `crx`, `cry`, `cp`, `csx`, `cu`, `rxx`,
    /// `rzz`, `rccx`, `rc3x`, `c3x`, `c3sqrtx`, and `c4x`). Note that `crz`
    /// delegates to `rz` and `cu3` includes the leading `u1((lambda+phi)/2) c;`
    /// gate for Qiskit's real-leading-entry `U` convention.
    QiskitLegacy,
    /// Do not supply a built-in `qelib1.inc`.
    None,
}

/// Resolution precedence between the built-in `qelib1.inc` and a caller-supplied resolver.
#[non_exhaustive]
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash, Default)]
pub enum Qelib1Precedence {
    /// Built-in `qelib1.inc` is queried before the user-supplied resolver.
    #[default]
    BuiltinFirst,
    /// User-supplied resolver is queried before the built-in `qelib1.inc`.
    UserFirst,
}

/// Returns the embedded source text for `variant`, or `None` for [`Qelib1::None`].
pub const fn qelib1_source(variant: Qelib1) -> Option<&'static str> {
    match variant {
        Qelib1::Spec => Some(QELIB1_SPEC_SOURCE),
        Qelib1::QiskitLegacy => Some(QELIB1_QISKIT_LEGACY_SOURCE),
        Qelib1::None => None,
    }
}

/// Returns the canonical include identifier for `variant`, or `None` for [`Qelib1::None`].
pub const fn qelib1_canonical_id(variant: Qelib1) -> Option<&'static str> {
    match variant {
        Qelib1::Spec => Some(QELIB1_SPEC_ID),
        Qelib1::QiskitLegacy => Some(QELIB1_QISKIT_LEGACY_ID),
        Qelib1::None => None,
    }
}

/// [`IncludeResolver`] serving the embedded `qelib1.inc` on exact path match.
///
/// Only `path == "qelib1.inc"` (case-sensitive, without leading directory
/// components) is resolved; every other request returns [`IncludeError::NotFound`].
///
/// # Examples
///
/// ```
/// use qasmkit_common::IncludeResolver;
/// use qasmkit_qasm2::{QELIB1_QISKIT_LEGACY_ID, Qelib1, Qelib1Resolver};
///
/// let resolver = Qelib1Resolver::new(Qelib1::QiskitLegacy);
/// let file = resolver.resolve("qelib1.inc", None).unwrap();
/// assert_eq!(file.id, QELIB1_QISKIT_LEGACY_ID);
/// assert!(file.content.contains("gate swap"));
/// ```
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
pub struct Qelib1Resolver {
    variant: Qelib1,
}

impl Qelib1Resolver {
    /// Creates a resolver serving `variant`.
    pub const fn new(variant: Qelib1) -> Self {
        Self { variant }
    }

    /// Returns the configured standard header variant.
    pub const fn variant(self) -> Qelib1 {
        self.variant
    }
}

impl IncludeResolver for Qelib1Resolver {
    fn resolve(
        &self,
        path: &str,
        _requester_id: Option<&str>,
    ) -> Result<ResolvedInclude, IncludeError> {
        if path == QELIB1_PATH
            && let (Some(id), Some(src)) = (
                qelib1_canonical_id(self.variant),
                qelib1_source(self.variant),
            )
        {
            return Ok(ResolvedInclude::new(id, QELIB1_PATH, src));
        }
        Err(IncludeError::NotFound {
            path: path.to_owned(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ast::Stmt;
    use crate::options::ParseOptions;
    use crate::parse_include_with_options;

    fn assert_send_sync<T: Send + Sync>() {}

    #[test]
    fn resolver_is_send_and_sync() {
        assert_send_sync::<Qelib1Resolver>();
    }

    #[test]
    fn spec_source_parses_strictly_with_exact_23_gates() {
        let src = qelib1_source(Qelib1::Spec).expect("spec source present");
        assert!(qelib1_source(Qelib1::None).is_none());

        let parsed = parse_include_with_options(src, &ParseOptions::strict());
        assert!(
            parsed.diagnostics.is_empty(),
            "unexpected diagnostics: {:?}",
            parsed.diagnostics
        );

        let gates: Vec<&str> = parsed
            .statements
            .iter()
            .map(|stmt| match stmt {
                Stmt::Gate(decl) => decl.name.name.as_str(),
                other => panic!("unexpected statement in qelib1_spec.inc: {other:?}"),
            })
            .collect();

        let expected = [
            "u3", "u2", "u1", "cx", "id", "x", "y", "z", "h", "s", "sdg", "t", "tdg", "rx", "ry",
            "rz", "cz", "cy", "ch", "ccx", "crz", "cu1", "cu3",
        ];
        assert_eq!(gates, expected);
        assert!(!gates.contains(&"swap"));
        assert!(!gates.contains(&"cswap"));
        assert_eq!(qelib1_canonical_id(Qelib1::Spec), Some(QELIB1_SPEC_ID));
        assert_eq!(qelib1_canonical_id(Qelib1::None), None);
    }

    #[test]
    fn qiskit_legacy_source_parses_strictly_with_exact_42_gates() {
        let src = qelib1_source(Qelib1::QiskitLegacy).expect("qiskit legacy source present");
        assert_eq!(
            qelib1_canonical_id(Qelib1::QiskitLegacy),
            Some(QELIB1_QISKIT_LEGACY_ID)
        );
        assert_ne!(QELIB1_SPEC_ID, QELIB1_QISKIT_LEGACY_ID);

        let parsed = parse_include_with_options(src, &ParseOptions::strict());
        assert!(
            parsed.diagnostics.is_empty(),
            "unexpected diagnostics: {:?}",
            parsed.diagnostics
        );

        let gates: Vec<&str> = parsed
            .statements
            .iter()
            .map(|stmt| match stmt {
                Stmt::Gate(decl) => decl.name.name.as_str(),
                other => panic!("unexpected statement in qelib1_qiskit_legacy.inc: {other:?}"),
            })
            .collect();

        let expected = [
            "u3", "u2", "u1", "cx", "id", "u0", "u", "p", "x", "y", "z", "h", "s", "sdg", "t",
            "tdg", "rx", "ry", "rz", "sx", "sxdg", "cz", "cy", "swap", "ch", "ccx", "cswap", "crx",
            "cry", "crz", "cu1", "cp", "cu3", "csx", "cu", "rxx", "rzz", "rccx", "rc3x", "c3x",
            "c3sqrtx", "c4x",
        ];
        assert_eq!(gates.len(), 42);
        assert_eq!(gates, expected);
    }

    #[test]
    fn resolver_matches_exact_lowercase_filename_only() {
        let resolver = Qelib1Resolver::new(Qelib1::Spec);
        assert_eq!(resolver.variant(), Qelib1::Spec);

        let hit = resolver
            .resolve("qelib1.inc", Some("dir/sub/main.qasm"))
            .expect("exact match succeeds");
        assert_eq!(hit.id, QELIB1_SPEC_ID);
        assert_eq!(hit.display_name, "qelib1.inc");
        assert_eq!(hit.content, qelib1_source(Qelib1::Spec).unwrap());

        let legacy = Qelib1Resolver::new(Qelib1::QiskitLegacy);
        assert_eq!(legacy.variant(), Qelib1::QiskitLegacy);
        let legacy_hit = legacy
            .resolve("qelib1.inc", Some("dir/sub/main.qasm"))
            .expect("legacy exact match succeeds");
        assert_eq!(legacy_hit.id, QELIB1_QISKIT_LEGACY_ID);
        assert_eq!(legacy_hit.display_name, "qelib1.inc");
        assert_eq!(
            legacy_hit.content,
            qelib1_source(Qelib1::QiskitLegacy).unwrap()
        );

        for miss in ["./qelib1.inc", "QELIB1.INC", "dir/qelib1.inc", "other.inc"] {
            assert_eq!(
                resolver.resolve(miss, Some("dir/main.qasm")),
                Err(IncludeError::NotFound {
                    path: miss.to_owned(),
                })
            );
            assert_eq!(
                legacy.resolve(miss, Some("dir/main.qasm")),
                Err(IncludeError::NotFound {
                    path: miss.to_owned(),
                })
            );
        }

        let disabled = Qelib1Resolver::new(Qelib1::None);
        assert_eq!(
            disabled.resolve("qelib1.inc", None),
            Err(IncludeError::NotFound {
                path: "qelib1.inc".to_owned(),
            })
        );
    }
}
