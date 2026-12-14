//! Configuration for the OpenQASM 2 frontend stages.
//!
//! Every option struct starts from a documented preset (`relaxed()` is the
//! default, `strict()` follows arXiv:1707.03429 Appendix A together with the
//! `include` directive defined in the paper body) and can be tuned field by
//! field.

use qasmkit_common::DiagnosticPolicy;

use crate::stdlib::{Qelib1, Qelib1Precedence};

/// Options for lexing and parsing.
///
/// `relaxed()` (the `Default`) is QasmKit's own lenient preset; it is not
/// claimed to match any particular `qiskit.qasm2` release item by item.
/// When a lenient construct is disabled but present in the source, an error
/// diagnostic is reported and parsing continues with the same structure.
#[non_exhaustive]
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct ParseOptions {
    /// Allow omitting the `OPENQASM 2.0;` header in a main program.
    pub allow_missing_version: bool,
    /// Allow an integer version number such as `OPENQASM 2;`.
    pub allow_integer_version: bool,
    /// Allow a main program without any statement.
    pub allow_empty_program: bool,
    /// Allow redundant empty statements `;` at the top level.
    pub allow_empty_statements: bool,
    /// Allow trailing commas in parameter, argument and qubit lists.
    pub allow_trailing_commas: bool,
    /// Allow scientific notation without a decimal point (e.g. `1e-5`).
    pub allow_exponent_without_decimal: bool,
    /// Allow the unary plus prefix `+exp`.
    pub allow_unary_plus: bool,
    /// Allow `barrier;` without arguments at the top level or inside gate bodies.
    pub allow_empty_barrier: bool,
    /// Allow single-quoted include paths such as `include 'qelib1.inc';`.
    pub allow_single_quoted_include: bool,
    /// Maximum lexical items, including comments and excluding whitespace and EOF.
    /// Analysis shares this budget across the root and newly scanned includes.
    /// On overflow the offending file is discarded with Q2L010 before parsing.
    pub max_tokens: usize,
    /// Maximum actual tree depth of a single expression.
    ///
    /// Parsing and derived `Clone` and `PartialEq` on [`crate::ast::Expr`] recurse
    /// up to the realized expression depth (while `Drop` is iterative); avoid raising
    /// this to extreme values (such as `u32::MAX`) for untrusted input unless stack
    /// capacity is sized accordingly.
    pub max_expr_depth: u32,
    /// Maximum number of nodes of a single expression.
    pub max_expr_nodes: usize,
}

impl ParseOptions {
    /// Default expression depth budget.
    pub const DEFAULT_MAX_EXPR_DEPTH: u32 = 256;
    /// Default expression node budget.
    pub const DEFAULT_MAX_EXPR_NODES: usize = 4_096;

    /// QasmKit lenient preset (the default).
    pub const fn relaxed() -> Self {
        Self {
            allow_missing_version: true,
            allow_integer_version: true,
            allow_empty_program: true,
            allow_empty_statements: true,
            allow_trailing_commas: true,
            allow_exponent_without_decimal: true,
            allow_unary_plus: true,
            allow_empty_barrier: true,
            allow_single_quoted_include: true,
            max_tokens: usize::MAX,
            max_expr_depth: Self::DEFAULT_MAX_EXPR_DEPTH,
            max_expr_nodes: Self::DEFAULT_MAX_EXPR_NODES,
        }
    }

    /// Strict preset following arXiv:1707.03429 Appendix A plus body `include`.
    pub const fn strict() -> Self {
        Self {
            allow_missing_version: false,
            allow_integer_version: false,
            allow_empty_program: false,
            allow_empty_statements: false,
            allow_trailing_commas: false,
            allow_exponent_without_decimal: false,
            allow_unary_plus: false,
            allow_empty_barrier: false,
            allow_single_quoted_include: false,
            max_tokens: usize::MAX,
            max_expr_depth: Self::DEFAULT_MAX_EXPR_DEPTH,
            max_expr_nodes: Self::DEFAULT_MAX_EXPR_NODES,
        }
    }

    /// Sets [`ParseOptions::allow_missing_version`].
    pub const fn with_allow_missing_version(mut self, value: bool) -> Self {
        self.allow_missing_version = value;
        self
    }

    /// Sets [`ParseOptions::allow_integer_version`].
    pub const fn with_allow_integer_version(mut self, value: bool) -> Self {
        self.allow_integer_version = value;
        self
    }

