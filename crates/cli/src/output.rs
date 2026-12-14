//! Bounded output buffering, diagnostic rendering, and fallible stream writing.

use std::fmt;
use std::fs;
#[cfg(not(unix))]
use std::fs::{File, OpenOptions};

#[cfg(unix)]
mod unix;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicU64;
#[cfg(any(test, not(unix)))]
use std::sync::atomic::Ordering;
#[cfg(unix)]
use unix::write_output_file_with;

use qasmkit_common::{Diagnostic, RenderOptions, SourceMap, write_diagnostics_with};

use crate::error::{ExitStatus, write_all_flushed};

/// Default per-invocation output byte budget (64 MiB) for rendered text and JSON.
pub const DEFAULT_MAX_OUTPUT_BYTES: usize = 64 * 1024 * 1024;

static NEXT_TEMP_FILE_SEQ: AtomicU64 = AtomicU64::new(0);
const MAX_TEMP_CREATE_ATTEMPTS: usize = 64;

/// Destination selected for a command's primary output.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum OutputTarget {
    /// Write to standard output (default, and equivalent to `-o -`).
    #[default]
    Stdout,
    /// Write to a regular file at this path.
    File(PathBuf),
}

/// Output representation format selected via `--format`.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
pub enum OutputFormat {
    /// Human-readable plain text output (default).
    #[default]
    Text,
    /// Structured JSON v1 output (`--format json`).
    Json,
}

/// Output destination and overwrite policy shared by all non-`check` commands.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct OutputArgs {
    /// Target stream or file path.
    pub target: OutputTarget,
    /// Allow atomically overwriting an existing regular file (`-f` / `--force`).
    pub force: bool,
}

/// Controls ANSI color styling for human-facing diagnostics written to stderr.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
pub enum ColorMode {
    /// Enable color when stderr is a terminal and `NO_COLOR` is not set.
    #[default]
    Auto,
    /// Always emit ANSI SGR escapes on stderr diagnostics.
    Always,
    /// Never emit ANSI SGR escapes.
    Never,
}

impl ColorMode {
    /// Resolves whether ANSI escapes should be emitted for human-facing diagnostics.
    pub const fn resolve(self, stderr_is_terminal: bool, no_color: bool) -> bool {
        match self {
            Self::Auto => stderr_is_terminal && !no_color,
            Self::Always => true,
            Self::Never => false,
        }
    }
}

/// Builds the standard CLI [`RenderOptions`] for diagnostic output.
pub const fn diagnostic_render_options(color: bool, quiet: bool) -> RenderOptions {
    RenderOptions::rich().with_color(color).with_summary(!quiet)
}

/// Failure while constructing a bounded output buffer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum OutputBudgetError {
    /// Output would exceed the configured byte budget.
    TooLarge {
        /// Configured maximum output size in bytes.
        limit: usize,
        /// Byte size attempted when the limit was hit.
        attempted: usize,
    },
    /// Fallible string capacity reservation failed.
    AllocationFailed,
}

impl fmt::Display for OutputBudgetError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::TooLarge { limit, attempted } => write!(
                f,
                "output size ({attempted} bytes) exceeds limit of {limit} bytes"
            ),
            Self::AllocationFailed => f.write_str("failed to allocate output buffer"),
        }
    }
}

impl std::error::Error for OutputBudgetError {}

/// A `String` builder that enforces an explicit byte limit and fallible growth.
#[derive(Debug)]
pub struct BoundedString {
    buf: String,
    limit: usize,
    error: Option<OutputBudgetError>,
}

impl BoundedString {
    /// Creates an empty buffer bounded to at most `limit` UTF-8 bytes.
    pub const fn new(limit: usize) -> Self {
        Self {
            buf: String::new(),
            limit,
            error: None,
        }
    }

    /// Appends `s` if it fits within the byte budget and reservation succeeds.
    pub fn push_str(&mut self, s: &str) -> Result<(), OutputBudgetError> {
        if let Some(err) = &self.error {
            return Err(err.clone());
        }
        let Some(next_len) = self.buf.len().checked_add(s.len()) else {
            let err = OutputBudgetError::TooLarge {
                limit: self.limit,
                attempted: usize::MAX,
            };
            self.error = Some(err.clone());
            return Err(err);
        };
        if next_len > self.limit {
            let err = OutputBudgetError::TooLarge {
                limit: self.limit,
                attempted: next_len,
            };
            self.error = Some(err.clone());
            return Err(err);
        }
        if self.buf.try_reserve(s.len()).is_err() {
            let err = OutputBudgetError::AllocationFailed;
            self.error = Some(err.clone());
            return Err(err);
        }
        self.buf.push_str(s);
        Ok(())
    }

