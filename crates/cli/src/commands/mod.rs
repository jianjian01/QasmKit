//! CLI subcommand implementations.

pub mod check;
pub mod convert;
pub mod decompose;
pub mod expand;
pub mod expect;
pub mod normalize;
pub mod sample;
pub mod statevector;
pub mod stats;

use std::io::{Read, Write};

use crate::pipeline::RuntimeLimits;

/// Injectable I/O streams, terminal metadata, and resource budgets for command execution.
pub struct RunContext<'a> {
    /// Standard input stream used when `-` is passed as an input operand.
    pub stdin: &'a mut dyn Read,
    /// Primary result output stream (never emits ANSI escape sequences).
    pub stdout: &'a mut dyn Write,
    /// Human-facing diagnostic and auxiliary message stream.
    pub stderr: &'a mut dyn Write,
    /// Whether `stderr` is attached to an interactive terminal.
    pub stderr_is_terminal: bool,
    /// Whether the `NO_COLOR` environment variable is set to a non-empty value.
    pub no_color: bool,
    /// Resource limits enforced across input reading, include resolution, and output rendering.
    pub limits: RuntimeLimits,
}