    /// Sets [`ParseOptions::allow_empty_program`].
    pub const fn with_allow_empty_program(mut self, value: bool) -> Self {
        self.allow_empty_program = value;
        self
    }

    /// Sets [`ParseOptions::allow_empty_statements`].
    pub const fn with_allow_empty_statements(mut self, value: bool) -> Self {
        self.allow_empty_statements = value;
        self
    }

    /// Sets [`ParseOptions::allow_trailing_commas`].
    pub const fn with_allow_trailing_commas(mut self, value: bool) -> Self {
        self.allow_trailing_commas = value;
        self
    }

    /// Sets [`ParseOptions::allow_exponent_without_decimal`].
    pub const fn with_allow_exponent_without_decimal(mut self, value: bool) -> Self {
        self.allow_exponent_without_decimal = value;
        self
    }

    /// Sets [`ParseOptions::allow_unary_plus`].
    pub const fn with_allow_unary_plus(mut self, value: bool) -> Self {
        self.allow_unary_plus = value;
        self
    }

    /// Sets [`ParseOptions::allow_empty_barrier`].
    pub const fn with_allow_empty_barrier(mut self, value: bool) -> Self {
        self.allow_empty_barrier = value;
        self
    }

    /// Sets [`ParseOptions::allow_single_quoted_include`].
    pub const fn with_allow_single_quoted_include(mut self, value: bool) -> Self {
        self.allow_single_quoted_include = value;
        self
    }

    /// Sets [`ParseOptions::max_tokens`] (unlimited by default).
    pub const fn with_max_tokens(mut self, value: usize) -> Self {
        self.max_tokens = value;
        self
    }

    /// Sets [`ParseOptions::max_expr_depth`].
    pub const fn with_max_expr_depth(mut self, value: u32) -> Self {
        self.max_expr_depth = value;
        self
    }

    /// Sets [`ParseOptions::max_expr_nodes`].
    pub const fn with_max_expr_nodes(mut self, value: usize) -> Self {
        self.max_expr_nodes = value;
        self
    }
}

impl Default for ParseOptions {
    fn default() -> Self {
        Self::relaxed()
    }
}

/// Options controlling `include` expansion and its safety budgets.
#[non_exhaustive]
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct ExpandOptions {
    /// Maximum `include` nesting depth (root file is at depth `0`).
    pub max_depth: usize,
    /// Maximum cumulative number of actually expanded `include` directives.
    ///
    /// When [`ExpandOptions::deduplicate_includes`] is `true`, repeat includes of
    /// an already-expanded canonical `ResolvedInclude.id` are skipped without
    /// consuming this budget (except when the limit is `0`, which stops before
    /// querying the resolver).
    pub max_included_files: usize,
    /// Maximum directives encountered, including failed and deduplicated attempts.
    pub max_include_directives: usize,
    /// Maximum cumulative content bytes returned by successful resolutions,
    /// including repeated files, cycles and conflicting canonical identities.
    pub max_resolved_bytes: usize,
    /// Maximum diagnostics retained across expansion and parsing included files.
    /// If warnings fill the budget, the first error replaces the last warning.
    /// A zero limit still retains the first error on failure.
    pub max_diagnostics: usize,
    /// Maximum cumulative AST weight copied from included files (root file statements
    /// are excluded). Each statement, gate body operation, parameter/qubit operand,
    /// and expression node counts as `1` unit.
    pub max_expanded_statements: usize,
    /// When `true`, expand each logical file (by canonical `ResolvedInclude.id`) only once
    /// while still recording the resolved `include` edge.
    pub deduplicate_includes: bool,
}

impl ExpandOptions {
    /// Default maximum `include` nesting depth.
    pub const DEFAULT_MAX_DEPTH: usize = 64;
    /// Default maximum cumulative expanded `include` directives.
    pub const DEFAULT_MAX_INCLUDED_FILES: usize = 256;
    /// Default for [`ExpandOptions::max_include_directives`].
    pub const DEFAULT_MAX_INCLUDE_DIRECTIVES: usize = 4_096;
    /// Default for [`ExpandOptions::max_resolved_bytes`].
    pub const DEFAULT_MAX_RESOLVED_BYTES: usize = 64 * 1024 * 1024;
    /// Default for [`ExpandOptions::max_diagnostics`].
    pub const DEFAULT_MAX_DIAGNOSTICS: usize = 1_024;
    /// Default maximum cumulative expanded statements.
    pub const DEFAULT_MAX_EXPANDED_STATEMENTS: usize = 100_000;

