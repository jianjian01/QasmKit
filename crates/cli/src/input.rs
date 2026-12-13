//! Bounded UTF-8 input loading and canonical root-file identity resolution.

use crate::fs::Directory;
use std::fmt;
use std::fs;
use std::io::{self, Read};
use std::path::{Path, PathBuf};

use crate::error::ExitStatus;

/// Default maximum size (64 MiB) for each root file or stdin buffer.
pub const DEFAULT_MAX_ROOT_BYTES: usize = 64 * 1024 * 1024;

/// Display name used when reading circuit source from standard input (`-`).
pub const STDIN_DISPLAY_NAME: &str = "<stdin>";

const READ_CHUNK_BYTES: usize = 16 * 1024;
const MAX_INITIAL_RESERVE_BYTES: usize = 1024 * 1024;

/// Raw input operand parsed from the command line.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum InputSpec {
    /// Regular file path on the local filesystem.
    File(PathBuf),
    /// Explicit standard input (`-`).
    Stdin,
}

impl InputSpec {
    /// Returns the human-facing input display name (`<stdin>` or lossy path) for
    /// error reporting and JSON results before file loading completes.
    pub fn display_name(&self) -> String {
        match self {
            Self::Stdin => STDIN_DISPLAY_NAME.to_owned(),
            Self::File(path) => path.to_string_lossy().into_owned(),
        }
    }
}

/// Loaded root source together with separated display name and canonical identity.
#[derive(Clone, Debug)]
pub struct LoadedInput {
    /// User-facing path (or `<stdin>`) stored in `SourceMap` for diagnostics.
    pub display_name: String,
    /// Stable canonical path identity passed to `analyze_with_root_id` (empty for stdin).
    pub root_id: String,
    /// Canonical filesystem path of a file input (`None` for stdin), used to prevent
    /// `-o`/`--output` from overwriting the input file itself.
    pub canonical_path: Option<PathBuf>,
    /// Canonical parent directory of a file input (`None` for stdin).
    pub root_canonical_dir: Option<Directory>,
    /// User-facing parent directory of a file input (`None` for stdin).
    pub root_display_dir: Option<PathBuf>,
    /// Full UTF-8 source text.
    pub source: String,
}

/// Low-level failure returned by [`read_bounded_utf8`].
#[derive(Debug)]
pub enum ReadBoundedError {
    /// Input exceeded the configured byte limit.
    TooLarge {
        /// Configured byte limit.
        limit: usize,
        /// Known file size from metadata when rejected before reading.
        actual: Option<u64>,
    },
    /// Fallible buffer reservation failed.
    AllocationFailed,
    /// Input bytes are not valid UTF-8.
    InvalidUtf8(std::str::Utf8Error),
    /// Underlying I/O read failure.
    Io(io::Error),
}

/// Reads UTF-8 text from `reader` in bounded chunks, probing at most 1 byte past `max_bytes`.
///
/// Uses fallible `Vec::try_reserve` before every growth so untrusted or oversized
/// inputs fail cleanly without panicking or reading unbounded memory.
pub fn read_bounded_utf8(
    reader: &mut dyn Read,
    max_bytes: usize,
    size_hint: Option<u64>,
) -> Result<String, ReadBoundedError> {
    if let Some(actual) = size_hint
        && actual > max_bytes as u64
    {
        return Err(ReadBoundedError::TooLarge {
            limit: max_bytes,
            actual: Some(actual),
        });
    }

    let mut buf = Vec::new();
    if let Some(hint) = size_hint {
        let initial = usize::try_from(hint)
            .unwrap_or(max_bytes)
            .min(max_bytes)
            .min(MAX_INITIAL_RESERVE_BYTES);
        if initial > 0 {
            buf.try_reserve_exact(initial)
                .map_err(|_| ReadBoundedError::AllocationFailed)?;
        }
    }

    let mut chunk = [0u8; READ_CHUNK_BYTES];
    loop {
        // Probe at most one byte past `max_bytes` so an exact-limit input succeeds
        // while `max_bytes + 1` fails immediately without buffering the remainder.
        let remaining = max_bytes.saturating_sub(buf.len());
        let to_read = remaining.saturating_add(1).min(chunk.len());
        let read_len = match reader.read(&mut chunk[..to_read]) {
            Ok(0) => break,
            Ok(n) => n,
            Err(err) if err.kind() == io::ErrorKind::Interrupted => continue,
            Err(err) => return Err(ReadBoundedError::Io(err)),
        };

        let Some(next_len) = buf.len().checked_add(read_len) else {
            return Err(ReadBoundedError::TooLarge {
                limit: max_bytes,
                actual: None,
            });
        };
        if next_len > max_bytes {
            return Err(ReadBoundedError::TooLarge {
                limit: max_bytes,
                actual: None,
            });
        }

        buf.try_reserve(read_len)
            .map_err(|_| ReadBoundedError::AllocationFailed)?;
        buf.extend_from_slice(&chunk[..read_len]);
    }

    String::from_utf8(buf).map_err(|err| ReadBoundedError::InvalidUtf8(err.utf8_error()))
}