    /// Returns the current accumulated UTF-8 byte length.
    pub fn len(&self) -> usize {
        self.buf.len()
    }

    /// Returns any recorded budget error, or `Ok(())` if writing is still within budget.
    pub fn check_error(&self) -> Result<(), OutputBudgetError> {
        if let Some(err) = &self.error {
            Err(err.clone())
        } else {
            Ok(())
        }
    }

    /// Finishes writing and returns the accumulated string or the recorded budget error.
    pub fn into_string(self) -> Result<String, OutputBudgetError> {
        if let Some(err) = self.error {
            Err(err)
        } else {
            Ok(self.buf)
        }
    }
}

impl fmt::Write for BoundedString {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        self.push_str(s).map_err(|_| fmt::Error)
    }
}

/// Renders `diagnostics` into a [`BoundedString`] capped at `max_bytes`.
pub fn render_diagnostics_bounded(
    diagnostics: &[Diagnostic],
    sources: &SourceMap,
    options: &RenderOptions,
    max_bytes: usize,
) -> Result<String, OutputBudgetError> {
    let mut out = BoundedString::new(max_bytes);
    let write_res = write_diagnostics_with(&mut out, diagnostics, sources, options);
    match (write_res, out.into_string()) {
        (Ok(()), Ok(rendered)) => Ok(rendered),
        (_, Err(err)) => Err(err),
        // `BoundedString::write_str` only fails after recording `self.error`.
        (Err(_), Ok(_)) => Err(OutputBudgetError::AllocationFailed),
    }
}

/// Renders a single location-less error diagnostic with optional ANSI coloring.
pub fn render_plain_error(message: &str, color: bool) -> String {
    let diag = Diagnostic::error(message);
    let opts = RenderOptions::rich().with_color(color).with_summary(false);
    diag.render_with(&SourceMap::new(), &opts)
}

/// Renders a single location-less auxiliary note with optional ANSI coloring.
pub fn render_plain_note(message: &str, color: bool) -> String {
    let diag = Diagnostic::note(message);
    let opts = RenderOptions::rich().with_color(color).with_summary(false);
    diag.render_with(&SourceMap::new(), &opts)
}

/// Renders a stage's diagnostics within `max_output_bytes` and writes them to `stderr`.
pub fn emit_stage_diagnostics(
    diagnostics: &[Diagnostic],
    sources: &SourceMap,
    render_opts: &RenderOptions,
    max_output_bytes: usize,
    wrote_stderr: bool,
    use_color: bool,
    stderr: &mut dyn Write,
) -> Result<(), ExitStatus> {
    let rendered =
        match render_diagnostics_bounded(diagnostics, sources, render_opts, max_output_bytes) {
            Ok(text) => text,
            Err(budget_err) => {
                let msg = render_plain_error(&budget_err.to_string(), use_color);
                if wrote_stderr {
                    let _ = write_stderr(stderr, "\n");
                }
                let _ = write_stderr(stderr, &msg);
                return Err(ExitStatus::ResourceLimit);
            }
        };
    if wrote_stderr && write_stderr(stderr, "\n").is_err() {
        return Err(ExitStatus::Io);
    }
    if write_stderr(stderr, &rendered).is_err() {
        return Err(ExitStatus::Io);
    }
    Ok(())
}

/// Writes `text` to `stdout`, reporting write and flush failures to `stderr`.
pub fn write_stdout(stdout: &mut dyn Write, stderr: &mut dyn Write, text: &str) -> ExitStatus {
    write_stdout_parts(stdout, stderr, &[text])
}

/// Writes multiple UTF-8 chunks sequentially to `stdout` and flushes once,
/// reporting write and flush failures to `stderr`.
pub fn write_stdout_parts(
    stdout: &mut dyn Write,
    stderr: &mut dyn Write,
    parts: &[&str],
) -> ExitStatus {
    let result = (|| -> io::Result<()> {
        for part in parts {
            stdout.write_all(part.as_bytes())?;
        }
        stdout.flush()
    })();
    match result {
        Ok(()) => ExitStatus::Ok,
        Err(err) => {
            let _ = write_stderr(stderr, &format!("error: failed to write stdout: {err}\n"));
            ExitStatus::Io
        }
    }
}