    /// QasmKit lenient preset (the default).
    pub const fn relaxed() -> Self {
        Self {
            max_depth: Self::DEFAULT_MAX_DEPTH,
            max_included_files: Self::DEFAULT_MAX_INCLUDED_FILES,
            max_include_directives: Self::DEFAULT_MAX_INCLUDE_DIRECTIVES,
            max_resolved_bytes: Self::DEFAULT_MAX_RESOLVED_BYTES,
            max_diagnostics: Self::DEFAULT_MAX_DIAGNOSTICS,
            max_expanded_statements: Self::DEFAULT_MAX_EXPANDED_STATEMENTS,
            deduplicate_includes: false,
        }
    }

    /// Strict preset (uses the same textual-inclusion semantics and safety budgets).
    pub const fn strict() -> Self {
        Self::relaxed()
    }

    /// Sets [`ExpandOptions::max_depth`].
    pub const fn with_max_depth(mut self, value: usize) -> Self {
        self.max_depth = value;
        self
    }

    /// Sets [`ExpandOptions::max_included_files`].
    pub const fn with_max_included_files(mut self, value: usize) -> Self {
        self.max_included_files = value;
        self
    }

    /// Sets [`ExpandOptions::max_include_directives`].
    pub const fn with_max_include_directives(mut self, value: usize) -> Self {
        self.max_include_directives = value;
        self
    }

    /// Sets [`ExpandOptions::max_resolved_bytes`].
    pub const fn with_max_resolved_bytes(mut self, value: usize) -> Self {
        self.max_resolved_bytes = value;
        self
    }

    /// Sets [`ExpandOptions::max_diagnostics`].
    pub const fn with_max_diagnostics(mut self, value: usize) -> Self {
        self.max_diagnostics = value;
        self
    }

    /// Sets [`ExpandOptions::max_expanded_statements`].
    pub const fn with_max_expanded_statements(mut self, value: usize) -> Self {
        self.max_expanded_statements = value;
        self
    }

    /// Sets [`ExpandOptions::deduplicate_includes`].
    pub const fn with_deduplicate_includes(mut self, value: bool) -> Self {
        self.deduplicate_includes = value;
        self
    }
}

impl Default for ExpandOptions {
    fn default() -> Self {
        Self::relaxed()
    }
}

/// Pre-declared built-in gate signature usable without `gate`, `opaque`, or `include`.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct CustomGateSig {
    /// Gate identifier (must be a valid non-keyword OpenQASM 2 identifier).
    pub name: String,
    /// Number of classical angle parameters expected by this gate.
    pub num_params: usize,
    /// Number of quantum operands expected by this gate (must be at least `1`).
    pub num_qubits: usize,
}

impl CustomGateSig {
    /// Creates a pre-declared built-in gate signature.
    pub fn new(name: impl Into<String>, num_params: usize, num_qubits: usize) -> Self {
        Self {
            name: name.into(),
            num_params,
            num_qubits,
        }
    }
}

/// Options controlling semantic analysis.
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SemanticOptions {
    /// Allow zero-length register declarations (`qreg q[0];`, `creg c[0];`).
    pub allow_zero_length_register: bool,
    /// Allow gate formal parameters to shadow previously declared global gate names.
    ///
    /// Enabled in both [`SemanticOptions::relaxed`] and [`SemanticOptions::strict`]
    /// because arXiv:1707.03429 Section 3.1 `qelib1.inc` itself declares
    /// `gate cu3(theta,phi,lambda) c, t` after `gate t a`. Set to `false` as an
    /// opt-in lint to emit `Q2S009`.
    pub allow_gate_param_shadowing: bool,
    /// Diagnostic policy for duplicate or overlapping qubits in a `barrier`.
    pub duplicate_barrier_qubit: DiagnosticPolicy,
    /// Diagnostic policy for `if (c == n)` where `n >= 2^len(c)`.
    pub impossible_if_condition: DiagnosticPolicy,
    /// Shared limit on decimal limb visits in exact condition width checks.
    /// See [`qasmkit_common::UnsignedInt::exceeds_bit_width_with_budget`].
    /// Exhaustion is an error (`Q2S021`). `None` disables this protection.
    pub max_condition_bit_work: Option<usize>,
    /// Diagnostic policy for top-level angle expressions that evaluate to `NaN` or `±inf`.
    pub non_finite_expr: DiagnosticPolicy,
    /// Pre-declared built-in gate signatures injected into the global namespace.
    pub custom_gates: Vec<CustomGateSig>,
}

