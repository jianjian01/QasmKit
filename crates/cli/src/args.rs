//! Zero-dependency command-line argument parser built on [`std::ffi::OsString`].

use std::ffi::{OsStr, OsString};
use std::path::PathBuf;

use crate::error::UsageError;
use crate::input::InputSpec;
use crate::output::{ColorMode, OutputArgs, OutputFormat, OutputTarget};
use crate::pipeline::{
    BasisChoice, CompatPreset, FrontendOptions, InlineMode, LanguageChoice, Qelib1Choice,
    ResolvedLanguage, StatsMode, TargetChoice,
};
use qasmkit_sim::{PauliTerm, Precision};

/// Package version baked into the binary at build time.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// Default shot count for `qasmkit sample` (library default is `1`).
pub const DEFAULT_SAMPLE_SHOTS: u64 = 1024;

/// Default root seed for `qasmkit sample`.
pub const DEFAULT_SAMPLE_SEED: u64 = 0;

/// Simulation backend selected via `qasmkit sample --method`.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
pub enum SampleMethod {
    /// Automatically prefer Clifford stabilizer sampling and fall back to statevector.
    Auto,
    /// Exact state-vector sampling (`OutputKind::Samples`).
    #[default]
    Statevector,
    /// Exact Clifford stabilizer tableau sampling (`OutputKind::StabilizerSamples`).
    Stabilizer,
}

impl SampleMethod {
    /// Canonical lowercase name used in text and JSON output.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Statevector => "statevector",
            Self::Stabilizer => "stabilizer",
        }
    }
}

/// Subcommand help page selector.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum HelpTopic {
    /// Help text for `qasmkit check`.
    Check,
    /// Help text for `qasmkit stats`.
    Stats,
    /// Help text for `qasmkit sample`.
    Sample,
    /// Help text for `qasmkit statevector`.
    Statevector,
    /// Help text for `qasmkit expect`.
    Expect,
    /// Help text for `qasmkit normalize`.
    Normalize,
    /// Help text for `qasmkit expand`.
    Expand,
    /// Help text for `qasmkit decompose`.
    Decompose,
    /// Help text for `qasmkit convert`.
    Convert,
}

/// Shared options parsed for analysis-backed subcommands.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CommonArgs {
    /// Frontend compatibility, `qelib1.inc`, and include directory options.
    pub frontend: FrontendOptions,
    /// Diagnostic color policy for stderr.
    pub color: ColorMode,
    /// Suppress non-result auxiliary output (such as diagnostic count summaries).
    pub quiet: bool,
}

/// Validated arguments for `qasmkit check`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CheckArgs {
    /// Shared frontend and diagnostic options.
    pub common: CommonArgs,
    /// Treat warnings as failure (exit code `1`) while preserving original severity.
    pub deny_warnings: bool,
    /// Output representation (`text` or `json`).
    pub format: OutputFormat,
    /// One or more input paths or at most one `-` (stdin).
    pub inputs: Vec<InputSpec>,
}

/// Validated arguments for `qasmkit stats`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StatsArgs {
    /// Shared frontend and diagnostic options.
    pub common: CommonArgs,
    /// Counting mode (`calls`, `inline`, or `u_cx`).
    pub mode: StatsMode,
    /// Output representation (`text` or `json`).
    pub format: OutputFormat,
    /// Output destination (`stdout` or protected file path).
    pub output: OutputArgs,
    /// Single input path or `-` (stdin).
    pub input: InputSpec,
}

/// Validated arguments for `qasmkit sample`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SampleArgs {
    /// Shared frontend and diagnostic options.
    pub common: CommonArgs,
    /// Output representation (`text` or `json`).
    pub format: OutputFormat,
    /// Output destination (`stdout` or protected file path).
    pub output: OutputArgs,
    /// Positive number of shots requested (`>= 1`; simulator enforces ceiling `1_000_000`).
    pub shots: u64,
    /// Root Philox random seed.
    pub seed: u64,
    /// Simulation backend (`auto`, `statevector`, or `stabilizer`).
    pub method: SampleMethod,
    /// Amplitude precision (`double` or `single`).
    pub precision: Precision,
    /// Optional thread limit override (`--threads`).
    pub threads: Option<usize>,
    /// Enable fast simulator optimizations (`--optimize`).
    pub optimize: bool,
    /// Single input path or `-` (stdin).
    pub input: InputSpec,
}

/// Validated arguments for `qasmkit statevector`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StatevectorArgs {
    /// Shared frontend and diagnostic options.
    pub common: CommonArgs,
    /// Output representation (`text` or `json`).
    pub format: OutputFormat,
    /// Output destination (`stdout` or protected file path).
    pub output: OutputArgs,
    /// Output measurement probabilities instead of complex amplitudes.
    pub probabilities: bool,
    /// Amplitude precision (`double` or `single`).
    pub precision: Precision,
    /// Optional thread limit override (`--threads`).
    pub threads: Option<usize>,
    /// Enable fast simulator optimizations (`--optimize`).
    pub optimize: bool,
    /// Single input path or `-` (stdin).
    pub input: InputSpec,
}

/// Validated arguments for `qasmkit expect`.
#[derive(Clone, Debug, PartialEq)]
pub struct ExpectArgs {
    /// Shared frontend and diagnostic options.
    pub common: CommonArgs,
    /// Output representation (`text` or `json`).
    pub format: OutputFormat,
    /// Output destination (`stdout` or protected file path).
    pub output: OutputArgs,
    /// Weighted Pauli terms whose sum is evaluated.
    pub pauli_terms: Vec<PauliTerm>,
    /// Amplitude precision (`double` or `single`).
    pub precision: Precision,
    /// Optional thread limit override (`--threads`).
    pub threads: Option<usize>,
    /// Enable fast simulator optimizations (`--optimize`).
    pub optimize: bool,
    /// Single input path or `-` (stdin).
    pub input: InputSpec,
}

/// Validated arguments for `qasmkit normalize`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NormalizeArgs {
    /// Input language selection (`--lang auto|qasm2|qasm3`).
    pub lang: LanguageChoice,
    /// OpenQASM parser compatibility preset (`--strict` vs `--relaxed`).
    pub preset: CompatPreset,
    /// Diagnostic color policy for stderr.
    pub color: ColorMode,
    /// Suppress diagnostic count summaries on stderr.
    pub quiet: bool,
    /// Check whether input is already normalized without emitting output.
    pub check: bool,
    /// Output destination (`stdout` or protected file path).
    pub output: OutputArgs,
    /// Single input path or `-` (stdin).
    pub input: InputSpec,
}

/// Validated arguments for `qasmkit expand`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExpandArgs {
    /// Shared frontend and diagnostic options.
    pub common: CommonArgs,
    /// Output destination (`stdout` or protected file path).
    pub output: OutputArgs,
    /// Single input path or `-` (stdin).
    pub input: InputSpec,
}

/// Validated arguments for `qasmkit decompose`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DecomposeArgs {
    /// Shared frontend and diagnostic options.
    pub common: CommonArgs,
    /// Target inlining or basis decomposition mode (default `--inline-only`).
    pub mode: InlineMode,
    /// Target output language (`--target auto|qasm2|qasm3`).
    pub target: TargetChoice,
    /// Explicitly opt into dropping unrepresentable uncontrolled global phase (`LQ2W001`).
    pub allow_phase_loss: bool,
    /// Output destination (`stdout` or protected file path).
    pub output: OutputArgs,
    /// Single input path or `-` (stdin).
    pub input: InputSpec,
}

/// Validated arguments for `qasmkit convert`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConvertArgs {
    /// Shared frontend and diagnostic options.
    pub common: CommonArgs,
    /// Target output language (`qasm2` or `qasm3`).
    pub to: ResolvedLanguage,
    /// Explicitly opt into dropping unrepresentable uncontrolled global phase (`LQ2W001`).
    pub allow_phase_loss: bool,
    /// Output destination (`stdout` or protected file path).
    pub output: OutputArgs,
    /// Single input path or `-` (stdin).
    pub input: InputSpec,
}

/// Parsed top-level CLI request.
#[derive(Clone, Debug, PartialEq)]
pub enum Command {
    /// Print top-level or subcommand help to stdout and exit `0`.
    Help(Option<HelpTopic>),
    /// Print version string to stdout and exit `0`.
    Version,
    /// Validate one or more OpenQASM 2/3 files and their included dependencies.
    Check(CheckArgs),
    /// Analyze static circuit statistics and logical depth for one input.
    Stats(StatsArgs),
    /// Run ideal CPU sampling for one input.
    Sample(SampleArgs),
    /// Evolve a pure-unitary circuit and print its statevector or probabilities.
    Statevector(StatevectorArgs),
    /// Evaluate the expectation value of a Pauli sum on a pure-unitary circuit.
    Expect(ExpectArgs),
    /// Normalize a single OpenQASM 2/3 root file while preserving `include` directives.
    Normalize(NormalizeArgs),
    /// Expand includes and emit self-contained canonical OpenQASM 2/3 source.
    Expand(ExpandArgs),
    /// Inline composite gates, decompose into a target basis, or convert between versions.
    Decompose(DecomposeArgs),
    /// Convert between OpenQASM 2 and OpenQASM 3 without forcing gate inlining.
    Convert(ConvertArgs),
}

/// Top-level usage summary shared by `--help` and missing-command diagnostics.
pub const USAGE: &str = "\
Usage:
  qasmkit <COMMAND> [OPTIONS]
  qasmkit -h | --help
  qasmkit -V | --version";

/// Renders the top-level `--help` text listing all v1 commands.
pub fn top_level_help() -> String {
    format!(
        "\
qasmkit {VERSION}
Command-line tool for OpenQASM 2 and 3 circuits

{USAGE}

Commands:
  check        Validate OpenQASM 2/3 files and included dependencies
  stats        Report circuit registers, gate counts, operations, and logical depth
  sample       Run ideal CPU sampling and report classical bitstring counts
  statevector  Evolve a pure-unitary circuit and report amplitudes or probabilities
  expect       Evaluate a Pauli observable expectation value on a pure-unitary circuit
  normalize    Normalize a root OpenQASM 2/3 file while preserving include directives (alias: fmt)
  expand       Expand includes into self-contained canonical OpenQASM 2/3 source
  decompose    Inline composite gates, decompose to a basis, or convert between versions
  convert      Convert between OpenQASM 2 and OpenQASM 3 via IR without forcing inlining

Options:
  -h, --help     Print help information
  -V, --version  Print version information

Run `qasmkit <COMMAND> --help` for command-specific options.
"
    )
}