/// Writes rendered diagnostics or error text to `stderr` without panicking.
pub fn write_stderr(stderr: &mut dyn Write, text: &str) -> io::Result<()> {
    write_all_flushed(stderr, text)
}

/// Writes a command's completed primary output to either `stdout` or a protected file path.
///
/// File outputs refuse to overwrite the input file itself (checked by canonical path,
/// even when `--force` is set), create exclusively by default, and overwrite existing
/// regular files atomically via a same-directory temporary file under `--force`.
pub fn write_command_output(
    output: &OutputArgs,
    input_canonical: Option<&Path>,
    text: &str,
    wrote_stderr: bool,
    use_color: bool,
    stdout: &mut dyn Write,
    stderr: &mut dyn Write,
) -> ExitStatus {
    match &output.target {
        OutputTarget::Stdout => write_stdout(stdout, stderr, text),
        OutputTarget::File(dest) => {
            match write_output_file(dest, output.force, input_canonical, text) {
                Ok(()) => ExitStatus::Ok,
                Err(err) => {
                    if wrote_stderr {
                        let _ = write_stderr(stderr, "\n");
                    }
                    let msg = render_plain_error(&err.to_string(), use_color);
                    let _ = write_stderr(stderr, &msg);
                    ExitStatus::Io
                }
            }
        }
    }
}

/// Failure while creating or replacing a command output file.
#[derive(Debug)]
pub enum FileWriteError {
    /// Destination resolves to the same canonical path as the command's input file.
    OverwriteInput {
        /// Lossy display form of the requested output path.
        display: String,
    },
    /// Destination path already exists and `--force` was not passed.
    AlreadyExists {
        /// Lossy display form of the requested output path.
        display: String,
    },
    /// Destination path already exists and is not a regular file (e.g. directory or symlink).
    NotRegularFile {
        /// Lossy display form of the requested output path.
        display: String,
    },
    /// Underlying filesystem error during creation, writing, flushing, or atomic rename.
    Io {
        /// Lossy display form of the requested output path.
        display: String,
        /// Short verb describing the failing filesystem operation.
        action: &'static str,
        /// Underlying OS I/O error.
        source: io::Error,
    },
}

impl fmt::Display for FileWriteError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::OverwriteInput { display } => {
                write!(f, "refusing to overwrite input file `{display}`")
            }
            Self::AlreadyExists { display } => write!(
                f,
                "output file `{display}` already exists; pass `--force` to overwrite"
            ),
            Self::NotRegularFile { display } => write!(
                f,
                "cannot overwrite `{display}`: destination exists and is not a regular file"
            ),
            Self::Io {
                display,
                action,
                source,
            } => write!(f, "failed to {action} output file `{display}`: {source}"),
        }
    }
}

impl std::error::Error for FileWriteError {}

/// Writes `content` to `dest` with input-file protection, exclusive creation by default,
/// and same-directory atomic temp-file replacement under `force`.
pub fn write_output_file(
    dest: &Path,
    force: bool,
    input_canonical: Option<&Path>,
    content: &str,
) -> Result<(), FileWriteError> {
    write_output_file_with(dest, force, input_canonical, |file| {
        write_all_flushed(file, content)
    })
}

#[cfg(not(unix))]
fn write_output_file_with<F>(
    dest: &Path,
    force: bool,
    input_canonical: Option<&Path>,
    mut write_fn: F,
) -> Result<(), FileWriteError>
where
    F: FnMut(&mut File) -> io::Result<()>,
{
    let display = dest.to_string_lossy().into_owned();
    check_not_input_file(dest, input_canonical, &display)?;
    match create_exclusive_and_write(dest, &display, &mut write_fn) {
        Err(FileWriteError::AlreadyExists { .. }) if force => {
            atomic_replace_regular_file(dest, input_canonical, &display, &mut write_fn)
        }
        result => result,
    }
}

fn check_not_input_file(
    dest: &Path,
    input_canonical: Option<&Path>,
    display: &str,
) -> Result<(), FileWriteError> {
    let Some(in_canon) = input_canonical else {
        return Ok(());
    };
    if let Ok(dest_canon) = fs::canonicalize(dest)
        && dest_canon == in_canon
    {
        return Err(FileWriteError::OverwriteInput {
            display: display.to_owned(),
        });
    }
    Ok(())
}

