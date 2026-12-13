//! CLI exit statuses and error types.

use std::fmt;
use std::io::{self, Write};
use std::process::ExitCode;

/// Process exit codes defined by the `qasmkit` CLI contract.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum ExitStatus {
    /// Command succeeded (including `-h`/`--help` and `-V`/`--version`).
    Ok = 0,
    /// Input content or processing failure (invalid UTF-8, syntax/semantic/include
    /// diagnostics, denied warnings, unsupported backend or conversion failure).
    Processing = 1,
    /// Command-line usage error (missing/unknown command, unknown or conflicting options).
    Usage = 2,
    /// Host I/O failure (missing root file, non-regular input, output write failure).
    Io = 3,
    /// Explicitly identifiable resource budget exhaustion or fallible allocation failure.
    ResourceLimit = 4,
}

impl ExitStatus {
    /// Converts this status into a process [`ExitCode`].
    pub fn as_exit_code(self) -> ExitCode {
        ExitCode::from(self as u8)
    }

    /// Combines two per-input exit statuses using the CLI multi-file priority
    /// order (`4 > 3 > 1 > 0`).
    pub const fn combine(self, other: Self) -> Self {
        if self.priority() >= other.priority() {
            self
        } else {
            other
        }
    }

    const fn priority(self) -> u8 {
        match self {
            Self::Ok => 0,
            Self::Processing => 1,
            Self::Usage => 2,
            Self::Io => 3,
            Self::ResourceLimit => 4,
        }
    }
}

/// Returns `true` if `code` is an OpenQASM 2 or OpenQASM 3 frontend diagnostic
/// code dedicated strictly to resource/budget exhaustion (mapped to exit code `4`).
pub fn is_frontend_budget_code(code: &str) -> bool {
    matches!(
        code,
        "Q2L009" | "Q2P014" | "Q2I003" | "Q2I004" | "Q2S021" | "Q3R001"
    )
}

/// Failure while parsing command-line arguments before any input is read.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum UsageError {
    /// Invoked without any command or top-level flag.
    MissingCommand,
    /// Specific syntax, conflict, duplicate, or unknown command/option error.
    Message(String),
}

impl UsageError {
    /// Creates a usage error carrying a concise human-readable explanation.
    pub fn message(msg: impl Into<String>) -> Self {
        Self::Message(msg.into())
    }
}

impl fmt::Display for UsageError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::MissingCommand => f.write_str("missing command"),
            Self::Message(msg) => f.write_str(msg),
        }
    }
}

impl std::error::Error for UsageError {}

/// Writes `text` to `writer` and flushes it without panicking on I/O errors.
pub fn write_all_flushed(writer: &mut dyn Write, text: &str) -> io::Result<()> {
    writer.write_all(text.as_bytes())?;
    writer.flush()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exit_status_combine_follows_priority_order() {
        assert_eq!(ExitStatus::Ok.combine(ExitStatus::Ok), ExitStatus::Ok);
        assert_eq!(
            ExitStatus::Ok.combine(ExitStatus::Processing),
            ExitStatus::Processing
        );
        assert_eq!(
            ExitStatus::Processing.combine(ExitStatus::Io),
            ExitStatus::Io
        );
        assert_eq!(
            ExitStatus::Io.combine(ExitStatus::Processing),
            ExitStatus::Io
        );
        assert_eq!(
            ExitStatus::Io.combine(ExitStatus::ResourceLimit),
            ExitStatus::ResourceLimit
        );
        assert_eq!(
            ExitStatus::ResourceLimit.combine(ExitStatus::Io),
            ExitStatus::ResourceLimit
        );
        assert_eq!(
            ExitStatus::Processing.combine(ExitStatus::ResourceLimit),
            ExitStatus::ResourceLimit
        );
    }

    #[test]
    fn recognizes_frontend_budget_codes_only() {
        for code in ["Q2L009", "Q2P014", "Q2I003", "Q2I004", "Q2S021"] {
            assert!(is_frontend_budget_code(code), "expected budget code {code}");
        }
        for code in ["Q2I001", "Q2I002", "Q2P001", "Q2P003", "Q2S007"] {
            assert!(
                !is_frontend_budget_code(code),
                "did not expect budget code {code}"
            );
        }
    }
}