impl SemanticOptions {
    /// Default for [`SemanticOptions::max_condition_bit_work`].
    pub const DEFAULT_MAX_CONDITION_BIT_WORK: usize = 4_000_000;

    /// Sets [`SemanticOptions::max_condition_bit_work`].
    pub const fn with_max_condition_bit_work(mut self, value: Option<usize>) -> Self {
        self.max_condition_bit_work = value;
        self
    }

    /// QasmKit lenient preset (the default).
    pub const fn relaxed() -> Self {
        Self {
            allow_zero_length_register: true,
            allow_gate_param_shadowing: true,
            duplicate_barrier_qubit: DiagnosticPolicy::Warn,
            impossible_if_condition: DiagnosticPolicy::Warn,
            max_condition_bit_work: Some(Self::DEFAULT_MAX_CONDITION_BIT_WORK),
            non_finite_expr: DiagnosticPolicy::Error,
            custom_gates: Vec::new(),
        }
    }

    /// Strict compliance preset.
    pub const fn strict() -> Self {
        Self {
            allow_zero_length_register: false,
            allow_gate_param_shadowing: true,
            duplicate_barrier_qubit: DiagnosticPolicy::Error,
            impossible_if_condition: DiagnosticPolicy::Warn,
            max_condition_bit_work: Some(Self::DEFAULT_MAX_CONDITION_BIT_WORK),
            non_finite_expr: DiagnosticPolicy::Error,
            custom_gates: Vec::new(),
        }
    }

    /// Sets [`SemanticOptions::allow_zero_length_register`].
    pub const fn with_allow_zero_length_register(mut self, value: bool) -> Self {
        self.allow_zero_length_register = value;
        self
    }

    /// Sets [`SemanticOptions::allow_gate_param_shadowing`].
    pub const fn with_allow_gate_param_shadowing(mut self, value: bool) -> Self {
        self.allow_gate_param_shadowing = value;
        self
    }

    /// Sets [`SemanticOptions::duplicate_barrier_qubit`].
    pub const fn with_duplicate_barrier_qubit(mut self, value: DiagnosticPolicy) -> Self {
        self.duplicate_barrier_qubit = value;
        self
    }

    /// Sets [`SemanticOptions::impossible_if_condition`].
    pub const fn with_impossible_if_condition(mut self, value: DiagnosticPolicy) -> Self {
        self.impossible_if_condition = value;
        self
    }

    /// Sets [`SemanticOptions::non_finite_expr`].
    pub const fn with_non_finite_expr(mut self, value: DiagnosticPolicy) -> Self {
        self.non_finite_expr = value;
        self
    }

    /// Sets [`SemanticOptions::custom_gates`].
    pub fn with_custom_gates(mut self, value: Vec<CustomGateSig>) -> Self {
        self.custom_gates = value;
        self
    }
}

impl Default for SemanticOptions {
    fn default() -> Self {
        Self::relaxed()
    }
}

/// Aggregated options for the one-shot [`crate::analyze_with_options`] pipeline.
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AnalyzeOptions {
    /// Options for lexing and parsing both root and included files.
    pub parse: ParseOptions,
    /// Options for `include` expansion.
    pub expand: ExpandOptions,
    /// Options for semantic validation.
    pub semantic: SemanticOptions,
    /// Embedded `qelib1.inc` variant supplied during expansion.
    pub qelib1: Qelib1,
    /// Query order between embedded `qelib1.inc` and the caller-supplied resolver.
    pub qelib1_precedence: Qelib1Precedence,
}

impl AnalyzeOptions {
    /// QasmKit lenient preset (the default).
    pub const fn relaxed() -> Self {
        Self {
            parse: ParseOptions::relaxed(),
            expand: ExpandOptions::relaxed(),
            semantic: SemanticOptions::relaxed(),
            qelib1: Qelib1::Spec,
            qelib1_precedence: Qelib1Precedence::BuiltinFirst,
        }
    }