/// Renders subcommand-specific `--help` text.
pub fn subcommand_help(topic: HelpTopic) -> String {
    match topic {
        HelpTopic::Check => "\
Usage:
  qasmkit check [OPTIONS] <INPUT>...

Validate one or more OpenQASM 2/3 files and their included dependencies.

Arguments:
  <INPUT>...  OpenQASM 2/3 file path(s), or `-` to read standard input (at most once)

Options:
      --lang <auto|qasm2|qasm3>    Select input language (default: auto)
      --strict                     Use strict OpenQASM preset (requires version header)
      --relaxed                    Use relaxed OpenQASM preset (default)
  -I, --include-dir <DIR>          Add an include search directory (repeatable)
      --qelib1 <spec|qiskit|none>  Select embedded qelib1.inc preset for QASM 2 (default: spec)
      --deny-warnings              Fail with exit code 1 when warnings are emitted
      --format <text|json>         Select output format (default: text)
      --color <auto|always|never>  Control ANSI colors on stderr (default: auto)
      --quiet                      Hide diagnostic count summaries
  -h, --help                       Print help information
"
        .to_owned(),
        HelpTopic::Stats => "\
Usage:
  qasmkit stats [OPTIONS] <INPUT>

Report circuit registers, gate counts, operations, and logical depth.

Arguments:
  <INPUT>  OpenQASM 2/3 file path, or `-` to read standard input

Options:
      --inline                     Inline composite gates before counting (keeps standard and opaque gates)
      --basis <u,cx>               Decompose into the universal {U, CX, GPhase} basis (rejects opaque gates)
      --format <text|json>         Select output format (default: text)
      --lang <auto|qasm2|qasm3>    Select input language (default: auto)
      --strict                     Use strict OpenQASM preset
      --relaxed                    Use relaxed OpenQASM preset (default)
  -I, --include-dir <DIR>          Add an include search directory (repeatable)
      --qelib1 <spec|qiskit|none>  Select embedded qelib1.inc preset for QASM 2 (default: spec)
  -o, --output <PATH>              Write output to PATH instead of stdout (`-` for stdout)
  -f, --force                      Allow `-o` to overwrite an existing regular file
      --color <auto|always|never>  Control ANSI colors on stderr (default: auto)
      --quiet                      Hide diagnostic count summaries
  -h, --help                       Print help information
"
        .to_owned(),
        HelpTopic::Sample => "\
Usage:
  qasmkit sample [OPTIONS] <INPUT>

Run ideal CPU sampling and report classical bitstring counts and metadata.

Arguments:
  <INPUT>  OpenQASM 2/3 file path, or `-` to read standard input

Options:
  -s, --shots <N>                       Positive number of shots to draw (default: 1024)
      --seed <N>                        Root RNG seed as unsigned decimal u64 (default: 0)
      --method <statevector|stabilizer> Select simulation backend (default: statevector)
      --format <text|json>              Select output format (default: text)
      --lang <auto|qasm2|qasm3>         Select input language (default: auto)
      --strict                          Use strict OpenQASM preset
      --relaxed                         Use relaxed OpenQASM preset (default)
  -I, --include-dir <DIR>               Add an include search directory (repeatable)
      --qelib1 <spec|qiskit|none>       Select embedded qelib1.inc preset for QASM 2 (default: spec)
  -o, --output <PATH>                   Write output to PATH instead of stdout (`-` for stdout)
  -f, --force                           Allow `-o` to overwrite an existing regular file
      --color <auto|always|never>       Control ANSI colors on stderr (default: auto)
      --quiet                           Hide auxiliary notes and diagnostic count summaries
  -h, --help                            Print help information
"
        .to_owned(),
        HelpTopic::Normalize => "\
Usage:
  qasmkit normalize [OPTIONS] <INPUT>

Normalize a root OpenQASM 2/3 file while preserving include directives.

Arguments:
  <INPUT>  OpenQASM 2/3 file path, or `-` to read standard input

Options:
      --lang <auto|qasm2|qasm3>    Select input language (default: auto)
      --strict                     Use strict OpenQASM preset
      --relaxed                    Use relaxed OpenQASM preset (default)
  -o, --output <PATH>              Write output to PATH instead of stdout (`-` for stdout)
  -f, --force                      Allow `-o` to overwrite an existing regular file
      --color <auto|always|never>  Control ANSI colors on stderr (default: auto)
      --quiet                      Hide diagnostic count summaries
  -h, --help                       Print help information
"
        .to_owned(),
        HelpTopic::Expand => "\
Usage:
  qasmkit expand [OPTIONS] <INPUT>

Expand includes and emit self-contained canonical OpenQASM 2/3 source.

Arguments:
  <INPUT>  OpenQASM 2/3 file path, or `-` to read standard input

Options:
      --lang <auto|qasm2|qasm3>    Select input language (default: auto)
      --strict                     Use strict OpenQASM preset
      --relaxed                    Use relaxed OpenQASM preset (default)
  -I, --include-dir <DIR>          Add an include search directory (repeatable)
      --qelib1 <spec|qiskit|none>  Select embedded qelib1.inc preset for QASM 2 (default: spec)
  -o, --output <PATH>              Write output to PATH instead of stdout (`-` for stdout)
  -f, --force                      Allow `-o` to overwrite an existing regular file
      --color <auto|always|never>  Control ANSI colors on stderr (default: auto)
      --quiet                      Hide diagnostic count summaries
  -h, --help                       Print help information
"
        .to_owned(),
        HelpTopic::Decompose => "\
Usage:
  qasmkit decompose [OPTIONS] <INPUT>

Inline composite gates, decompose into a target basis, or convert between OpenQASM 2/3.

Arguments:
  <INPUT>  OpenQASM 2/3 file path, or `-` to read standard input

Options:
      --inline-only                Inline composite gates while keeping standard and opaque gates (default)
      --basis <u,cx>               Decompose into the universal {U, CX} basis (rejects opaque gates)
      --target <auto|qasm2|qasm3>  Select output language (default: auto, matches input)
      --allow-phase-loss           Drop unrepresentable uncontrolled global phase for QASM 2 (LQ2W001)
      --lang <auto|qasm2|qasm3>    Select input language (default: auto)
      --strict                     Use strict OpenQASM preset
      --relaxed                    Use relaxed OpenQASM preset (default)
  -I, --include-dir <DIR>          Add an include search directory (repeatable)
      --qelib1 <spec|qiskit|none>  Select embedded qelib1.inc preset for QASM 2 (default: spec)
  -o, --output <PATH>              Write output to PATH instead of stdout (`-` for stdout)
  -f, --force                      Allow `-o` to overwrite an existing regular file
      --color <auto|always|never>  Control ANSI colors on stderr (default: auto)
      --quiet                      Hide diagnostic count summaries (retains phase-loss warnings)
  -h, --help                       Print help information
"
        .to_owned(),
        HelpTopic::Convert => "\
Usage:
  qasmkit convert --to <qasm2|qasm3> [OPTIONS] <INPUT>

Convert between OpenQASM 2 and OpenQASM 3 via verified IR without forcing gate inlining.

Arguments:
  <INPUT>  OpenQASM 2/3 file path, or `-` to read standard input

Options:
      --to <qasm2|qasm3>           Target output language (required)
      --allow-phase-loss           Drop unrepresentable uncontrolled global phase for QASM 2 (LQ2W001)
      --assume-zeroed              Assume OpenQASM 3 qubits start in |0> during IR lowering
      --lang <auto|qasm2|qasm3>    Select input language (default: auto)
      --strict                     Use strict OpenQASM preset
      --relaxed                    Use relaxed OpenQASM preset (default)
  -I, --include-dir <DIR>          Add an include search directory (repeatable)
      --qelib1 <spec|qiskit|none>  Select embedded qelib1.inc preset for QASM 2 (default: spec)
  -o, --output <PATH>              Write output to PATH instead of stdout (`-` for stdout)
  -f, --force                      Allow `-o` to overwrite an existing regular file
      --color <auto|always|never>  Control ANSI colors on stderr (default: auto)
      --quiet                      Hide diagnostic count summaries
  -h, --help                       Print help information
"
        .to_owned(),
        HelpTopic::Statevector => "\
Usage:
  qasmkit statevector [OPTIONS] <INPUT>

Evolve a pure-unitary OpenQASM 2/3 circuit and report state amplitudes or probabilities.

Arguments:
  <INPUT>  OpenQASM 2/3 file path, or `-` to read standard input

Options:
      --probabilities              Report measurement probabilities instead of complex amplitudes
      --precision <double|single>  Amplitude precision (default: double)
      --threads <N>                Maximum execution threads (positive integer)
      --optimize                   Enable opt-in simulator optimizations
      --assume-zeroed              Assume OpenQASM 3 qubits start in |0> during IR lowering
      --format <text|json>         Select output format (default: text)
      --lang <auto|qasm2|qasm3>    Select input language (default: auto)
      --strict                     Use strict OpenQASM preset
      --relaxed                    Use relaxed OpenQASM preset (default)
  -I, --include-dir <DIR>          Add an include search directory (repeatable)
      --qelib1 <spec|qiskit|none>  Select embedded qelib1.inc preset for QASM 2 (default: spec)
  -o, --output <PATH>              Write output to PATH instead of stdout (`-` for stdout)
  -f, --force                      Allow `-o` to overwrite an existing regular file
      --color <auto|always|never>  Control ANSI colors on stderr (default: auto)
      --quiet                      Hide diagnostic count summaries
  -h, --help                       Print help information
"
        .to_owned(),
        HelpTopic::Expect => "\
Usage:
  qasmkit expect --pauli <TERM>... [OPTIONS] <INPUT>

Evaluate the expectation value of a weighted sum of Pauli observables.

Arguments:
  <INPUT>  OpenQASM 2/3 file path, or `-` to read standard input

Options:
      --pauli <TERM>               Pauli product term (repeatable, e.g. \"Z0 Z1\" or \"-0.5 X0\")
      --precision <double|single>  Amplitude precision (default: double)
      --threads <N>                Maximum execution threads (positive integer)
      --optimize                   Enable opt-in simulator optimizations
      --assume-zeroed              Assume OpenQASM 3 qubits start in |0> during IR lowering
      --format <text|json>         Select output format (default: text)
      --lang <auto|qasm2|qasm3>    Select input language (default: auto)
      --strict                     Use strict OpenQASM preset
      --relaxed                    Use relaxed OpenQASM preset (default)
  -I, --include-dir <DIR>          Add an include search directory (repeatable)
      --qelib1 <spec|qiskit|none>  Select embedded qelib1.inc preset for QASM 2 (default: spec)
  -o, --output <PATH>              Write output to PATH instead of stdout (`-` for stdout)
  -f, --force                      Allow `-o` to overwrite an existing regular file
      --color <auto|always|never>  Control ANSI colors on stderr (default: auto)
      --quiet                      Hide diagnostic count summaries
  -h, --help                       Print help information
"
        .to_owned(),
    }
}

/// Renders the `-V` / `--version` line.
pub fn version_line() -> String {
    format!("qasmkit {VERSION}\n")
}

/// Parses arguments (excluding `argv[0]`) into a validated [`Command`].
///
/// All conflicts, duplicates, unknown options, missing inputs, and invalid enum
/// or numeric values are rejected before any input is read.
pub fn parse_args<I>(args: I) -> Result<Command, UsageError>
where
    I: IntoIterator<Item = OsString>,
{
    let mut iter = args.into_iter();
    let mut help = false;
    let mut version = false;
    let mut end_of_options = false;

    while let Some(raw) = iter.next() {
        if !end_of_options {
            let bytes = raw.as_encoded_bytes();
            if bytes == b"--" {
                end_of_options = true;
                continue;
            }
            if bytes.len() > 2 && bytes.starts_with(b"--") {
                parse_top_long_option(&raw, &mut help, &mut version)?;
                continue;
            }
            if bytes.len() > 1 && bytes.starts_with(b"-") {
                parse_top_short_options(&raw, &mut help, &mut version)?;
                continue;
            }
        }

        let display = format_arg(&raw);
        if help {
            return Err(UsageError::message(format!(
                "unexpected argument `{display}` with `--help`"
            )));
        }
        if version {
            return Err(UsageError::message(format!(
                "unexpected argument `{display}` with `--version`"
            )));
        }

        if !end_of_options {
            match raw.to_str() {
                Some("check") => return parse_check_args(&mut iter),
                Some("stats") => return parse_stats_args(&mut iter),
                Some("sample") => return parse_sample_args(&mut iter),
                Some("statevector") => return parse_statevector_args(&mut iter),
                Some("expect") => return parse_expect_args(&mut iter),
                Some("normalize" | "fmt") => return parse_normalize_args(&mut iter),
                Some("expand") => return parse_expand_args(&mut iter),
                Some("decompose") => return parse_decompose_args(&mut iter),
                Some("convert") => return parse_convert_args(&mut iter),
                _ => {}
            }
        }

        return Err(UsageError::message(format!("unknown command `{display}`")));
    }

    match (help, version) {
        (true, false) => Ok(Command::Help(None)),
        (false, true) => Ok(Command::Version),
        (false, false) => Err(UsageError::MissingCommand),
        // Checked eagerly while scanning flags, kept exhaustive without panicking.
        (true, true) => Err(UsageError::message(
            "options `--help` and `--version` cannot be used together",
        )),
    }
}

fn parse_top_long_option(
    raw: &OsStr,
    help: &mut bool,
    version: &mut bool,
) -> Result<(), UsageError> {
    let bytes = raw.as_encoded_bytes();
    if bytes.starts_with(b"--help=") {
        return Err(UsageError::message("option `--help` does not take a value"));
    }
    if bytes.starts_with(b"--version=") {
        return Err(UsageError::message(
            "option `--version` does not take a value",
        ));
    }

    match raw.to_str() {
        Some("--help") => set_help(help, *version),
        Some("--version") => set_version(*help, version),
        _ => {
            let lossy = raw.to_string_lossy();
            let name = lossy
                .split_once('=')
                .map_or(lossy.as_ref(), |(head, _)| head);
            Err(UsageError::message(format!("unknown option `{name}`")))
        }
    }
}

fn parse_top_short_options(
    raw: &OsStr,
    help: &mut bool,
    version: &mut bool,
) -> Result<(), UsageError> {
    let Some(text) = raw.to_str() else {
        return Err(UsageError::message(format!(
            "unknown option `{}`",
            format_arg(raw)
        )));
    };

    for ch in text[1..].chars() {
        match ch {
            'h' => set_help(help, *version)?,
            'V' => set_version(*help, version)?,
            other => {
                return Err(UsageError::message(format!("unknown option `-{other}`")));
            }
        }
    }
    Ok(())
}

fn set_help(help: &mut bool, version: bool) -> Result<(), UsageError> {
    if version {
        return Err(UsageError::message(
            "options `--help` and `--version` cannot be used together",
        ));
    }
    if *help {
        return Err(UsageError::message(
            "option `--help` cannot be specified more than once",
        ));
    }
    *help = true;
    Ok(())
}

fn set_version(help: bool, version: &mut bool) -> Result<(), UsageError> {
    if help {
        return Err(UsageError::message(
            "options `--help` and `--version` cannot be used together",
        ));
    }
    if *version {
        return Err(UsageError::message(
            "option `--version` cannot be specified more than once",
        ));
    }
    *version = true;
    Ok(())
}

#[derive(Copy, Clone, Default)]
struct SubcommandSpec {
    name: &'static str,
    allow_multiple_inputs: bool,
    allow_include_and_qelib1: bool,
    allow_deny_warnings: bool,
    allow_format: bool,
    allow_output_file: bool,
    allow_sample_options: bool,
    allow_sim_tuning: bool,
    allow_probabilities: bool,
    allow_pauli: bool,
    allow_assume_zeroed: bool,
    allow_normalize_check: bool,
    allow_stats_inline: bool,
    allow_decompose_inline_only: bool,
    allow_basis: bool,
    allow_phase_loss: bool,
    allow_target: bool,
    allow_to: bool,
}

#[derive(Default)]
struct SubcommandState {
    help: bool,
    seen_other_option: bool,
    lang: Option<LanguageChoice>,
    target: Option<TargetChoice>,
    to: Option<ResolvedLanguage>,
    preset: Option<CompatPreset>,
    qelib1: Option<Qelib1Choice>,
    color: Option<ColorMode>,
    format: Option<OutputFormat>,
    deny_warnings: bool,
    quiet: bool,
    include_dirs: Vec<PathBuf>,
    assume_zeroed: bool,
    normalize_check: bool,
    output: Option<OutputTarget>,
    force: bool,
    shots: Option<u64>,
    seed: Option<u64>,
    method: Option<SampleMethod>,
    precision: Option<Precision>,
    threads: Option<usize>,
    optimize: bool,
    probabilities: bool,
    pauli_terms: Vec<PauliTerm>,
    inline_flag: bool,
    inline_only_flag: bool,
    basis: Option<BasisChoice>,
    allow_phase_loss: bool,
    inputs: Vec<InputSpec>,
    seen_stdin: bool,
}

struct ParsedSubcommand {
    help: bool,
    common: CommonArgs,
    target: TargetChoice,
    to: Option<ResolvedLanguage>,
    deny_warnings: bool,
    normalize_check: bool,
    format: OutputFormat,
    output: OutputArgs,
    shots: u64,
    seed: u64,
    method: SampleMethod,
    precision: Precision,
    threads: Option<usize>,
    optimize: bool,
    probabilities: bool,
    pauli_terms: Vec<PauliTerm>,
    inline_flag: bool,
    basis: Option<BasisChoice>,
    allow_phase_loss: bool,
    inputs: Vec<InputSpec>,
}

fn parse_check_args<I>(iter: &mut I) -> Result<Command, UsageError>
where
    I: Iterator<Item = OsString>,
{
    let parsed = parse_subcommand_args(
        iter,
        SubcommandSpec {
            name: "check",
            allow_multiple_inputs: true,
            allow_include_and_qelib1: true,
            allow_deny_warnings: true,
            allow_format: true,
            ..SubcommandSpec::default()
        },
    )?;
    if parsed.help {
        return Ok(Command::Help(Some(HelpTopic::Check)));
    }
    Ok(Command::Check(CheckArgs {
        common: parsed.common,
        deny_warnings: parsed.deny_warnings,
        format: parsed.format,
        inputs: parsed.inputs,
    }))
}

fn parse_stats_args<I>(iter: &mut I) -> Result<Command, UsageError>
where
    I: Iterator<Item = OsString>,
{
    let parsed = parse_subcommand_args(
        iter,
        SubcommandSpec {
            name: "stats",
            allow_include_and_qelib1: true,
            allow_format: true,
            allow_output_file: true,
            allow_assume_zeroed: true,
            allow_stats_inline: true,
            allow_basis: true,
            ..SubcommandSpec::default()
        },
    )?;
    if parsed.help {
        return Ok(Command::Help(Some(HelpTopic::Stats)));
    }
    let input = take_single_input(parsed.inputs, "stats")?;
    let mode = match (parsed.inline_flag, parsed.basis) {
        (false, None) => StatsMode::Calls,
        (true, None) => StatsMode::Inline,
        (false, Some(BasisChoice::UCx)) => StatsMode::UCx,
        (true, Some(_)) => {
            return Err(UsageError::message(
                "options `--inline` and `--basis` cannot be used together",
            ));
        }
    };
    Ok(Command::Stats(StatsArgs {
        common: parsed.common,
        mode,
        format: parsed.format,
        output: parsed.output,
        input,
    }))
}

fn parse_sample_args<I>(iter: &mut I) -> Result<Command, UsageError>
where
    I: Iterator<Item = OsString>,
{
    let parsed = parse_subcommand_args(
        iter,
        SubcommandSpec {
            name: "sample",
            allow_include_and_qelib1: true,
            allow_format: true,
            allow_output_file: true,
            allow_sample_options: true,
            allow_sim_tuning: true,
            allow_assume_zeroed: true,
            ..SubcommandSpec::default()
        },
    )?;
    if parsed.help {
        return Ok(Command::Help(Some(HelpTopic::Sample)));
    }
    let input = take_single_input(parsed.inputs, "sample")?;
    Ok(Command::Sample(SampleArgs {
        common: parsed.common,
        format: parsed.format,
        output: parsed.output,
        shots: parsed.shots,
        seed: parsed.seed,
        method: parsed.method,
        precision: parsed.precision,
        threads: parsed.threads,
        optimize: parsed.optimize,
        input,
    }))
}

fn parse_statevector_args<I>(iter: &mut I) -> Result<Command, UsageError>
where
    I: Iterator<Item = OsString>,
{
    let parsed = parse_subcommand_args(
        iter,
        SubcommandSpec {
            name: "statevector",
            allow_include_and_qelib1: true,
            allow_format: true,
            allow_output_file: true,
            allow_sim_tuning: true,
            allow_probabilities: true,
            allow_assume_zeroed: true,
            ..SubcommandSpec::default()
        },
    )?;
    if parsed.help {
        return Ok(Command::Help(Some(HelpTopic::Statevector)));
    }
    let input = take_single_input(parsed.inputs, "statevector")?;
    Ok(Command::Statevector(StatevectorArgs {
        common: parsed.common,
        format: parsed.format,
        output: parsed.output,
        probabilities: parsed.probabilities,
        precision: parsed.precision,
        threads: parsed.threads,
        optimize: parsed.optimize,
        input,
    }))
}

fn parse_expect_args<I>(iter: &mut I) -> Result<Command, UsageError>
where
    I: Iterator<Item = OsString>,
{
    let parsed = parse_subcommand_args(
        iter,
        SubcommandSpec {
            name: "expect",
            allow_include_and_qelib1: true,
            allow_format: true,
            allow_output_file: true,
            allow_sim_tuning: true,
            allow_pauli: true,
            allow_assume_zeroed: true,
            ..SubcommandSpec::default()
        },
    )?;
    if parsed.help {
        return Ok(Command::Help(Some(HelpTopic::Expect)));
    }
    if parsed.pauli_terms.is_empty() {
        return Err(UsageError::message(
            "missing required `--pauli <TERM>` for `expect`",
        ));
    }
    let input = take_single_input(parsed.inputs, "expect")?;
    Ok(Command::Expect(ExpectArgs {
        common: parsed.common,
        format: parsed.format,
        output: parsed.output,
        pauli_terms: parsed.pauli_terms,
        precision: parsed.precision,
        threads: parsed.threads,
        optimize: parsed.optimize,
        input,
    }))
}

fn parse_normalize_args<I>(iter: &mut I) -> Result<Command, UsageError>
where
    I: Iterator<Item = OsString>,
{
    let parsed = parse_subcommand_args(
        iter,
        SubcommandSpec {
            name: "normalize",
            allow_output_file: true,
            allow_normalize_check: true,
            ..SubcommandSpec::default()
        },
    )?;
    if parsed.help {
        return Ok(Command::Help(Some(HelpTopic::Normalize)));
    }
    if parsed.normalize_check && matches!(parsed.output.target, OutputTarget::File(_)) {
        return Err(UsageError::message(
            "options `--check` and `--output` cannot be used together",
        ));
    }
    let input = take_single_input(parsed.inputs, "normalize")?;
    Ok(Command::Normalize(NormalizeArgs {
        lang: parsed.common.frontend.lang,
        preset: parsed.common.frontend.preset,
        color: parsed.common.color,
        quiet: parsed.common.quiet,
        check: parsed.normalize_check,
        output: parsed.output,
        input,
    }))
}

fn parse_expand_args<I>(iter: &mut I) -> Result<Command, UsageError>
where
    I: Iterator<Item = OsString>,
{
    let parsed = parse_subcommand_args(
        iter,
        SubcommandSpec {
            name: "expand",
            allow_include_and_qelib1: true,
            allow_output_file: true,
            ..SubcommandSpec::default()
        },
    )?;
    if parsed.help {
        return Ok(Command::Help(Some(HelpTopic::Expand)));
    }
    let input = take_single_input(parsed.inputs, "expand")?;
    Ok(Command::Expand(ExpandArgs {
        common: parsed.common,
        output: parsed.output,
        input,
    }))
}

fn parse_decompose_args<I>(iter: &mut I) -> Result<Command, UsageError>
where
    I: Iterator<Item = OsString>,
{
    let parsed = parse_subcommand_args(
        iter,
        SubcommandSpec {
            name: "decompose",
            allow_include_and_qelib1: true,
            allow_output_file: true,
            allow_assume_zeroed: true,
            allow_decompose_inline_only: true,
            allow_basis: true,
            allow_phase_loss: true,
            allow_target: true,
            ..SubcommandSpec::default()
        },
    )?;
    if parsed.help {
        return Ok(Command::Help(Some(HelpTopic::Decompose)));
    }
    let input = take_single_input(parsed.inputs, "decompose")?;
    let mode = match parsed.basis {
        Some(basis) => InlineMode::Basis(basis),
        None => InlineMode::InlineOnly,
    };
    Ok(Command::Decompose(DecomposeArgs {
        common: parsed.common,
        mode,
        target: parsed.target,
        allow_phase_loss: parsed.allow_phase_loss,
        output: parsed.output,
        input,
    }))
}

fn parse_convert_args<I>(iter: &mut I) -> Result<Command, UsageError>
where
    I: Iterator<Item = OsString>,
{
    let parsed = parse_subcommand_args(
        iter,
        SubcommandSpec {
            name: "convert",
            allow_include_and_qelib1: true,
            allow_output_file: true,
            allow_assume_zeroed: true,
            allow_phase_loss: true,
            allow_to: true,
            ..SubcommandSpec::default()
        },
    )?;
    if parsed.help {
        return Ok(Command::Help(Some(HelpTopic::Convert)));
    }
    let to = parsed.to.ok_or_else(|| {
        UsageError::message("missing required `--to <qasm2|qasm3>` for `convert`")
    })?;
    let input = take_single_input(parsed.inputs, "convert")?;
    Ok(Command::Convert(ConvertArgs {
        common: parsed.common,
        to,
        allow_phase_loss: parsed.allow_phase_loss,
        output: parsed.output,
        input,
    }))
}

fn take_single_input(inputs: Vec<InputSpec>, name: &str) -> Result<InputSpec, UsageError> {
    inputs
        .into_iter()
        .next()
        .ok_or_else(|| UsageError::message(format!("missing required `<INPUT>` for `{name}`")))
}

fn parse_subcommand_args<I>(
    iter: &mut I,
    spec: SubcommandSpec,
) -> Result<ParsedSubcommand, UsageError>
where
    I: Iterator<Item = OsString>,
{
    let mut state = SubcommandState::default();
    let mut end_of_options = false;

    while let Some(raw) = iter.next() {
        if !end_of_options {
            let bytes = raw.as_encoded_bytes();
            if bytes == b"--" {
                end_of_options = true;
                continue;
            }
            if bytes.len() > 2 && bytes.starts_with(b"--") {
                parse_subcommand_long_option(&raw, iter, spec, &mut state)?;
                continue;
            }
            if bytes.len() > 1 && bytes.starts_with(b"-") {
                parse_subcommand_short_options(&raw, iter, spec, &mut state)?;
                continue;
            }
        }

        if state.help {
            return Err(UsageError::message(format!(
                "unexpected argument `{}` with `--help`",
                format_arg(&raw)
            )));
        }

        if raw.as_encoded_bytes() == b"-" {
            if state.seen_stdin {
                return Err(UsageError::message(
                    "standard input `-` cannot be specified more than once",
                ));
            }
            state.seen_stdin = true;
            state.inputs.push(InputSpec::Stdin);
        } else {
            state.inputs.push(InputSpec::File(PathBuf::from(raw)));
        }
    }

    if state.help {
        if state.seen_other_option || !state.inputs.is_empty() {
            return Err(UsageError::message(
                "option `--help` cannot be combined with other options or arguments",
            ));
        }
        return Ok(ParsedSubcommand {
            help: true,
            common: CommonArgs::default(),
            target: TargetChoice::default(),
            to: None,
            deny_warnings: false,
            normalize_check: false,
            format: OutputFormat::default(),
            output: OutputArgs::default(),
            shots: DEFAULT_SAMPLE_SHOTS,
            seed: DEFAULT_SAMPLE_SEED,
            method: SampleMethod::default(),
            precision: Precision::Double,
            threads: None,
            optimize: false,
            probabilities: false,
            pauli_terms: Vec::new(),
            inline_flag: false,
            basis: None,
            allow_phase_loss: false,
            inputs: Vec::new(),
        });
    }

    if state.inputs.is_empty() {
        let placeholder = if spec.allow_multiple_inputs {
            "<INPUT>..."
        } else {
            "<INPUT>"
        };
        return Err(UsageError::message(format!(
            "missing required `{placeholder}` for `{}`",
            spec.name
        )));
    }

    if !spec.allow_multiple_inputs && state.inputs.len() > 1 {
        let extra = match &state.inputs[1] {
            InputSpec::Stdin => "-".to_owned(),
            InputSpec::File(path) => path.to_string_lossy().into_owned(),
        };
        return Err(UsageError::message(format!(
            "unexpected extra input `{extra}`: `{}` accepts a single input",
            spec.name
        )));
    }

    let output_target = state.output.unwrap_or_default();
    if state.force && !matches!(output_target, OutputTarget::File(_)) {
        return Err(UsageError::message(
            "option `--force` requires a file path via `-o`/`--output`",
        ));
    }

    Ok(ParsedSubcommand {
        help: false,
        common: CommonArgs {
            frontend: FrontendOptions {
                lang: state.lang.unwrap_or_default(),
                preset: state.preset.unwrap_or_default(),
                qelib1: state.qelib1.unwrap_or_default(),
                include_dirs: state.include_dirs,
                assume_zeroed: state.assume_zeroed,
            },
            color: state.color.unwrap_or_default(),
            quiet: state.quiet,
        },
        target: state.target.unwrap_or_default(),
        to: state.to,
        deny_warnings: state.deny_warnings,
        normalize_check: state.normalize_check,
        format: state.format.unwrap_or_default(),
        output: OutputArgs {
            target: output_target,
            force: state.force,
        },
        shots: state.shots.unwrap_or(DEFAULT_SAMPLE_SHOTS),
        seed: state.seed.unwrap_or(DEFAULT_SAMPLE_SEED),
        method: state.method.unwrap_or_default(),
        precision: state.precision.unwrap_or(Precision::Double),
        threads: state.threads,
        optimize: state.optimize,
        probabilities: state.probabilities,
        pauli_terms: state.pauli_terms,
        inline_flag: state.inline_flag,
        basis: state.basis,
        allow_phase_loss: state.allow_phase_loss,
        inputs: state.inputs,
    })
}

fn parse_subcommand_long_option<I>(
    raw: &OsStr,
    iter: &mut I,
    spec: SubcommandSpec,
    state: &mut SubcommandState,
) -> Result<(), UsageError>
where
    I: Iterator<Item = OsString>,
{
    let (name, attached_val) = split_long_option(raw)?;

    match name.as_str() {
        "--help" => {
            reject_attached_value("--help", attached_val.as_deref())?;
            set_subcommand_help(&mut state.help, state.seen_other_option)
        }
        "--lang" => {
            mark_other_option(state.help, &mut state.seen_other_option)?;
            if state.lang.is_some() {
                return Err(UsageError::message(
                    "option `--lang` cannot be specified more than once",
                ));
            }
            let val = take_option_value("--lang", attached_val, iter)?;
            state.lang = Some(parse_lang_value(&val)?);
            Ok(())
        }
        "--target" => {
            require_supported(spec.allow_target, "--target", spec.name)?;
            mark_other_option(state.help, &mut state.seen_other_option)?;
            if state.target.is_some() {
                return Err(UsageError::message(
                    "option `--target` cannot be specified more than once",
                ));
            }
            let val = take_option_value("--target", attached_val, iter)?;
            state.target = Some(parse_target_value(&val)?);
            Ok(())
        }
        "--strict" => {
            reject_attached_value("--strict", attached_val.as_deref())?;
            mark_other_option(state.help, &mut state.seen_other_option)?;
            set_preset(&mut state.preset, CompatPreset::Strict)
        }
        "--relaxed" => {
            reject_attached_value("--relaxed", attached_val.as_deref())?;
            mark_other_option(state.help, &mut state.seen_other_option)?;
            set_preset(&mut state.preset, CompatPreset::Relaxed)
        }
        "--deny-warnings" => {
            require_supported(spec.allow_deny_warnings, "--deny-warnings", spec.name)?;
            reject_attached_value("--deny-warnings", attached_val.as_deref())?;
            mark_other_option(state.help, &mut state.seen_other_option)?;
            if state.deny_warnings {
                return Err(UsageError::message(
                    "option `--deny-warnings` cannot be specified more than once",
                ));
            }
            state.deny_warnings = true;
            Ok(())
        }
        "--quiet" => {
            reject_attached_value("--quiet", attached_val.as_deref())?;
            mark_other_option(state.help, &mut state.seen_other_option)?;
            if state.quiet {
                return Err(UsageError::message(
                    "option `--quiet` cannot be specified more than once",
                ));
            }
            state.quiet = true;
            Ok(())
        }
        "--include-dir" => {
            require_supported(spec.allow_include_and_qelib1, "--include-dir", spec.name)?;
            mark_other_option(state.help, &mut state.seen_other_option)?;
            let val = take_option_value("--include-dir", attached_val, iter)?;
            push_include_dir("--include-dir", val, &mut state.include_dirs)
        }
        "--qelib1" => {
            require_supported(spec.allow_include_and_qelib1, "--qelib1", spec.name)?;
            mark_other_option(state.help, &mut state.seen_other_option)?;
            if state.qelib1.is_some() {
                return Err(UsageError::message(
                    "option `--qelib1` cannot be specified more than once",
                ));
            }
            let val = take_option_value("--qelib1", attached_val, iter)?;
            state.qelib1 = Some(parse_qelib1_value(&val)?);
            Ok(())
        }
        "--format" => {
            require_supported(spec.allow_format, "--format", spec.name)?;
            mark_other_option(state.help, &mut state.seen_other_option)?;
            if state.format.is_some() {
                return Err(UsageError::message(
                    "option `--format` cannot be specified more than once",
                ));
            }
            let val = take_option_value("--format", attached_val, iter)?;
            state.format = Some(parse_format_value(&val)?);
            Ok(())
        }
        "--inline" => {
            require_supported(spec.allow_stats_inline, "--inline", spec.name)?;
            reject_attached_value("--inline", attached_val.as_deref())?;
            mark_other_option(state.help, &mut state.seen_other_option)?;
            if state.basis.is_some() {
                return Err(UsageError::message(
                    "options `--inline` and `--basis` cannot be used together",
                ));
            }
            if state.inline_flag {
                return Err(UsageError::message(
                    "option `--inline` cannot be specified more than once",
                ));
            }
            state.inline_flag = true;
            Ok(())
        }
        "--inline-only" => {
            require_supported(spec.allow_decompose_inline_only, "--inline-only", spec.name)?;
            reject_attached_value("--inline-only", attached_val.as_deref())?;
            mark_other_option(state.help, &mut state.seen_other_option)?;
            if state.basis.is_some() {
                return Err(UsageError::message(
                    "options `--inline-only` and `--basis` cannot be used together",
                ));
            }
            if state.inline_only_flag {
                return Err(UsageError::message(
                    "option `--inline-only` cannot be specified more than once",
                ));
            }
            state.inline_only_flag = true;
            Ok(())
        }
        "--basis" => {
            require_supported(spec.allow_basis, "--basis", spec.name)?;
            mark_other_option(state.help, &mut state.seen_other_option)?;
            if state.inline_flag {
                return Err(UsageError::message(
                    "options `--inline` and `--basis` cannot be used together",
                ));
            }
            if state.inline_only_flag {
                return Err(UsageError::message(
                    "options `--inline-only` and `--basis` cannot be used together",
                ));
            }
            if state.basis.is_some() {
                return Err(UsageError::message(
                    "option `--basis` cannot be specified more than once",
                ));
            }
            let val = take_option_value("--basis", attached_val, iter)?;
            state.basis = Some(parse_basis_value(&val)?);
            Ok(())
        }
        "--allow-phase-loss" => {
            require_supported(spec.allow_phase_loss, "--allow-phase-loss", spec.name)?;
            reject_attached_value("--allow-phase-loss", attached_val.as_deref())?;
            mark_other_option(state.help, &mut state.seen_other_option)?;
            if state.allow_phase_loss {
                return Err(UsageError::message(
                    "option `--allow-phase-loss` cannot be specified more than once",
                ));
            }
            state.allow_phase_loss = true;
            Ok(())
        }
        "--color" => {
            mark_other_option(state.help, &mut state.seen_other_option)?;
            if state.color.is_some() {
                return Err(UsageError::message(
                    "option `--color` cannot be specified more than once",
                ));
            }
            let val = take_option_value("--color", attached_val, iter)?;
            state.color = Some(parse_color_value(&val)?);
            Ok(())
        }
        "--output" => {
            require_supported(spec.allow_output_file, "--output", spec.name)?;
            mark_other_option(state.help, &mut state.seen_other_option)?;
            let val = take_option_value("--output", attached_val, iter)?;
            set_output("--output", val, &mut state.output)
        }
        "--force" => {
            require_supported(spec.allow_output_file, "--force", spec.name)?;
            reject_attached_value("--force", attached_val.as_deref())?;
            mark_other_option(state.help, &mut state.seen_other_option)?;
            set_force(&mut state.force)
        }
        "--shots" => {
            require_supported(spec.allow_sample_options, "--shots", spec.name)?;
            mark_other_option(state.help, &mut state.seen_other_option)?;
            let val = take_option_value("--shots", attached_val, iter)?;
            set_shots(&val, &mut state.shots)
        }
        "--seed" => {
            require_supported(spec.allow_sample_options, "--seed", spec.name)?;
            mark_other_option(state.help, &mut state.seen_other_option)?;
            if state.seed.is_some() {
                return Err(UsageError::message(
                    "option `--seed` cannot be specified more than once",
                ));
            }
            let val = take_option_value("--seed", attached_val, iter)?;
            state.seed = Some(parse_seed_value(&val)?);
            Ok(())
        }
        "--method" => {
            require_supported(spec.allow_sample_options, "--method", spec.name)?;
            mark_other_option(state.help, &mut state.seen_other_option)?;
            if state.method.is_some() {
                return Err(UsageError::message(
                    "option `--method` cannot be specified more than once",
                ));
            }
            let val = take_option_value("--method", attached_val, iter)?;
            state.method = Some(parse_method_value(&val)?);
            Ok(())
        }
        "--precision" => {
            require_supported(spec.allow_sim_tuning, "--precision", spec.name)?;
            mark_other_option(state.help, &mut state.seen_other_option)?;
            if state.precision.is_some() {
                return Err(UsageError::message(
                    "option `--precision` cannot be specified more than once",
                ));
            }
            let val = take_option_value("--precision", attached_val, iter)?;
            state.precision = Some(parse_precision_value(&val)?);
            Ok(())
        }
        "--threads" => {
            require_supported(spec.allow_sim_tuning, "--threads", spec.name)?;
            mark_other_option(state.help, &mut state.seen_other_option)?;
            if state.threads.is_some() {
                return Err(UsageError::message(
                    "option `--threads` cannot be specified more than once",
                ));
            }
            let val = take_option_value("--threads", attached_val, iter)?;
            state.threads = Some(parse_threads_value(&val)?);
            Ok(())
        }
        "--optimize" => {
            require_supported(spec.allow_sim_tuning, "--optimize", spec.name)?;
            reject_attached_value("--optimize", attached_val.as_deref())?;
            mark_other_option(state.help, &mut state.seen_other_option)?;
            if state.optimize {
                return Err(UsageError::message(
                    "option `--optimize` cannot be specified more than once",
                ));
            }
            state.optimize = true;
            Ok(())
        }
        "--probabilities" => {
            require_supported(spec.allow_probabilities, "--probabilities", spec.name)?;
            reject_attached_value("--probabilities", attached_val.as_deref())?;
            mark_other_option(state.help, &mut state.seen_other_option)?;
            if state.probabilities {
                return Err(UsageError::message(
                    "option `--probabilities` cannot be specified more than once",
                ));
            }
            state.probabilities = true;
            Ok(())
        }
        "--pauli" => {
            require_supported(spec.allow_pauli, "--pauli", spec.name)?;
            mark_other_option(state.help, &mut state.seen_other_option)?;
            let val = take_option_value("--pauli", attached_val, iter)?;
            let term = parse_pauli_value(&val)?;
            state.pauli_terms.push(term);
            Ok(())
        }
        "--assume-zeroed" => {
            require_supported(spec.allow_assume_zeroed, "--assume-zeroed", spec.name)?;
            reject_attached_value("--assume-zeroed", attached_val.as_deref())?;
            mark_other_option(state.help, &mut state.seen_other_option)?;
            if state.assume_zeroed {
                return Err(UsageError::message(
                    "option `--assume-zeroed` cannot be specified more than once",
                ));
            }
            state.assume_zeroed = true;
            Ok(())
        }
        "--check" => {
            require_supported(spec.allow_normalize_check, "--check", spec.name)?;
            reject_attached_value("--check", attached_val.as_deref())?;
            mark_other_option(state.help, &mut state.seen_other_option)?;
            if state.normalize_check {
                return Err(UsageError::message(
                    "option `--check` cannot be specified more than once",
                ));
            }
            state.normalize_check = true;
            Ok(())
        }
        "--to" => {
            require_supported(spec.allow_to, "--to", spec.name)?;
            mark_other_option(state.help, &mut state.seen_other_option)?;
            if state.to.is_some() {
                return Err(UsageError::message(
                    "option `--to` cannot be specified more than once",
                ));
            }
            let val = take_option_value("--to", attached_val, iter)?;
            state.to = Some(parse_to_value(&val)?);
            Ok(())
        }
        other => Err(UsageError::message(format!("unknown option `{other}`"))),
    }
}

#[cfg(unix)]
fn parse_subcommand_short_options<I>(
    raw: &OsStr,
    iter: &mut I,
    spec: SubcommandSpec,
    state: &mut SubcommandState,
) -> Result<(), UsageError>
where
    I: Iterator<Item = OsString>,
{
    use std::os::unix::ffi::{OsStrExt, OsStringExt};

    let bytes = raw.as_bytes();
    let mut idx = 1;
    while idx < bytes.len() {
        let b = bytes[idx];
        match b {
            b'h' => {
                set_subcommand_help(&mut state.help, state.seen_other_option)?;
                idx += 1;
            }
            b'f' => {
                require_supported(spec.allow_output_file, "-f", spec.name)?;
                mark_other_option(state.help, &mut state.seen_other_option)?;
                set_force(&mut state.force)?;
                idx += 1;
            }
            b'I' => {
                require_supported(spec.allow_include_and_qelib1, "-I", spec.name)?;
                mark_other_option(state.help, &mut state.seen_other_option)?;
                let attached =
                    (idx + 1 < bytes.len()).then(|| OsString::from_vec(bytes[idx + 1..].to_vec()));
                let val = take_option_value("-I", attached, iter)?;
                return push_include_dir("-I", val, &mut state.include_dirs);
            }
            b'o' => {
                require_supported(spec.allow_output_file, "-o", spec.name)?;
                mark_other_option(state.help, &mut state.seen_other_option)?;
                let attached =
                    (idx + 1 < bytes.len()).then(|| OsString::from_vec(bytes[idx + 1..].to_vec()));
                let val = take_option_value("-o", attached, iter)?;
                return set_output("-o", val, &mut state.output);
            }
            b's' => {
                require_supported(spec.allow_sample_options, "-s", spec.name)?;
                mark_other_option(state.help, &mut state.seen_other_option)?;
                let attached =
                    (idx + 1 < bytes.len()).then(|| OsString::from_vec(bytes[idx + 1..].to_vec()));
                let val = take_option_value("-s", attached, iter)?;
                return set_shots(&val, &mut state.shots);
            }
            _ => {
                if let Ok(rest) = std::str::from_utf8(&bytes[idx..])
                    && let Some(ch) = rest.chars().next()
                {
                    return Err(UsageError::message(format!("unknown option `-{ch}`")));
                }
                return Err(UsageError::message(format!(
                    "unknown option `{}`",
                    format_arg(raw)
                )));
            }
        }
    }
    Ok(())
}

#[cfg(not(unix))]
fn parse_subcommand_short_options<I>(
    raw: &OsStr,
    iter: &mut I,
    spec: SubcommandSpec,
    state: &mut SubcommandState,
) -> Result<(), UsageError>
where
    I: Iterator<Item = OsString>,
{
    let Some(text) = raw.to_str() else {
        return Err(UsageError::message(format!(
            "unknown option `{}`",
            format_arg(raw)
        )));
    };

    let mut chars = text[1..].chars();
    while let Some(ch) = chars.next() {
        match ch {
            'h' => set_subcommand_help(&mut state.help, state.seen_other_option)?,
            'f' => {
                require_supported(spec.allow_output_file, "-f", spec.name)?;
                mark_other_option(state.help, &mut state.seen_other_option)?;
                set_force(&mut state.force)?;
            }
            'I' => {
                require_supported(spec.allow_include_and_qelib1, "-I", spec.name)?;
                mark_other_option(state.help, &mut state.seen_other_option)?;
                let rest = chars.as_str();
                let attached = (!rest.is_empty()).then(|| OsString::from(rest));
                let val = take_option_value("-I", attached, iter)?;
                return push_include_dir("-I", val, &mut state.include_dirs);
            }
            'o' => {
                require_supported(spec.allow_output_file, "-o", spec.name)?;
                mark_other_option(state.help, &mut state.seen_other_option)?;
                let rest = chars.as_str();
                let attached = (!rest.is_empty()).then(|| OsString::from(rest));
                let val = take_option_value("-o", attached, iter)?;
                return set_output("-o", val, &mut state.output);
            }
            's' => {
                require_supported(spec.allow_sample_options, "-s", spec.name)?;
                mark_other_option(state.help, &mut state.seen_other_option)?;
                let rest = chars.as_str();
                let attached = (!rest.is_empty()).then(|| OsString::from(rest));
                let val = take_option_value("-s", attached, iter)?;
                return set_shots(&val, &mut state.shots);
            }
            other => {
                return Err(UsageError::message(format!("unknown option `-{other}`")));
            }
        }
    }
    Ok(())
}

fn require_supported(allowed: bool, opt: &str, cmd: &str) -> Result<(), UsageError> {
    if !allowed {
        return Err(UsageError::message(format!(
            "option `{opt}` is not supported by `{cmd}`"
        )));
    }
    Ok(())
}

fn set_subcommand_help(help: &mut bool, seen_other_option: bool) -> Result<(), UsageError> {
    if *help {
        return Err(UsageError::message(
            "option `--help` cannot be specified more than once",
        ));
    }
    if seen_other_option {
        return Err(UsageError::message(
            "option `--help` cannot be combined with other options or arguments",
        ));
    }
    *help = true;
    Ok(())
}

fn mark_other_option(help: bool, seen_other_option: &mut bool) -> Result<(), UsageError> {
    if help {
        return Err(UsageError::message(
            "option `--help` cannot be combined with other options or arguments",
        ));
    }
    *seen_other_option = true;
    Ok(())
}

fn set_preset(slot: &mut Option<CompatPreset>, next: CompatPreset) -> Result<(), UsageError> {
    match (*slot, next) {
        (None, chosen) => {
            *slot = Some(chosen);
            Ok(())
        }
        (Some(CompatPreset::Strict), CompatPreset::Strict) => Err(UsageError::message(
            "option `--strict` cannot be specified more than once",
        )),
        (Some(CompatPreset::Relaxed), CompatPreset::Relaxed) => Err(UsageError::message(
            "option `--relaxed` cannot be specified more than once",
        )),
        (Some(_), _) => Err(UsageError::message(
            "options `--strict` and `--relaxed` cannot be used together",
        )),
    }
}

fn set_force(force: &mut bool) -> Result<(), UsageError> {
    if *force {
        return Err(UsageError::message(
            "option `--force` cannot be specified more than once",
        ));
    }
    *force = true;
    Ok(())
}

fn set_output(opt: &str, val: OsString, slot: &mut Option<OutputTarget>) -> Result<(), UsageError> {
    if slot.is_some() {
        return Err(UsageError::message(
            "option `--output` cannot be specified more than once",
        ));
    }
    if val.is_empty() {
        return Err(UsageError::message(format!(
            "option `{opt}` requires a non-empty output path"
        )));
    }
    if val.as_encoded_bytes() == b"-" {
        *slot = Some(OutputTarget::Stdout);
    } else {
        *slot = Some(OutputTarget::File(PathBuf::from(val)));
    }
    Ok(())
}

fn set_shots(val: &OsStr, slot: &mut Option<u64>) -> Result<(), UsageError> {
    if slot.is_some() {
        return Err(UsageError::message(
            "option `--shots` cannot be specified more than once",
        ));
    }
    let parsed = parse_shots_value(val)?;
    *slot = Some(parsed);
    Ok(())
}

fn parse_shots_value(val: &OsStr) -> Result<u64, UsageError> {
    let Some(text) = val.to_str() else {
        return Err(UsageError::message(format!(
            "invalid value `{}` for `--shots`: expected a positive decimal integer",
            format_arg(val)
        )));
    };
    if text.is_empty() || !text.bytes().all(|b| b.is_ascii_digit()) {
        return Err(UsageError::message(format!(
            "invalid value `{text}` for `--shots`: expected a positive decimal integer"
        )));
    }
    let n = text.parse::<u64>().map_err(|_| {
        UsageError::message(format!(
            "invalid value `{text}` for `--shots`: integer overflow"
        ))
    })?;
    if n == 0 {
        return Err(UsageError::message(
            "invalid value `0` for `--shots`: must be a positive integer",
        ));
    }
    Ok(n)
}

fn parse_seed_value(val: &OsStr) -> Result<u64, UsageError> {
    let Some(text) = val.to_str() else {
        return Err(UsageError::message(format!(
            "invalid value `{}` for `--seed`: expected an unsigned decimal integer",
            format_arg(val)
        )));
    };
    if text.is_empty() || !text.bytes().all(|b| b.is_ascii_digit()) {
        return Err(UsageError::message(format!(
            "invalid value `{text}` for `--seed`: expected an unsigned decimal integer"
        )));
    }
    text.parse::<u64>().map_err(|_| {
        UsageError::message(format!(
            "invalid value `{text}` for `--seed`: integer overflow"
        ))
    })
}

fn parse_method_value(val: &OsStr) -> Result<SampleMethod, UsageError> {
    match val.to_str() {
        Some("auto") => Ok(SampleMethod::Auto),
        Some("statevector") => Ok(SampleMethod::Statevector),
        Some("stabilizer") => Ok(SampleMethod::Stabilizer),
        _ => Err(UsageError::message(format!(
            "invalid value `{}` for `--method`: expected `auto`, `statevector`, or `stabilizer`",
            format_arg(val)
        ))),
    }
}

fn parse_precision_value(val: &OsStr) -> Result<Precision, UsageError> {
    match val.to_str() {
        Some("double") => Ok(Precision::Double),
        Some("single") => Ok(Precision::Single),
        _ => Err(UsageError::message(format!(
            "invalid value `{}` for `--precision`: expected `double` or `single`",
            format_arg(val)
        ))),
    }
}

fn parse_threads_value(val: &OsStr) -> Result<usize, UsageError> {
    let Some(text) = val.to_str() else {
        return Err(UsageError::message(format!(
            "invalid value `{}` for `--threads`: expected positive integer",
            format_arg(val)
        )));
    };
    match text.parse::<usize>() {
        Ok(n) if n > 0 => Ok(n),
        _ => Err(UsageError::message(format!(
            "invalid value `{text}` for `--threads`: expected positive integer"
        ))),
    }
}

fn parse_pauli_value(val: &OsStr) -> Result<PauliTerm, UsageError> {
    let Some(text) = val.to_str() else {
        return Err(UsageError::message(format!(
            "invalid value `{}` for `--pauli`: expected valid UTF-8 Pauli term",
            format_arg(val)
        )));
    };
    PauliTerm::parse(text)
        .map_err(|err| UsageError::message(format!("invalid value `{text}` for `--pauli`: {err}")))
}

fn parse_to_value(val: &OsStr) -> Result<ResolvedLanguage, UsageError> {
    match val.to_str() {
        Some("qasm2") => Ok(ResolvedLanguage::Qasm2),
        Some("qasm3") => Ok(ResolvedLanguage::Qasm3),
        _ => Err(UsageError::message(format!(
            "invalid value `{}` for `--to`: expected `qasm2` or `qasm3`",
            format_arg(val)
        ))),
    }
}

fn parse_lang_value(val: &OsStr) -> Result<LanguageChoice, UsageError> {
    match val.to_str() {
        Some("auto") => Ok(LanguageChoice::Auto),
        Some("qasm2") => Ok(LanguageChoice::Qasm2),
        Some("qasm3") => Ok(LanguageChoice::Qasm3),
        _ => Err(UsageError::message(format!(
            "invalid value `{}` for `--lang`: expected `auto`, `qasm2`, or `qasm3`",
            format_arg(val)
        ))),
    }
}

fn parse_target_value(val: &OsStr) -> Result<TargetChoice, UsageError> {
    match val.to_str() {
        Some("auto") => Ok(TargetChoice::Auto),
        Some("qasm2") => Ok(TargetChoice::Qasm2),
        Some("qasm3") => Ok(TargetChoice::Qasm3),
        _ => Err(UsageError::message(format!(
            "invalid value `{}` for `--target`: expected `auto`, `qasm2`, or `qasm3`",
            format_arg(val)
        ))),
    }
}

fn reject_attached_value(opt: &str, val: Option<&OsStr>) -> Result<(), UsageError> {
    if val.is_some() {
        return Err(UsageError::message(format!(
            "option `{opt}` does not take a value"
        )));
    }
    Ok(())
}

fn take_option_value<I>(
    opt: &str,
    attached: Option<OsString>,
    iter: &mut I,
) -> Result<OsString, UsageError>
where
    I: Iterator<Item = OsString>,
{
    if let Some(val) = attached {
        return Ok(val);
    }
    iter.next()
        .ok_or_else(|| UsageError::message(format!("option `{opt}` requires a value")))
}

fn push_include_dir(
    opt: &str,
    val: OsString,
    include_dirs: &mut Vec<PathBuf>,
) -> Result<(), UsageError> {
    if val.is_empty() {
        return Err(UsageError::message(format!(
            "option `{opt}` requires a non-empty directory path"
        )));
    }
    include_dirs.push(PathBuf::from(val));
    Ok(())
}

fn parse_qelib1_value(val: &OsStr) -> Result<Qelib1Choice, UsageError> {
    match val.to_str() {
        Some("spec") => Ok(Qelib1Choice::Spec),
        Some("qiskit") => Ok(Qelib1Choice::Qiskit),
        Some("none") => Ok(Qelib1Choice::None),
        _ => Err(UsageError::message(format!(
            "invalid value `{}` for `--qelib1`: expected `spec`, `qiskit`, or `none`",
            format_arg(val)
        ))),
    }
}

fn parse_format_value(val: &OsStr) -> Result<OutputFormat, UsageError> {
    match val.to_str() {
        Some("text") => Ok(OutputFormat::Text),
        Some("json") => Ok(OutputFormat::Json),
        _ => Err(UsageError::message(format!(
            "invalid value `{}` for `--format`: expected `text` or `json`",
            format_arg(val)
        ))),
    }
}

fn parse_basis_value(val: &OsStr) -> Result<BasisChoice, UsageError> {
    match val.to_str() {
        Some("u,cx") => Ok(BasisChoice::UCx),
        _ => Err(UsageError::message(format!(
            "invalid value `{}` for `--basis`: expected `u,cx`",
            format_arg(val)
        ))),
    }
}

fn parse_color_value(val: &OsStr) -> Result<ColorMode, UsageError> {
    match val.to_str() {
        Some("auto") => Ok(ColorMode::Auto),
        Some("always") => Ok(ColorMode::Always),
        Some("never") => Ok(ColorMode::Never),
        _ => Err(UsageError::message(format!(
            "invalid value `{}` for `--color`: expected `auto`, `always`, or `never`",
            format_arg(val)
        ))),
    }
}

#[cfg(unix)]
fn split_long_option(raw: &OsStr) -> Result<(String, Option<OsString>), UsageError> {
    use std::os::unix::ffi::{OsStrExt, OsStringExt};

    let bytes = raw.as_bytes();
    if let Some(eq_idx) = bytes.iter().position(|&b| b == b'=') {
        let name = String::from_utf8_lossy(&bytes[..eq_idx]).into_owned();
        let val = OsString::from_vec(bytes[eq_idx + 1..].to_vec());
        Ok((name, Some(val)))
    } else {
        Ok((String::from_utf8_lossy(bytes).into_owned(), None))
    }
}

#[cfg(not(unix))]
fn split_long_option(raw: &OsStr) -> Result<(String, Option<OsString>), UsageError> {
    if let Some(text) = raw.to_str() {
        if let Some((head, tail)) = text.split_once('=') {
            return Ok((head.to_owned(), Some(OsString::from(tail))));
        }
        return Ok((text.to_owned(), None));
    }
    let lossy = raw.to_string_lossy();
    if let Some((head, _)) = lossy.split_once('=') {
        return Err(UsageError::message(format!(
            "value for `{head}` cannot be represented losslessly as UTF-8"
        )));
    }
    Ok((lossy.into_owned(), None))
}

fn format_arg(arg: &OsStr) -> String {
    arg.to_string_lossy().into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(args: &[&str]) -> Result<Command, UsageError> {
        parse_args(args.iter().map(OsString::from))
    }

    #[test]
    fn parses_top_level_help_version_and_subcommand_help() {
        assert_eq!(parse(&["-h"]), Ok(Command::Help(None)));
        assert_eq!(parse(&["--help"]), Ok(Command::Help(None)));
        assert_eq!(parse(&["-h", "--"]), Ok(Command::Help(None)));
        assert_eq!(parse(&["-V"]), Ok(Command::Version));
        assert_eq!(parse(&["--version"]), Ok(Command::Version));
        assert_eq!(parse(&["-V", "--"]), Ok(Command::Version));
        for (cmd, topic) in [
            ("check", HelpTopic::Check),
            ("stats", HelpTopic::Stats),
            ("sample", HelpTopic::Sample),
            ("normalize", HelpTopic::Normalize),
            ("expand", HelpTopic::Expand),
            ("decompose", HelpTopic::Decompose),
        ] {
            assert_eq!(parse(&[cmd, "-h"]), Ok(Command::Help(Some(topic))));
            assert_eq!(parse(&[cmd, "--help"]), Ok(Command::Help(Some(topic))));
        }
    }

    #[test]
    fn parses_all_implemented_subcommands_and_options() {
        assert_eq!(
            parse(&[
                "check",
                "--strict",
                "--deny-warnings",
                "--format",
                "json",
                "--quiet",
                "--qelib1",
                "qiskit",
                "--color=never",
                "-I",
                "dir_a",
                "-Idir_b",
                "--include-dir=dir_c",
                "a.qasm",
                "-",
                "--",
                "-weird.qasm",
            ]),
            Ok(Command::Check(CheckArgs {
                common: CommonArgs {
                    frontend: FrontendOptions {
                        lang: LanguageChoice::Auto,
                        preset: CompatPreset::Strict,
                        qelib1: Qelib1Choice::Qiskit,
                        include_dirs: vec![
                            PathBuf::from("dir_a"),
                            PathBuf::from("dir_b"),
                            PathBuf::from("dir_c"),
                        ],
                        assume_zeroed: false,
                    },
                    color: ColorMode::Never,
                    quiet: true,
                },
                deny_warnings: true,
                format: OutputFormat::Json,
                inputs: vec![
                    InputSpec::File(PathBuf::from("a.qasm")),
                    InputSpec::Stdin,
                    InputSpec::File(PathBuf::from("-weird.qasm")),
                ],
            }))
        );

        assert_eq!(
            parse(&[
                "stats",
                "--relaxed",
                "--qelib1=none",
                "--color",
                "always",
                "-fo",
                "out.txt",
                "-"
            ]),
            Ok(Command::Stats(StatsArgs {
                common: CommonArgs {
                    frontend: FrontendOptions {
                        lang: LanguageChoice::Auto,
                        preset: CompatPreset::Relaxed,
                        qelib1: Qelib1Choice::None,
                        include_dirs: Vec::new(),
                        assume_zeroed: false,
                    },
                    color: ColorMode::Always,
                    quiet: false,
                },
                mode: StatsMode::Calls,
                format: OutputFormat::Text,
                output: OutputArgs {
                    target: OutputTarget::File(PathBuf::from("out.txt")),
                    force: true,
                },
                input: InputSpec::Stdin,
            }))
        );

        assert_eq!(
            parse(&["stats", "--inline", "--format=json", "bell.qasm"]),
            Ok(Command::Stats(StatsArgs {
                common: CommonArgs::default(),
                mode: StatsMode::Inline,
                format: OutputFormat::Json,
                output: OutputArgs::default(),
                input: InputSpec::File(PathBuf::from("bell.qasm")),
            }))
        );

        assert_eq!(
            parse(&["stats", "--basis", "u,cx", "bell.qasm"]),
            Ok(Command::Stats(StatsArgs {
                common: CommonArgs::default(),
                mode: StatsMode::UCx,
                format: OutputFormat::Text,
                output: OutputArgs::default(),
                input: InputSpec::File(PathBuf::from("bell.qasm")),
            }))
        );

        assert_eq!(
            parse(&["sample", "bell.qasm"]),
            Ok(Command::Sample(SampleArgs {
                common: CommonArgs::default(),
                format: OutputFormat::Text,
                output: OutputArgs::default(),
                shots: DEFAULT_SAMPLE_SHOTS,
                seed: DEFAULT_SAMPLE_SEED,
                method: SampleMethod::Statevector,
                precision: Precision::Double,
                threads: None,
                optimize: false,
                input: InputSpec::File(PathBuf::from("bell.qasm")),
            }))
        );

        assert_eq!(
            parse(&[
                "sample",
                "-s4096",
                "--seed",
                "18446744073709551615",
                "--method=stabilizer",
                "--format",
                "json",
                "--strict",
                "-o",
                "-",
                "bell.qasm",
            ]),
            Ok(Command::Sample(SampleArgs {
                common: CommonArgs {
                    frontend: FrontendOptions {
                        preset: CompatPreset::Strict,
                        ..FrontendOptions::default()
                    },
                    color: ColorMode::Auto,
                    quiet: false,
                },
                format: OutputFormat::Json,
                output: OutputArgs {
                    target: OutputTarget::Stdout,
                    force: false,
                },
                shots: 4096,
                seed: u64::MAX,
                method: SampleMethod::Stabilizer,
                precision: Precision::Double,
                threads: None,
                optimize: false,
                input: InputSpec::File(PathBuf::from("bell.qasm")),
            }))
        );

        assert_eq!(
            parse(&[
                "normalize",
                "--strict",
                "--quiet",
                "--color=never",
                "-oout.qasm",
                "--force",
                "in.qasm",
            ]),
            Ok(Command::Normalize(NormalizeArgs {
                lang: LanguageChoice::Auto,
                preset: CompatPreset::Strict,
                color: ColorMode::Never,
                quiet: true,
                check: false,
                output: OutputArgs {
                    target: OutputTarget::File(PathBuf::from("out.qasm")),
                    force: true,
                },
                input: InputSpec::File(PathBuf::from("in.qasm")),
            }))
        );

        assert_eq!(
            parse(&[
                "expand",
                "-I",
                "gates",
                "--qelib1",
                "qiskit",
                "--output=flat.qasm",
                "in.qasm",
            ]),
            Ok(Command::Expand(ExpandArgs {
                common: CommonArgs {
                    frontend: FrontendOptions {
                        lang: LanguageChoice::Auto,
                        preset: CompatPreset::Relaxed,
                        qelib1: Qelib1Choice::Qiskit,
                        include_dirs: vec![PathBuf::from("gates")],
                        assume_zeroed: false,
                    },
                    color: ColorMode::Auto,
                    quiet: false,
                },
                output: OutputArgs {
                    target: OutputTarget::File(PathBuf::from("flat.qasm")),
                    force: false,
                },
                input: InputSpec::File(PathBuf::from("in.qasm")),
            }))
        );

        assert_eq!(
            parse(&["decompose", "in.qasm"]),
            Ok(Command::Decompose(DecomposeArgs {
                common: CommonArgs::default(),
                mode: InlineMode::InlineOnly,
                target: TargetChoice::Auto,
                allow_phase_loss: false,
                output: OutputArgs::default(),
                input: InputSpec::File(PathBuf::from("in.qasm")),
            }))
        );

        assert_eq!(
            parse(&[
                "decompose",
                "--inline-only",
                "--allow-phase-loss",
                "--strict",
                "-",
            ]),
            Ok(Command::Decompose(DecomposeArgs {
                common: CommonArgs {
                    frontend: FrontendOptions {
                        preset: CompatPreset::Strict,
                        ..FrontendOptions::default()
                    },
                    color: ColorMode::Auto,
                    quiet: false,
                },
                mode: InlineMode::InlineOnly,
                target: TargetChoice::Auto,
                allow_phase_loss: true,
                output: OutputArgs::default(),
                input: InputSpec::Stdin,
            }))
        );

        assert_eq!(
            parse(&[
                "decompose",
                "--basis=u,cx",
                "-o",
                "basis.qasm",
                "-f",
                "in.qasm",
            ]),
            Ok(Command::Decompose(DecomposeArgs {
                common: CommonArgs::default(),
                mode: InlineMode::Basis(BasisChoice::UCx),
                target: TargetChoice::Auto,
                allow_phase_loss: false,
                output: OutputArgs {
                    target: OutputTarget::File(PathBuf::from("basis.qasm")),
                    force: true,
                },
                input: InputSpec::File(PathBuf::from("in.qasm")),
            }))
        );

        assert_eq!(
            parse(&["decompose", "--lang=qasm2", "--target", "qasm3", "in.qasm"]),
            Ok(Command::Decompose(DecomposeArgs {
                common: CommonArgs {
                    frontend: FrontendOptions {
                        lang: LanguageChoice::Qasm2,
                        ..FrontendOptions::default()
                    },
                    ..CommonArgs::default()
                },
                mode: InlineMode::InlineOnly,
                target: TargetChoice::Qasm3,
                allow_phase_loss: false,
                output: OutputArgs::default(),
                input: InputSpec::File(PathBuf::from("in.qasm")),
            }))
        );
    }

    #[test]
    fn rejects_missing_command_and_missing_or_excess_inputs() {
        assert_eq!(parse(&[]), Err(UsageError::MissingCommand));
        assert_eq!(parse(&["--"]), Err(UsageError::MissingCommand));
        assert!(
            parse(&["check"])
                .unwrap_err()
                .to_string()
                .contains("missing required `<INPUT>...`")
        );
        for cmd in ["stats", "sample", "normalize", "expand", "decompose"] {
            assert!(
                parse(&[cmd])
                    .unwrap_err()
                    .to_string()
                    .contains("missing required `<INPUT>`"),
                "{cmd}"
            );
            assert!(
                parse(&[cmd, "a.qasm", "b.qasm"])
                    .unwrap_err()
                    .to_string()
                    .contains("accepts a single input"),
                "{cmd}"
            );
        }
        assert!(
            parse(&["check", "-", "-"])
                .unwrap_err()
                .to_string()
                .contains("cannot be specified more than once")
        );
    }

    #[test]
    fn rejects_conflicts_duplicates_force_without_file_and_inapplicable_options() {
        for conflict in [
            &["-h", "-V"][..],
            &["-V", "-h"][..],
            &["--help", "--version"][..],
            &["--version", "--help"][..],
            &["-hV"][..],
            &["-Vh"][..],
            &["check", "--strict", "--relaxed", "a.qasm"][..],
            &["stats", "--relaxed", "--strict", "a.qasm"][..],
            &["stats", "--inline", "--basis", "u,cx", "a.qasm"][..],
            &["stats", "--basis", "u,cx", "--inline", "a.qasm"][..],
            &["sample", "--strict", "--relaxed", "a.qasm"][..],
            &["normalize", "--strict", "--relaxed", "a.qasm"][..],
            &["expand", "--strict", "--relaxed", "a.qasm"][..],
            &["decompose", "--strict", "--relaxed", "a.qasm"][..],
            &["decompose", "--inline-only", "--basis", "u,cx", "a.qasm"][..],
            &["decompose", "--basis", "u,cx", "--inline-only", "a.qasm"][..],
        ] {
            let err = parse(conflict).unwrap_err();
            assert!(
                err.to_string().contains("cannot be used together"),
                "unexpected error for {conflict:?}: {err}"
            );
        }

        for dup in [
            &["-h", "-h"][..],
            &["-h", "--help"][..],
            &["-hh"][..],
            &["-V", "-V"][..],
            &["--version", "-V"][..],
            &["-VV"][..],
            &["check", "-h", "-h"][..],
            &["check", "--strict", "--strict", "a.qasm"][..],
            &["check", "--relaxed", "--relaxed", "a.qasm"][..],
            &["check", "--deny-warnings", "--deny-warnings", "a.qasm"][..],
            &["check", "--format", "text", "--format", "json", "a.qasm"][..],
            &["check", "--quiet", "--quiet", "a.qasm"][..],
            &["check", "--qelib1", "spec", "--qelib1", "none", "a.qasm"][..],
            &["check", "--color", "auto", "--color", "never", "a.qasm"][..],
            &["stats", "--inline", "--inline", "a.qasm"][..],
            &["stats", "--basis", "u,cx", "--basis", "u,cx", "a.qasm"][..],
            &["stats", "--format=json", "--format=text", "a.qasm"][..],
            &["stats", "-o", "a", "-o", "b", "in.qasm"][..],
            &["stats", "-o", "-", "--output", "b", "in.qasm"][..],
            &["stats", "-ff", "-o", "a", "in.qasm"][..],
            &["sample", "-s", "10", "--shots", "20", "in.qasm"][..],
            &["sample", "--seed", "1", "--seed", "2", "in.qasm"][..],
            &["sample", "--format", "json", "--format", "json", "in.qasm"][..],
            &[
                "sample",
                "--method",
                "statevector",
                "--method",
                "stabilizer",
                "in.qasm",
            ][..],
            &["decompose", "--inline-only", "--inline-only", "in.qasm"][..],
            &["decompose", "--basis", "u,cx", "--basis=u,cx", "in.qasm"][..],
            &[
                "decompose",
                "--allow-phase-loss",
                "--allow-phase-loss",
                "in.qasm",
            ][..],
        ] {
            let err = parse(dup).unwrap_err();
            assert!(
                err.to_string().contains("more than once"),
                "unexpected error for {dup:?}: {err}"
            );
        }

        // `--force` requires a file path via `-o` / `--output` (stdout and `-o -` rejected).
        for bad_force in [
            &["stats", "-f", "a.qasm"][..],
            &["stats", "--force", "-o", "-", "a.qasm"][..],
            &["sample", "-f", "a.qasm"][..],
            &["normalize", "-f", "-o", "-", "a.qasm"][..],
            &["expand", "--force", "a.qasm"][..],
            &["decompose", "--force", "a.qasm"][..],
            &["decompose", "-f", "-o", "-", "a.qasm"][..],
        ] {
            let err = parse(bad_force).unwrap_err();
            assert!(
                err.to_string().contains("requires a file path"),
                "unexpected error for {bad_force:?}: {err}"
            );
        }

        // Inapplicable options are rejected per command before reading inputs.
        for (args, expected) in [
            (
                &["stats", "--deny-warnings", "a.qasm"][..],
                "not supported by `stats`",
            ),
            (
                &["stats", "--inline-only", "a.qasm"][..],
                "not supported by `stats`",
            ),
            (
                &["stats", "--allow-phase-loss", "a.qasm"][..],
                "not supported by `stats`",
            ),
            (
                &["check", "-o", "out.txt", "a.qasm"][..],
                "not supported by `check`",
            ),
            (
                &["check", "--output", "out.txt", "a.qasm"][..],
                "not supported by `check`",
            ),
            (&["check", "-f", "a.qasm"][..], "not supported by `check`"),
            (
                &["check", "--basis", "u,cx", "a.qasm"][..],
                "not supported by `check`",
            ),
            (
                &["normalize", "-I", "gates", "a.qasm"][..],
                "not supported by `normalize`",
            ),
            (
                &["normalize", "--include-dir", "gates", "a.qasm"][..],
                "not supported by `normalize`",
            ),
            (
                &["normalize", "--qelib1", "spec", "a.qasm"][..],
                "not supported by `normalize`",
            ),
            (
                &["normalize", "--format", "json", "a.qasm"][..],
                "not supported by `normalize`",
            ),
            (
                &["expand", "--format", "json", "a.qasm"][..],
                "not supported by `expand`",
            ),
            (
                &["decompose", "--format", "json", "a.qasm"][..],
                "not supported by `decompose`",
            ),
            (
                &["decompose", "--inline", "a.qasm"][..],
                "not supported by `decompose`",
            ),
            (
                &["decompose", "--deny-warnings", "a.qasm"][..],
                "not supported by `decompose`",
            ),
            (
                &["decompose", "--shots", "10", "a.qasm"][..],
                "not supported by `decompose`",
            ),
            (
                &["stats", "-s", "10", "a.qasm"][..],
                "not supported by `stats`",
            ),
            (
                &["expand", "--seed", "1", "a.qasm"][..],
                "not supported by `expand`",
            ),
            (
                &["normalize", "--method", "stabilizer", "a.qasm"][..],
                "not supported by `normalize`",
            ),
        ] {
            let err = parse(args).unwrap_err();
            assert!(
                err.to_string().contains(expected),
                "args {args:?}: got `{err}`, expected `{expected}`"
            );
        }

        assert!(
            parse(&["check", "--strict", "-h"])
                .unwrap_err()
                .to_string()
                .contains("cannot be combined")
        );
        assert!(
            parse(&["sample", "-fh"])
                .unwrap_err()
                .to_string()
                .contains("cannot be combined")
        );
        assert!(
            parse(&["check", "-h", "a.qasm"])
                .unwrap_err()
                .to_string()
                .contains("unexpected argument")
        );
    }

    #[test]
    fn rejects_invalid_or_missing_option_values_and_unknown_items() {
        assert_eq!(
            parse(&["--help=1"]),
            Err(UsageError::message("option `--help` does not take a value"))
        );
        assert_eq!(
            parse(&["--version=1"]),
            Err(UsageError::message(
                "option `--version` does not take a value"
            ))
        );
        assert_eq!(
            parse(&["check", "--strict=1", "a.qasm"]),
            Err(UsageError::message(
                "option `--strict` does not take a value"
            ))
        );
        assert_eq!(
            parse(&["normalize", "--force=1", "-o", "out.qasm", "a.qasm"]),
            Err(UsageError::message(
                "option `--force` does not take a value"
            ))
        );
        assert_eq!(
            parse(&["check", "--qelib1"]),
            Err(UsageError::message("option `--qelib1` requires a value"))
        );
        assert_eq!(
            parse(&["check", "-I"]),
            Err(UsageError::message("option `-I` requires a value"))
        );
        assert_eq!(
            parse(&["normalize", "-o"]),
            Err(UsageError::message("option `-o` requires a value"))
        );
        assert_eq!(
            parse(&["normalize", "--output=", "a.qasm"]),
            Err(UsageError::message(
                "option `--output` requires a non-empty output path"
            ))
        );
        assert_eq!(
            parse(&["check", "--include-dir=", "a.qasm"]),
            Err(UsageError::message(
                "option `--include-dir` requires a non-empty directory path"
            ))
        );

        // Numeric and enum validation for `sample`.
        assert!(
            parse(&["sample", "--shots", "0", "a.qasm"])
                .unwrap_err()
                .to_string()
                .contains("positive integer")
        );
        assert!(
            parse(&["sample", "--shots", "18446744073709551616", "a.qasm"])
                .unwrap_err()
                .to_string()
                .contains("integer overflow")
        );
        for bad_shots in ["", "-1", "+10", "1.5", "abc", "1_000"] {
            assert!(
                parse(&["sample", "--shots", bad_shots, "a.qasm"]).is_err(),
                "expected error for shots `{bad_shots}`"
            );
        }
        // `1000001` parses cleanly so the simulator budget check returns exit 4.
        assert!(matches!(
            parse(&["sample", "--shots", "1000001", "a.qasm"]),
            Ok(Command::Sample(SampleArgs {
                shots: 1_000_001,
                ..
            }))
        ));

        assert!(
            parse(&["sample", "--seed", "18446744073709551616", "a.qasm"])
                .unwrap_err()
                .to_string()
                .contains("integer overflow")
        );
        for bad_seed in ["", "-1", "+0", "0x10", "abc"] {
            assert!(
                parse(&["sample", "--seed", bad_seed, "a.qasm"]).is_err(),
                "expected error for seed `{bad_seed}`"
            );
        }
        assert!(
            parse(&["sample", "--method", "mps", "a.qasm"])
                .unwrap_err()
                .to_string()
                .contains("expected `auto`, `statevector`, or `stabilizer`")
        );

        assert!(
            parse(&["check", "--qelib1", "bogus", "a.qasm"])
                .unwrap_err()
                .to_string()
                .contains("invalid value `bogus` for `--qelib1`")
        );
        assert!(
            parse(&["stats", "--color", "bogus", "a.qasm"])
                .unwrap_err()
                .to_string()
                .contains("invalid value `bogus` for `--color`")
        );
        assert!(
            parse(&["check", "--format", "yaml", "a.qasm"])
                .unwrap_err()
                .to_string()
                .contains("invalid value `yaml` for `--format`: expected `text` or `json`")
        );
        assert!(
            parse(&["stats", "--basis", "rz,sx,cx", "a.qasm"])
                .unwrap_err()
                .to_string()
                .contains("invalid value `rz,sx,cx` for `--basis`: expected `u,cx`")
        );
        assert!(
            parse(&["decompose", "--basis", "h,cx", "a.qasm"])
                .unwrap_err()
                .to_string()
                .contains("invalid value `h,cx` for `--basis`: expected `u,cx`")
        );
        assert_eq!(
            parse(&["stats", "--inline=1", "a.qasm"]),
            Err(UsageError::message(
                "option `--inline` does not take a value"
            ))
        );
        assert_eq!(
            parse(&["decompose", "--inline-only=1", "a.qasm"]),
            Err(UsageError::message(
                "option `--inline-only` does not take a value"
            ))
        );
        assert_eq!(
            parse(&["decompose", "--allow-phase-loss=true", "a.qasm"]),
            Err(UsageError::message(
                "option `--allow-phase-loss` does not take a value"
            ))
        );
        for unimplemented in ["unknown", "-"] {
            assert_eq!(
                parse(&[unimplemented]),
                Err(UsageError::message(format!(
                    "unknown command `{unimplemented}`"
                )))
            );
        }
        assert_eq!(
            parse(&["--", "-h"]),
            Err(UsageError::message("unknown command `-h`"))
        );
        assert_eq!(
            parse(&["--", "check"]),
            Err(UsageError::message("unknown command `check`"))
        );
    }

    #[cfg(unix)]
    #[test]
    fn handles_non_utf8_arguments_without_panicking() {
        use std::os::unix::ffi::OsStringExt;

        let bad_cmd = OsString::from_vec(vec![0xff, b'x']);
        let err = parse_args([bad_cmd]).unwrap_err();
        assert!(err.to_string().contains("unknown command"));

        let bad_long = OsString::from_vec(vec![b'-', b'-', 0xff]);
        let err = parse_args([bad_long]).unwrap_err();
        assert!(err.to_string().contains("unknown option"));

        let bad_short = OsString::from_vec(vec![b'-', b'h', 0xff]);
        let err = parse_args([bad_short]).unwrap_err();
        assert!(err.to_string().contains("unknown option"));

        let bad_help_val = OsString::from_vec(vec![b'-', b'-', b'h', b'e', b'l', b'p', b'=', 0xff]);
        assert_eq!(
            parse_args([bad_help_val]),
            Err(UsageError::message("option `--help` does not take a value"))
        );

        // Non-UTF-8 paths for `-I`, `-o`, and `<INPUT>` are preserved verbatim.
        let bad_dir = OsString::from_vec(vec![b'-', b'I', 0xff, b'd']);
        let bad_out = OsString::from_vec(vec![b'-', b'f', b'o', 0xff, b'o']);
        let bad_input = OsString::from_vec(vec![b'f', 0xff, b'.', b'q']);
        let parsed = parse_args([
            OsString::from("expand"),
            bad_dir,
            bad_out,
            bad_input.clone(),
        ])
        .unwrap();
        let Command::Expand(expand) = parsed else {
            panic!("expected Expand command");
        };
        assert_eq!(
            expand.common.frontend.include_dirs,
            vec![PathBuf::from(OsString::from_vec(vec![0xff, b'd']))]
        );
        assert_eq!(
            expand.output,
            OutputArgs {
                target: OutputTarget::File(PathBuf::from(OsString::from_vec(vec![0xff, b'o']))),
                force: true,
            }
        );
        assert_eq!(expand.input, InputSpec::File(PathBuf::from(bad_input)));
    }
}
