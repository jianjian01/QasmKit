//! Resource and version policies.
use qasmkit_common::Version;

/// Limits for a single file. Safety limits on native recursion still apply.
#[derive(Clone, Debug)]
pub struct ParseOptions {
    /// Effective version for headerless files.
    pub default_version: Version,
    /// Require an explicit version on the root file.
    pub require_header: bool,
    /// Maximum source size in bytes.
    pub max_bytes: usize,
    /// Token count including trivia.
    pub max_tokens: usize,
    /// Maximum literal length in bytes.
    pub max_literal_bytes: usize,
    /// Maximum diagnostic count. Zero suppresses display, never failure.
    pub max_diagnostics: usize,
    /// Maximum nesting.
    pub max_depth: usize,
    /// Maximum syntax arena entries.
    pub max_nodes: usize,
    /// Parser work budget.
    pub max_steps: usize,
}
impl Default for ParseOptions {
    fn default() -> Self {
        Self {
            default_version: Version::new(3, 0),
            require_header: false,
            max_bytes: 4 << 20,
            max_tokens: 250_000,
            max_literal_bytes: 16_384,
            max_diagnostics: 100,
            max_depth: 48,
            max_nodes: 125_000,
            max_steps: 2_000_000,
        }
    }
}
/// Resolution policy for the exact path `stdgates.inc`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum StdlibPolicy {
    /// Use the embedded library before consulting the host.
    #[default]
    BuiltinFirst,
    /// Fall back to the embedded library only on a missing file.
    ExternalFirst,
    /// Only use the host resolver.
    Disabled,
}
/// Per-request limits, including repeat expansions.
#[derive(Clone, Debug)]
pub struct AnalyzeOptions {
    /// Per-file syntax settings and request-wide diagnostic cap.
    pub parse: ParseOptions,
    /// Trusted standard library selection.
    pub stdlib: StdlibPolicy,
    /// Distinct source count.
    pub max_files: usize,
    /// Maximum nested include edges.
    pub max_include_depth: usize,
    /// Host resolver calls.
    pub max_resolutions: usize,
    /// Total bytes in distinct files.
    pub max_unique_bytes: usize,
    /// Total source bytes visited, including cache hits.
    pub max_expanded_bytes: usize,
    /// Cumulative tokens (including trivia), statements and expressions across occurrences.
    pub max_expanded_nodes: usize,
    /// Binding, constant evaluation, view construction and overlap checks.
    pub max_work: usize,
    /// Permit runtime quantum indices with deferred bounds and overlap checks.
    pub dynamic_qubit_indices: bool,
    /// Maximum register or view width.
    pub max_width: usize,
    /// Maximum number of applications in a single broadcast.
    pub max_broadcast: usize,
}
impl Default for AnalyzeOptions {
    fn default() -> Self {
        Self {
            parse: ParseOptions::default(),
            stdlib: StdlibPolicy::default(),
            max_files: 128,
            max_include_depth: 32,
            max_resolutions: 1024,
            max_unique_bytes: 8 << 20,
            max_expanded_bytes: 16 << 20,
            max_expanded_nodes: 1_000_000,
            max_work: 2_000_000,
            dynamic_qubit_indices: false,
            max_width: 1_000_000,
            max_broadcast: 1_000_000,
        }
    }
}