    /// Strict compliance preset.
    pub const fn strict() -> Self {
        Self {
            parse: ParseOptions::strict(),
            expand: ExpandOptions::strict(),
            semantic: SemanticOptions::strict(),
            qelib1: Qelib1::Spec,
            qelib1_precedence: Qelib1Precedence::BuiltinFirst,
        }
    }

    /// Sets [`AnalyzeOptions::parse`].
    pub const fn with_parse(mut self, value: ParseOptions) -> Self {
        self.parse = value;
        self
    }

    /// Sets [`AnalyzeOptions::expand`].
    pub const fn with_expand(mut self, value: ExpandOptions) -> Self {
        self.expand = value;
        self
    }

    /// Sets [`AnalyzeOptions::semantic`].
    pub fn with_semantic(mut self, value: SemanticOptions) -> Self {
        self.semantic = value;
        self
    }

    /// Sets [`AnalyzeOptions::qelib1`].
    pub const fn with_qelib1(mut self, value: Qelib1) -> Self {
        self.qelib1 = value;
        self
    }

    /// Sets [`AnalyzeOptions::qelib1_precedence`].
    pub const fn with_qelib1_precedence(mut self, value: Qelib1Precedence) -> Self {
        self.qelib1_precedence = value;
        self
    }
}

impl Default for AnalyzeOptions {
    fn default() -> Self {
        Self::relaxed()
    }
}

/// Line ending style produced by the OpenQASM 2 emitter.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash, Default)]
pub enum LineEnding {
    /// Line feed (`\n`).
    #[default]
    Lf,
    /// Carriage return followed by line feed (`\r\n`).
    CrLf,
}

impl LineEnding {
    /// Returns the line terminator string slice.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Lf => "\n",
            Self::CrLf => "\r\n",
        }
    }
}

/// Controls how references to [`SemanticOptions::custom_gates`] are handled by
/// [`crate::emit_resolved`].
#[non_exhaustive]
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash, Default)]
pub enum CustomBuiltinEmit {
    /// Do not emit declarations; callers re-analyzing the output must pass matching `custom_gates`.
    #[default]
    Omit,
    /// Emit `opaque` declarations for referenced custom built-ins so the output is self-contained.
    EmitOpaque,
    /// Fail with [`crate::EmitError::UnemittableCustomBuiltin`] if any custom built-in is referenced.
    Reject,
}

/// Configuration for strict canonical OpenQASM 2 emission.
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EmitOptions {
    /// Indentation inserted before each line inside a `gate` body (default `"  "`).
    ///
    /// Must consist strictly of ASCII spaces (` `) or horizontal tabs (`\t`);
    /// other characters are rejected with [`crate::EmitError::InvalidIndent`].
    /// Emitted indentation bytes count toward [`EmitOptions::max_output_bytes`].
    pub indent: String,
    /// Line ending emitted between lines and optionally appended at EOF.
    pub line_ending: LineEnding,
    /// Whether zero-parameter gate/opaque declarations and calls include empty `()`.
    pub emit_empty_parens: bool,
    /// Whether emitted output ends with a single line terminator.
    pub ensure_trailing_newline: bool,
    /// How [`crate::emit_resolved`] emits references to pre-registered custom built-in gates.
    pub custom_builtins: CustomBuiltinEmit,
    /// Maximum length in UTF-8 bytes allowed for emitted source text (default `Some(64 MiB)`).
    ///
    /// Guards both [`crate::emit_program`] and [`crate::emit_resolved`] against quadratic
    /// expansion (for example, materializing repeated compact empty `barrier;` statements
    /// across many registers) and extreme indentation lengths. Set to `None` to remove the
    /// configured cap (fallible reservation failure still returns
    /// [`crate::EmitError::OutputTooLarge`]). Outputs exceeding `u32::MAX` bytes cannot be
    /// re-parsed by this crate (`Q2L009`).
    pub max_output_bytes: Option<usize>,
}

impl EmitOptions {
    /// Default indentation string used inside `gate` declaration bodies.
    pub const DEFAULT_INDENT: &'static str = "  ";

    /// Default maximum emitted output size in bytes (64 MiB).
    pub const DEFAULT_MAX_OUTPUT_BYTES: usize = 64 * 1024 * 1024;

    /// Returns the default emission options (two-space indent, LF, no empty parens,
    /// trailing newline enabled, [`CustomBuiltinEmit::Omit`], and a 64 MiB output cap).
    pub fn new() -> Self {
        Self::default()
    }