#[cfg(not(unix))]
fn create_exclusive_and_write<F>(
    dest: &Path,
    display: &str,
    write_fn: &mut F,
) -> Result<(), FileWriteError>
where
    F: FnMut(&mut File) -> io::Result<()>,
{
    let mut file = match OpenOptions::new().write(true).create_new(true).open(dest) {
        Ok(file) => file,
        Err(source) => {
            if matches!(
                source.kind(),
                io::ErrorKind::AlreadyExists
                    | io::ErrorKind::PermissionDenied
                    | io::ErrorKind::IsADirectory
            ) {
                match fs::symlink_metadata(dest) {
                    Ok(meta) if !meta.file_type().is_file() => {
                        return Err(FileWriteError::NotRegularFile {
                            display: display.to_owned(),
                        });
                    }
                    Ok(_) if source.kind() == io::ErrorKind::AlreadyExists => {
                        return Err(FileWriteError::AlreadyExists {
                            display: display.to_owned(),
                        });
                    }
                    Err(meta_err) if source.kind() == io::ErrorKind::AlreadyExists => {
                        return Err(FileWriteError::Io {
                            display: display.to_owned(),
                            action: "inspect",
                            source: meta_err,
                        });
                    }
                    _ => {}
                }
            }
            return Err(FileWriteError::Io {
                display: display.to_owned(),
                action: "create",
                source,
            });
        }
    };

    if let Err(source) = write_fn(&mut file) {
        drop(file);
        let _ = fs::remove_file(dest);
        return Err(FileWriteError::Io {
            display: display.to_owned(),
            action: "write",
            source,
        });
    }
    Ok(())
}