/// Failure while loading a root input from disk or standard input.
#[derive(Debug)]
pub enum InputError {
    /// Host filesystem or stream I/O error.
    Io {
        /// Display name of the input.
        display: String,
        /// Underlying OS I/O error.
        source: io::Error,
    },
    /// Path exists on disk but is not a regular file (for example, a directory or FIFO).
    NotRegularFile {
        /// Display name of the input.
        display: String,
    },
    /// Input path or its canonical path cannot be represented losslessly as UTF-8.
    NonUtf8Path {
        /// Lossy preview for error reporting.
        display: String,
    },
    /// File or stdin contents are not valid UTF-8.
    InvalidUtf8 {
        /// Display name of the input.
        display: String,
        /// UTF-8 decoding error details.
        source: std::str::Utf8Error,
    },
    /// Input size exceeds the configured root byte budget.
    TooLarge {
        /// Display name of the input.
        display: String,
        /// Configured byte limit.
        limit: usize,
        /// Known file size if rejected via metadata.
        actual: Option<u64>,
    },
    /// Fallible buffer allocation failed while reading the input.
    AllocationFailed {
        /// Display name of the input.
        display: String,
    },
}

impl InputError {
    /// Returns the CLI [`ExitStatus`] corresponding to this input failure.
    pub const fn exit_status(&self) -> ExitStatus {
        match self {
            Self::Io { .. } | Self::NotRegularFile { .. } | Self::NonUtf8Path { .. } => {
                ExitStatus::Io
            }
            Self::InvalidUtf8 { .. } => ExitStatus::Processing,
            Self::TooLarge { .. } | Self::AllocationFailed { .. } => ExitStatus::ResourceLimit,
        }
    }
}

impl fmt::Display for InputError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io { display, source } => write!(f, "cannot read `{display}`: {source}"),
            Self::NotRegularFile { display } => write!(f, "`{display}` is not a regular file"),
            Self::NonUtf8Path { display } => write!(
                f,
                "path `{display}` cannot be represented losslessly as UTF-8"
            ),
            Self::InvalidUtf8 { display, source } => {
                write!(f, "`{display}` is not valid UTF-8: {source}")
            }
            Self::TooLarge {
                display,
                limit,
                actual: Some(bytes),
            } => write!(
                f,
                "input `{display}` ({bytes} bytes) exceeds root input limit of {limit} bytes"
            ),
            Self::TooLarge {
                display,
                limit,
                actual: None,
            } => write!(
                f,
                "input `{display}` exceeds root input limit of {limit} bytes"
            ),
            Self::AllocationFailed { display } => {
                write!(f, "failed to allocate input buffer for `{display}`")
            }
        }
    }
}

impl std::error::Error for InputError {}

/// Loads one root input from either a regular disk file or `stdin` under `max_bytes`.
pub fn load_input(
    spec: &InputSpec,
    stdin: &mut dyn Read,
    max_bytes: usize,
) -> Result<LoadedInput, InputError> {
    match spec {
        InputSpec::Stdin => {
            let source = read_bounded_utf8(stdin, max_bytes, None)
                .map_err(|err| map_read_error(STDIN_DISPLAY_NAME.to_owned(), err))?;
            Ok(LoadedInput {
                display_name: STDIN_DISPLAY_NAME.to_owned(),
                root_id: String::new(),
                canonical_path: None,
                root_canonical_dir: None,
                root_display_dir: None,
                source,
            })
        }
        InputSpec::File(path) => load_file_input(path, max_bytes),
    }
}