    /// Sets [`EmitOptions::indent`].
    pub fn with_indent(mut self, value: impl Into<String>) -> Self {
        self.indent = value.into();
        self
    }

    /// Sets [`EmitOptions::line_ending`].
    pub const fn with_line_ending(mut self, value: LineEnding) -> Self {
        self.line_ending = value;
        self
    }

    /// Sets [`EmitOptions::emit_empty_parens`].
    pub const fn with_emit_empty_parens(mut self, value: bool) -> Self {
        self.emit_empty_parens = value;
        self
    }

    /// Sets [`EmitOptions::ensure_trailing_newline`].
    pub const fn with_ensure_trailing_newline(mut self, value: bool) -> Self {
        self.ensure_trailing_newline = value;
        self
    }

    /// Sets [`EmitOptions::custom_builtins`].
    pub const fn with_custom_builtins(mut self, value: CustomBuiltinEmit) -> Self {
        self.custom_builtins = value;
        self
    }

    /// Sets [`EmitOptions::max_output_bytes`].
    pub const fn with_max_output_bytes(mut self, value: Option<usize>) -> Self {
        self.max_output_bytes = value;
        self
    }
}

impl Default for EmitOptions {
    fn default() -> Self {
        Self {
            indent: Self::DEFAULT_INDENT.to_owned(),
            line_ending: LineEnding::Lf,
            emit_empty_parens: false,
            ensure_trailing_newline: true,
            custom_builtins: CustomBuiltinEmit::Omit,
            max_output_bytes: Some(Self::DEFAULT_MAX_OUTPUT_BYTES),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_is_relaxed() {
        assert_eq!(ParseOptions::default(), ParseOptions::relaxed());
    }

    #[test]
    fn presets_differ_only_in_switches() {
        let r = ParseOptions::relaxed();
        let s = ParseOptions::strict();
        let switches = |o: ParseOptions| {
            [
                o.allow_missing_version,
                o.allow_integer_version,
                o.allow_empty_program,
                o.allow_empty_statements,
                o.allow_trailing_commas,
                o.allow_exponent_without_decimal,
                o.allow_unary_plus,
                o.allow_empty_barrier,
                o.allow_single_quoted_include,
            ]
        };
        assert!(switches(r).iter().all(|&b| b));
        assert!(switches(s).iter().all(|&b| !b));
        assert_eq!((r.max_expr_depth, r.max_expr_nodes), (256, 4_096));
        assert_eq!((s.max_expr_depth, s.max_expr_nodes), (256, 4_096));
    }

    #[test]
    fn setters_override_single_fields() {
        let o = ParseOptions::strict()
            .with_allow_missing_version(true)
            .with_allow_integer_version(true)
            .with_allow_empty_program(true)
            .with_allow_empty_statements(true)
            .with_allow_trailing_commas(true)
            .with_allow_exponent_without_decimal(true)
            .with_allow_unary_plus(true)
            .with_allow_empty_barrier(true)
            .with_allow_single_quoted_include(true)
            .with_max_expr_depth(8)
            .with_max_expr_nodes(16);
        assert_eq!(
            o,
            ParseOptions::relaxed()
                .with_max_expr_depth(8)
                .with_max_expr_nodes(16)
        );
    }

    #[test]
    fn expand_semantic_and_analyze_presets_and_setters() {
        assert_eq!(ExpandOptions::default(), ExpandOptions::relaxed());
        assert_eq!(ExpandOptions::strict(), ExpandOptions::relaxed());
        let exp = ExpandOptions::strict()
            .with_max_depth(4)
            .with_max_included_files(5)
            .with_max_include_directives(7)
            .with_max_resolved_bytes(8)
            .with_max_diagnostics(9)
            .with_max_expanded_statements(6)
            .with_deduplicate_includes(true);
        assert_eq!(exp.max_depth, 4);
        assert_eq!(exp.max_included_files, 5);
        assert_eq!(exp.max_include_directives, 7);
        assert_eq!(exp.max_resolved_bytes, 8);
        assert_eq!(exp.max_diagnostics, 9);
        assert_eq!(exp.max_expanded_statements, 6);
        assert!(exp.deduplicate_includes);

        let sr = SemanticOptions::relaxed();
        let ss = SemanticOptions::strict();
        assert_eq!(SemanticOptions::default(), sr);
        assert!(sr.allow_zero_length_register);
        assert!(!ss.allow_zero_length_register);
        assert!(sr.allow_gate_param_shadowing);
        assert!(ss.allow_gate_param_shadowing);
        assert_eq!(sr.duplicate_barrier_qubit, DiagnosticPolicy::Warn);
        assert_eq!(ss.duplicate_barrier_qubit, DiagnosticPolicy::Error);
        assert_eq!(sr.impossible_if_condition, DiagnosticPolicy::Warn);
        assert_eq!(ss.impossible_if_condition, DiagnosticPolicy::Warn);
        assert_eq!(sr.non_finite_expr, DiagnosticPolicy::Error);
        assert_eq!(ss.non_finite_expr, DiagnosticPolicy::Error);
        assert!(sr.custom_gates.is_empty());
        assert!(ss.custom_gates.is_empty());

        let custom = vec![CustomGateSig::new("iswap", 0, 2)];
        let tuned = ss
            .with_allow_zero_length_register(true)
            .with_allow_gate_param_shadowing(false)
            .with_duplicate_barrier_qubit(DiagnosticPolicy::Allow)
            .with_impossible_if_condition(DiagnosticPolicy::Error)
            .with_non_finite_expr(DiagnosticPolicy::Warn)
            .with_custom_gates(custom.clone());
        assert!(tuned.allow_zero_length_register);
        assert!(!tuned.allow_gate_param_shadowing);
        assert_eq!(tuned.duplicate_barrier_qubit, DiagnosticPolicy::Allow);
        assert_eq!(tuned.impossible_if_condition, DiagnosticPolicy::Error);
        assert_eq!(tuned.non_finite_expr, DiagnosticPolicy::Warn);
        assert_eq!(tuned.custom_gates, custom);

        assert_eq!(AnalyzeOptions::default(), AnalyzeOptions::relaxed());
        assert_eq!(AnalyzeOptions::strict().parse, ParseOptions::strict());
        assert_eq!(AnalyzeOptions::strict().expand, ExpandOptions::strict());
        assert_eq!(AnalyzeOptions::strict().semantic, SemanticOptions::strict());
        let ao = AnalyzeOptions::relaxed()
            .with_parse(ParseOptions::strict())
            .with_expand(exp)
            .with_semantic(tuned.clone())
            .with_qelib1(Qelib1::None)
            .with_qelib1_precedence(Qelib1Precedence::UserFirst);
        assert_eq!(ao.parse, ParseOptions::strict());
        assert_eq!(ao.expand, exp);
        assert_eq!(ao.semantic, tuned);
        assert_eq!(ao.qelib1, Qelib1::None);
        assert_eq!(ao.qelib1_precedence, Qelib1Precedence::UserFirst);
    }

    #[test]
    fn emit_options_defaults_and_setters() {
        assert_eq!(LineEnding::default(), LineEnding::Lf);
        assert_eq!(LineEnding::Lf.as_str(), "\n");
        assert_eq!(LineEnding::CrLf.as_str(), "\r\n");
        assert_eq!(CustomBuiltinEmit::default(), CustomBuiltinEmit::Omit);

        let def = EmitOptions::default();
        assert_eq!(EmitOptions::new(), def);
        assert_eq!(def.indent, "  ");
        assert_eq!(def.line_ending, LineEnding::Lf);
        assert!(!def.emit_empty_parens);
        assert!(def.ensure_trailing_newline);
        assert_eq!(def.custom_builtins, CustomBuiltinEmit::Omit);
        assert_eq!(
            def.max_output_bytes,
            Some(EmitOptions::DEFAULT_MAX_OUTPUT_BYTES)
        );

        let custom = EmitOptions::new()
            .with_indent("\t")
            .with_line_ending(LineEnding::CrLf)
            .with_emit_empty_parens(true)
            .with_ensure_trailing_newline(false)
            .with_custom_builtins(CustomBuiltinEmit::EmitOpaque)
            .with_max_output_bytes(Some(1024));
        assert_eq!(custom.indent, "\t");
        assert_eq!(custom.line_ending, LineEnding::CrLf);
        assert!(custom.emit_empty_parens);
        assert!(!custom.ensure_trailing_newline);
        assert_eq!(custom.custom_builtins, CustomBuiltinEmit::EmitOpaque);
        assert_eq!(custom.max_output_bytes, Some(1024));
        assert_eq!(custom.with_max_output_bytes(None).max_output_bytes, None);
    }
}