#[cfg(not(unix))]
fn atomic_replace_regular_file<F>(
    dest: &Path,
    input_canonical: Option<&Path>,
    display: &str,
    write_fn: &mut F,
) -> Result<(), FileWriteError>
where
    F: FnMut(&mut File) -> io::Result<()>,
{
    let parent = dest
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let pid = std::process::id();

    let mut created: Option<(PathBuf, File)> = None;
    for _ in 0..MAX_TEMP_CREATE_ATTEMPTS {
        let seq = NEXT_TEMP_FILE_SEQ.fetch_add(1, Ordering::Relaxed);
        let candidate = parent.join(format!(".qasmkit-tmp-{pid}-{seq}"));
        match OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&candidate)
        {
            Ok(file) => {
                created = Some((candidate, file));
                break;
            }
            Err(err) if err.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(source) => {
                return Err(FileWriteError::Io {
                    display: display.to_owned(),
                    action: "create temporary file for",
                    source,
                });
            }
        }
    }

    let Some((tmp_path, mut tmp_file)) = created else {
        return Err(FileWriteError::Io {
            display: display.to_owned(),
            action: "create temporary file for",
            source: io::Error::new(
                io::ErrorKind::AlreadyExists,
                "could not allocate unique temporary filename",
            ),
        });
    };

    if let Err(source) = write_fn(&mut tmp_file) {
        drop(tmp_file);
        let _ = fs::remove_file(&tmp_path);
        return Err(FileWriteError::Io {
            display: display.to_owned(),
            action: "write",
            source,
        });
    }
    drop(tmp_file);

    if let Err(err) = check_not_input_file(dest, input_canonical, display) {
        let _ = fs::remove_file(&tmp_path);
        return Err(err);
    }

    if let Err(source) = fs::rename(&tmp_path, dest) {
        let _ = fs::remove_file(&tmp_path);
        return Err(FileWriteError::Io {
            display: display.to_owned(),
            action: "replace",
            source,
        });
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fmt::Write as _;

    #[test]
    fn color_mode_resolution_respects_tty_and_no_color() {
        assert!(ColorMode::Always.resolve(false, true));
        assert!(!ColorMode::Never.resolve(true, false));
        assert!(ColorMode::Auto.resolve(true, false));
        assert!(!ColorMode::Auto.resolve(true, true));
        assert!(!ColorMode::Auto.resolve(false, false));
    }

    #[test]
    fn bounded_string_accepts_exact_limit_and_rejects_one_extra_byte() {
        let mut exact = BoundedString::new(5);
        assert!(write!(exact, "hello").is_ok());
        assert_eq!(exact.into_string(), Ok("hello".to_owned()));

        let mut over = BoundedString::new(5);
        assert!(write!(over, "hello!").is_err());
        assert_eq!(
            over.into_string(),
            Err(OutputBudgetError::TooLarge {
                limit: 5,
                attempted: 6,
            })
        );
    }

    #[test]
    fn diagnostic_render_options_toggle_summary_with_quiet() {
        let normal = diagnostic_render_options(false, false);
        assert!(!normal.color);
        assert!(normal.summary);

        let quiet = diagnostic_render_options(true, true);
        assert!(quiet.color);
        assert!(!quiet.summary);
    }

    struct TempDir {
        path: PathBuf,
    }

    impl TempDir {
        fn new(tag: &str) -> Self {
            let seq = NEXT_TEMP_FILE_SEQ.fetch_add(1, Ordering::Relaxed);
            let path = std::env::temp_dir().join(format!(
                "qasmkit-output-test-{tag}-{}-{seq}",
                std::process::id()
            ));
            fs::create_dir_all(&path).expect("create temp dir");
            Self { path }
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.path);
        }
    }

    #[test]
    fn exclusive_and_force_file_writes_clean_up_on_failure_and_protect_input() {
        let dir = TempDir::new("file-write");
        let input = dir.path.join("input.qasm");
        fs::write(&input, "OPENQASM 2.0;\nqreg q[1];\n").unwrap();
        let input_canon = fs::canonicalize(&input).unwrap();

        // Refuses overwriting input file itself, even with `--force`.
        for force in [false, true] {
            let err = write_output_file(&input, force, Some(&input_canon), "changed").unwrap_err();
            assert!(
                matches!(err, FileWriteError::OverwriteInput { .. }),
                "{err}"
            );
            assert_eq!(
                fs::read_to_string(&input).unwrap(),
                "OPENQASM 2.0;\nqreg q[1];\n"
            );
        }

        // Exclusive create succeeds for a new file, then refuses overwrite without `--force`.
        let out = dir.path.join("out.qasm");
        write_output_file(&out, false, Some(&input_canon), "first").unwrap();
        assert_eq!(fs::read_to_string(&out).unwrap(), "first");

        let err = write_output_file(&out, false, Some(&input_canon), "second").unwrap_err();
        assert!(matches!(err, FileWriteError::AlreadyExists { .. }), "{err}");
        assert_eq!(fs::read_to_string(&out).unwrap(), "first");

        // Mid-write failure on a brand new file deletes the partial file.
        let partial = dir.path.join("partial.qasm");
        let err = write_output_file_with(&partial, false, Some(&input_canon), |file| {
            file.write_all(b"half")?;
            Err(io::Error::other("simulated disk full"))
        })
        .unwrap_err();
        assert!(matches!(err, FileWriteError::Io { .. }), "{err}");
        assert!(
            !partial.exists(),
            "failed exclusive create must remove partial file"
        );

        // Mid-write failure under `--force` cleans up temp files and preserves existing contents.
        let err = write_output_file_with(&out, true, Some(&input_canon), |file| {
            file.write_all(b"corrupted")?;
            Err(io::Error::other("simulated disk full"))
        })
        .unwrap_err();
        assert!(matches!(err, FileWriteError::Io { .. }), "{err}");
        assert_eq!(fs::read_to_string(&out).unwrap(), "first");
        let leftover_tmps: Vec<_> = fs::read_dir(&dir.path)
            .unwrap()
            .filter_map(|e| e.ok())
            .filter(|e| e.file_name().to_string_lossy().starts_with(".qasmkit-tmp-"))
            .collect();
        assert!(
            leftover_tmps.is_empty(),
            "temp files must be cleaned up on failure: {leftover_tmps:?}"
        );

        // Successful `--force` replaces the regular file atomically with no leftover temp files.
        write_output_file(&out, true, Some(&input_canon), "second").unwrap();
        assert_eq!(fs::read_to_string(&out).unwrap(), "second");
        let leftover_tmps: Vec<_> = fs::read_dir(&dir.path)
            .unwrap()
            .filter_map(|e| e.ok())
            .filter(|e| e.file_name().to_string_lossy().starts_with(".qasmkit-tmp-"))
            .collect();
        assert!(leftover_tmps.is_empty());

        // Directories and symlinks are rejected even with `--force`.
        let sub = dir.path.join("subdir");
        fs::create_dir(&sub).unwrap();
        assert!(matches!(
            write_output_file(&sub, true, Some(&input_canon), "x"),
            Err(FileWriteError::NotRegularFile { .. })
        ));

        #[cfg(unix)]
        {
            use std::os::unix::fs::symlink;

            let sym_to_input = dir.path.join("sym_in.qasm");
            symlink(&input, &sym_to_input).unwrap();
            assert!(matches!(
                write_output_file(&sym_to_input, true, Some(&input_canon), "x"),
                Err(FileWriteError::OverwriteInput { .. })
            ));

            let sym_to_out = dir.path.join("sym_out.qasm");
            symlink(&out, &sym_to_out).unwrap();
            assert!(matches!(
                write_output_file(&sym_to_out, true, Some(&input_canon), "x"),
                Err(FileWriteError::NotRegularFile { .. })
            ));
        }
    }

    #[cfg(unix)]
    #[test]
    fn replacement_preserves_rwx_and_keeps_temporary_private() {
        use std::os::unix::fs::PermissionsExt;
        let dir = TempDir::new("modes");
        let out = dir.path.join("out");
        fs::write(&out, "initial").unwrap();
        for mode in [0o600, 0o751] {
            fs::set_permissions(&out, fs::Permissions::from_mode(mode)).unwrap();
            let before = fs::read(&out).unwrap();
            assert!(
                write_output_file_with(&out, true, None, |file| {
                    file.write_all(b"partial")?;
                    Err(io::Error::other("disk full"))
                })
                .is_err()
            );
            assert_eq!(fs::read(&out).unwrap(), before);
            assert_eq!(
                fs::metadata(&out).unwrap().permissions().mode() & 0o7777,
                mode
            );
            write_output_file_with(&out, true, None, |file| {
                assert_eq!(file.metadata()?.permissions().mode() & 0o077, 0);
                file.write_all(b"replacement")
            })
            .unwrap();
            assert_eq!(
                fs::metadata(&out).unwrap().permissions().mode() & 0o7777,
                mode
            );
        }
        let alias = dir.path.join("alias");
        fs::hard_link(&out, &alias).unwrap();
        assert!(matches!(
            write_output_file(&alias, true, Some(&out.canonicalize().unwrap()), "changed"),
            Err(FileWriteError::OverwriteInput { .. })
        ));
        for invalid in [out.join(""), out.join(".")] {
            assert!(write_output_file(&invalid, true, None, "changed").is_err());
        }
        assert_eq!(fs::read(&out).unwrap(), b"replacement");
    }

    #[cfg(unix)]
    #[test]
    fn parent_swap_cannot_redirect_commit_or_cleanup() {
        use std::os::unix::fs::symlink;
        for force in [false, true] {
            let dir = TempDir::new("parent-swap");
            let parent = dir.path.join("parent");
            let moved = dir.path.join("moved");
            let other = dir.path.join("other");
            fs::create_dir(&parent).unwrap();
            fs::create_dir(&other).unwrap();
            let out = parent.join("out");
            if force {
                fs::write(&out, "initial").unwrap();
            }
            let result = write_output_file_with(&out, force, None, |file| {
                file.write_all(b"partial")?;
                fs::rename(&parent, &moved)?;
                symlink(&other, &parent)?;
                for entry in fs::read_dir(&moved)? {
                    fs::write(other.join(entry?.file_name()), "unrelated")?;
                }
                Ok(())
            });
            assert!(result.is_err());
            assert_eq!(fs::read_dir(&moved).unwrap().count(), usize::from(force));
            assert_eq!(
                fs::read_dir(&other).unwrap().count(),
                usize::from(force) + 1
            );
            assert_eq!(fs::read(&out).unwrap(), b"unrelated");
            if force {
                assert_eq!(fs::read(moved.join("out")).unwrap(), b"initial");
            }
        }
    }

    #[cfg(unix)]
    #[test]
    fn replaced_leaf_is_neither_committed_nor_cleaned_up() {
        use std::os::unix::fs::symlink;
        for (force, swap_temp, fail) in [
            (false, false, true),
            (true, true, true),
            (true, true, false),
            (true, false, false),
        ] {
            let dir = TempDir::new("leaf-swap");
            let out = dir.path.join("out");
            if force {
                fs::write(&out, "initial").unwrap();
            }
            let mut swapped = out.clone();
            let result = write_output_file_with(&out, force, None, |file| {
                file.write_all(b"partial")?;
                if swap_temp {
                    swapped = fs::read_dir(&dir.path)?
                        .flatten()
                        .find(|e| e.path() != out)
                        .unwrap()
                        .path();
                }
                fs::remove_file(&swapped)?;
                symlink("unrelated", &swapped)?;
                if fail {
                    return Err(io::Error::other("simulated disk full"));
                }
                Ok(())
            });
            assert!(result.is_err());
            assert_eq!(fs::read_link(&swapped).unwrap(), Path::new("unrelated"));
            if swap_temp {
                assert_eq!(fs::read(&out).unwrap(), b"initial");
            }
        }
    }
}