fn load_file_input(path: &Path, max_bytes: usize) -> Result<LoadedInput, InputError> {
    let Some(display_name) = path.to_str() else {
        return Err(InputError::NonUtf8Path {
            display: path.to_string_lossy().into_owned(),
        });
    };

    let io_error = |source| InputError::Io {
        display: display_name.to_owned(),
        source,
    };
    let selected = fs::metadata(path).map_err(io_error)?;
    if !selected.is_file() {
        return Err(InputError::NotRegularFile {
            display: display_name.to_owned(),
        });
    }
    let canonical = fs::canonicalize(path).map_err(io_error)?;
    let parent = canonical
        .parent()
        .ok_or_else(|| InputError::NotRegularFile {
            display: display_name.to_owned(),
        })?;
    let directory = Directory::open(parent).map_err(io_error)?;
    let mut file = directory.open_file(&canonical).map_err(io_error)?;
    #[cfg(unix)]
    crate::fs::verify_identity(&file, &selected).map_err(io_error)?;
    let meta = file.metadata().map_err(io_error)?;
    if !meta.is_file() {
        return Err(InputError::NotRegularFile {
            display: display_name.to_owned(),
        });
    }
    let Some(root_id) = canonical.to_str() else {
        return Err(InputError::NonUtf8Path {
            display: display_name.to_owned(),
        });
    };

    let source = read_bounded_utf8(&mut file, max_bytes, Some(meta.len()))
        .map_err(|err| map_read_error(display_name.to_owned(), err))?;

    Ok(LoadedInput {
        display_name: display_name.to_owned(),
        root_id: root_id.to_owned(),
        root_canonical_dir: Some(directory),
        canonical_path: Some(canonical),
        root_display_dir: path.parent().map(Path::to_path_buf),
        source,
    })
}

fn map_read_error(display: String, err: ReadBoundedError) -> InputError {
    match err {
        ReadBoundedError::TooLarge { limit, actual } => InputError::TooLarge {
            display,
            limit,
            actual,
        },
        ReadBoundedError::AllocationFailed => InputError::AllocationFailed { display },
        ReadBoundedError::InvalidUtf8(source) => InputError::InvalidUtf8 { display, source },
        ReadBoundedError::Io(source) => InputError::Io { display, source },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    struct CountingReader<'a> {
        data: &'a [u8],
        pos: usize,
        bytes_read: usize,
    }

    impl Read for CountingReader<'_> {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            let remaining = &self.data[self.pos..];
            let n = remaining.len().min(buf.len());
            buf[..n].copy_from_slice(&remaining[..n]);
            self.pos += n;
            self.bytes_read += n;
            Ok(n)
        }
    }

    #[test]
    fn read_bounded_accepts_exact_limit_and_probes_at_most_one_extra_byte() {
        let mut exact = Cursor::new(b"abcde");
        assert_eq!(read_bounded_utf8(&mut exact, 5, None).unwrap(), "abcde");

        let payload = vec![b'a'; 1024];
        let mut over = CountingReader {
            data: &payload,
            pos: 0,
            bytes_read: 0,
        };
        let err = read_bounded_utf8(&mut over, 5, None).unwrap_err();
        assert!(matches!(
            err,
            ReadBoundedError::TooLarge {
                limit: 5,
                actual: None
            }
        ));
        assert_eq!(over.bytes_read, 6);
    }

    #[test]
    fn read_bounded_reports_invalid_utf8_as_processing_error() {
        let mut bad = Cursor::new([0xffu8, 0xfe]);
        let err = load_input(&InputSpec::Stdin, &mut bad, 64).unwrap_err();
        assert_eq!(err.exit_status(), ExitStatus::Processing);
        assert!(err.to_string().contains("not valid UTF-8"), "{err}");
    }

    #[test]
    fn load_input_rejects_directories() {
        let dir = std::env::temp_dir();
        let mut empty = Cursor::new(Vec::<u8>::new());
        let err = load_input(&InputSpec::File(dir), &mut empty, 64).unwrap_err();
        assert_eq!(err.exit_status(), ExitStatus::Io);
        assert!(err.to_string().contains("not a regular file"), "{err}");
    }

    #[cfg(unix)]
    #[test]
    fn load_input_rejects_non_utf8_path_without_lossy_merging() {
        use std::ffi::OsString;
        use std::os::unix::ffi::OsStringExt;

        let bad_path = PathBuf::from(OsString::from_vec(vec![b'f', 0xff, b'.', b'q']));
        let mut empty = Cursor::new(Vec::<u8>::new());
        let err = load_input(&InputSpec::File(bad_path), &mut empty, 64).unwrap_err();
        assert_eq!(err.exit_status(), ExitStatus::Io);
        assert!(err.to_string().contains("UTF-8"), "{err}");
    }
}
