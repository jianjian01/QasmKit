//! Filesystem-backed `IncludeResolver` with containment and remaining-byte budgets.

use crate::fs::Directory;
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::fmt;
use std::fs;
use std::io;
use std::path::{Component, Path, PathBuf};

use qasmkit_common::{IncludeError, IncludeResolver, ResolvedInclude};

use crate::input::{ReadBoundedError, read_bounded_utf8};

/// Validated `-I` / `--include-dir` search directory pairing display and canonical paths.
#[derive(Clone, Debug)]
pub struct IncludeSearchDir {
    /// User-supplied path used for human-facing diagnostic display names.
    pub display: PathBuf,
    /// Canonicalized directory path used for lookup and containment checks.
    pub directory: Directory,
}

/// Failure while validating an explicit `-I` / `--include-dir` directory.
#[derive(Debug)]
pub enum IncludeDirError {
    /// Host I/O error accessing or canonicalizing the directory.
    Io {
        /// Display path.
        display: String,
        /// Underlying OS I/O error.
        source: io::Error,
    },
    /// Path exists but is not a directory.
    NotDirectory {
        /// Display path.
        display: String,
    },
    /// Path or its canonical form cannot be represented losslessly as UTF-8.
    NonUtf8Path {
        /// Lossy preview for error reporting.
        display: String,
    },
}

impl fmt::Display for IncludeDirError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io { display, source } => {
                write!(f, "cannot access include directory `{display}`: {source}")
            }
            Self::NotDirectory { display } => {
                write!(f, "include directory `{display}` is not a directory")
            }
            Self::NonUtf8Path { display } => write!(
                f,
                "include directory `{display}` cannot be represented losslessly as UTF-8"
            ),
        }
    }
}

impl std::error::Error for IncludeDirError {}

/// Validates and canonicalizes `-I` directories in CLI order.
pub fn resolve_include_dirs(dirs: &[PathBuf]) -> Result<Vec<IncludeSearchDir>, IncludeDirError> {
    let mut resolved = Vec::with_capacity(dirs.len());
    for dir in dirs {
        let Some(display_str) = dir.to_str() else {
            return Err(IncludeDirError::NonUtf8Path {
                display: dir.to_string_lossy().into_owned(),
            });
        };
        let meta = fs::metadata(dir).map_err(|source| IncludeDirError::Io {
            display: display_str.to_owned(),
            source,
        })?;
        if !meta.is_dir() {
            return Err(IncludeDirError::NotDirectory {
                display: display_str.to_owned(),
            });
        }
        let canonical = fs::canonicalize(dir).map_err(|source| IncludeDirError::Io {
            display: display_str.to_owned(),
            source,
        })?;
        if canonical.to_str().is_none() {
            return Err(IncludeDirError::NonUtf8Path {
                display: display_str.to_owned(),
            });
        }
        let io_error = |source| IncludeDirError::Io {
            display: display_str.to_owned(),
            source,
        };
        let directory = Directory::open(&canonical).map_err(io_error)?;
        #[cfg(unix)]
        directory.verify(&meta).map_err(io_error)?;
        resolved.push(IncludeSearchDir {
            display: dir.clone(),
            directory,
        });
    }
    Ok(resolved)
}

/// Per-root-file disk [`IncludeResolver`] enforcing relative paths, root containment,
/// regular-file checks, non-lossy UTF-8 identities, and remaining resolved byte budgets.
pub struct DiskIncludeResolver {
    allowed_roots: Vec<Directory>,
    search_dirs: Vec<IncludeSearchDir>,
    requester_dirs: RefCell<HashMap<String, (PathBuf, PathBuf)>>,
    max_resolved_bytes: usize,
    remaining_bytes: Cell<usize>,
    budget_exceeded: Cell<bool>,
}

impl DiskIncludeResolver {
    /// Creates an isolated disk resolver for one root input.
    ///
    /// For stdin inputs, pass `root_id = ""` and `root_canonical_dir = None` so no
    /// implicit directory is searched while nested files still resolve relative to
    /// their own directories.
    pub fn new(
        root_id: &str,
        root_canonical_dir: Option<&Directory>,
        root_display_dir: Option<&Path>,
        search_dirs: &[IncludeSearchDir],
        max_resolved_bytes: usize,
    ) -> Self {
        let mut allowed_roots = Vec::with_capacity(search_dirs.len() + 1);
        if let Some(root_dir) = root_canonical_dir {
            allowed_roots.push(root_dir.clone());
        }
        for dir in search_dirs {
            if !allowed_roots
                .iter()
                .any(|existing| existing.canonical == dir.directory.canonical)
            {
                allowed_roots.push(dir.directory.clone());
            }
        }

        let mut requester_dirs = HashMap::new();
        if !root_id.is_empty()
            && let Some(canonical_dir) = root_canonical_dir
        {
            let display_dir = root_display_dir.map(Path::to_path_buf).unwrap_or_default();
            requester_dirs.insert(
                root_id.to_owned(),
                (canonical_dir.canonical.clone(), display_dir),
            );
        }

        Self {
            allowed_roots,
            search_dirs: search_dirs.to_vec(),
            requester_dirs: RefCell::new(requester_dirs),
            max_resolved_bytes,
            remaining_bytes: Cell::new(max_resolved_bytes),
            budget_exceeded: Cell::new(false),
        }
    }

    /// Returns `true` if this resolver aborted a read due to remaining-byte budget
    /// exhaustion or fallible allocation failure (mapped to CLI exit code `4`).
    pub fn budget_exceeded(&self) -> bool {
        self.budget_exceeded.get()
    }

    fn try_candidate(
        &self,
        raw_path: &str,
        rel_path: &Path,
        canonical_base: &Path,
        display_base: &Path,
    ) -> Result<Option<ResolvedInclude>, IncludeError> {
        let candidate = canonical_base.join(rel_path);
        // Preserve ".." after symlinks. Lexical cancellation can name a different file.
        let display_path = display_base.join(rel_path);

        match fs::symlink_metadata(&candidate) {
            Ok(_) => {}
            Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(err) => return Err(map_fs_error(raw_path, err)),
        }

        let canonical = match fs::canonicalize(&candidate) {
            Ok(path) => path,
            Err(err) if err.kind() == io::ErrorKind::NotFound => {
                return Err(IncludeError::Other {
                    path: raw_path.to_owned(),
                    detail: format!("broken symbolic link: {err}"),
                });
            }
            Err(err) => return Err(map_fs_error(raw_path, err)),
        };

        let Some(root) = self
            .allowed_roots
            .iter()
            .find(|root| canonical.starts_with(&root.canonical))
        else {
            return Err(IncludeError::PermissionDenied {
                path: raw_path.to_owned(),
                detail: "escapes allowed include roots; pass -I <dir> to allow".to_owned(),
            });
        };

        let Some(canonical_id) = canonical.to_str() else {
            return Err(IncludeError::InvalidPath {
                path: raw_path.to_owned(),
                detail: "resolved path is not valid UTF-8".to_owned(),
            });
        };

        // A requester that is itself a symlink may have a different
        // display parent from the directory used for nested includes.
        let display_path = if display_path.canonicalize().as_ref().ok() == Some(&canonical) {
            display_path
        } else {
            std::env::current_dir()
                .ok()
                .and_then(|cwd| canonical.strip_prefix(cwd).ok())
                .unwrap_or(&canonical)
                .to_owned()
        };
        let display_name = display_path.to_str().unwrap_or(canonical_id).to_owned();

        let mut file = root
            .open_file(&canonical)
            .map_err(|err| map_fs_error(raw_path, err))?;
        let meta = file.metadata().map_err(|err| map_fs_error(raw_path, err))?;
        if !meta.is_file() {
            return Err(IncludeError::Other {
                path: raw_path.to_owned(),
                detail: "target is not a regular file".to_owned(),
            });
        }

        let budget = self.remaining_bytes.get();
        // Charge every successful read, including a partial read followed by
        // an I/O error, an allocation failure or invalid UTF-8.
        let mut metered = Metered {
            reader: &mut file,
            remaining: &self.remaining_bytes,
        };
        let content = match read_bounded_utf8(&mut metered, budget, Some(meta.len())) {
            Ok(text) => text,
            Err(ReadBoundedError::TooLarge { limit, actual }) => {
                self.budget_exceeded.set(true);
                let detail = match actual {
                    Some(bytes) => format!(
                        "exceeds include byte budget ({bytes} > {limit} of {} B)",
                        self.max_resolved_bytes
                    ),
                    None => format!(
                        "exceeds include byte budget (limit {limit} of {} B)",
                        self.max_resolved_bytes
                    ),
                };
                return Err(IncludeError::Other {
                    path: raw_path.to_owned(),
                    detail,
                });
            }
            Err(ReadBoundedError::AllocationFailed) => {
                self.budget_exceeded.set(true);
                return Err(IncludeError::Other {
                    path: raw_path.to_owned(),
                    detail: "failed to allocate include buffer".to_owned(),
                });
            }
            Err(ReadBoundedError::InvalidUtf8(err)) => {
                return Err(IncludeError::Other {
                    path: raw_path.to_owned(),
                    detail: format!("not valid UTF-8: {err}"),
                });
            }
            Err(ReadBoundedError::Io(err)) => {
                return Err(map_fs_error(raw_path, err));
            }
        };

        if let Some(child_canonical_dir) = canonical.parent() {
            let child_display_dir = display_path
                .parent()
                .map(Path::to_path_buf)
                .unwrap_or_default();
            self.requester_dirs.borrow_mut().insert(
                canonical_id.to_owned(),
                (child_canonical_dir.to_path_buf(), child_display_dir),
            );
        }

        Ok(Some(ResolvedInclude::new(
            canonical_id.to_owned(),
            display_name,
            content,
        )))
    }
}

impl IncludeResolver for DiskIncludeResolver {
    fn resolve(
        &self,
        path: &str,
        requester_id: Option<&str>,
    ) -> Result<ResolvedInclude, IncludeError> {
        if path.is_empty() {
            return Err(IncludeError::InvalidPath {
                path: path.to_owned(),
                detail: "include path must not be empty".to_owned(),
            });
        }
        if path.contains('\0') {
            return Err(IncludeError::InvalidPath {
                path: path.to_owned(),
                detail: "include path must not contain a NUL byte".to_owned(),
            });
        }

        let rel_path = Path::new(path);
        if !is_relative_include_path(rel_path) {
            return Err(IncludeError::InvalidPath {
                path: path.to_owned(),
                detail: "only relative paths allowed; pass -I <dir>".to_owned(),
            });
        }

        // 1. Search the requesting file's own directory first, when known.
        let requester_entry =
            requester_id.and_then(|id| self.requester_dirs.borrow().get(id).cloned());
        if let Some((canonical_base, display_base)) = requester_entry
            && let Some(found) =
                self.try_candidate(path, rel_path, &canonical_base, &display_base)?
        {
            return Ok(found);
        }

        // 2. Search `-I` directories in CLI order.
        for dir in &self.search_dirs {
            if let Some(found) =
                self.try_candidate(path, rel_path, &dir.directory.canonical, &dir.display)?
            {
                return Ok(found);
            }
        }

        Err(IncludeError::NotFound {
            path: path.to_owned(),
        })
    }
}

fn is_relative_include_path(path: &Path) -> bool {
    if path.is_absolute() || path.has_root() {
        return false;
    }
    !path
        .components()
        .any(|c| matches!(c, Component::Prefix(_) | Component::RootDir))
}

struct Metered<'a> {
    reader: &'a mut dyn io::Read,
    remaining: &'a Cell<usize>,
}

impl io::Read for Metered<'_> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        let count = self.reader.read(buffer)?;
        self.remaining
            .set(self.remaining.get().saturating_sub(count));
        Ok(count)
    }
}

fn map_fs_error(raw_path: &str, err: io::Error) -> IncludeError {
    if err.kind() == io::ErrorKind::PermissionDenied {
        IncludeError::PermissionDenied {
            path: raw_path.to_owned(),
            detail: err.to_string(),
        }
    } else {
        IncludeError::Other {
            path: raw_path.to_owned(),
            detail: err.to_string(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    static NEXT_ID: AtomicU64 = AtomicU64::new(0);

    struct TestDir {
        path: PathBuf,
    }

    impl TestDir {
        fn new(tag: &str) -> Self {
            let seq = NEXT_ID.fetch_add(1, Ordering::Relaxed);
            let path = std::env::temp_dir().join(format!(
                "qasmkit-cli-inc-{tag}-{}-{seq}",
                std::process::id()
            ));
            fs::create_dir_all(&path).expect("create test dir");
            Self { path }
        }
    }

    impl Drop for TestDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.path);
        }
    }

    #[test]
    fn resolves_requester_dir_before_include_dirs_and_nested_relative_from_stdin() {
        let root = TestDir::new("order");
        let root_dir = root.path.join("root");
        let inc1 = root.path.join("inc1");
        let inc2 = root.path.join("inc2");
        fs::create_dir_all(inc1.join("sub")).unwrap();
        fs::create_dir_all(&root_dir).unwrap();
        fs::create_dir_all(&inc2).unwrap();

        fs::write(root_dir.join("dup.inc"), "// from root").unwrap();
        fs::write(inc1.join("dup.inc"), "// from inc1").unwrap();
        fs::write(inc2.join("dup.inc"), "// from inc2").unwrap();
        fs::write(inc1.join("sub/a.inc"), "// sub a").unwrap();
        fs::write(inc1.join("sub/b.inc"), "// sub b").unwrap();
        fs::write(inc2.join("b.inc"), "// inc2 b").unwrap();

        let search_dirs = resolve_include_dirs(&[inc1.clone(), inc2.clone()]).unwrap();
        let canonical_root_dir = fs::canonicalize(&root_dir).unwrap();
        let root_file_id = canonical_root_dir.join("main.qasm");
        let root_id_str = root_file_id.to_str().unwrap();

        // Requester dir wins over -I dirs.
        let resolver = DiskIncludeResolver::new(
            root_id_str,
            Some(&Directory::open(&canonical_root_dir).unwrap()),
            Some(Path::new("root")),
            &search_dirs,
            1024,
        );
        let hit = resolver.resolve("dup.inc", Some(root_id_str)).unwrap();
        assert_eq!(hit.content, "// from root");

        // Stdin has no implicit root dir, so -I order applies, and nested files still resolve relative to themselves.
        let stdin_resolver = DiskIncludeResolver::new("", None, None, &search_dirs, 1024);
        let from_inc1 = stdin_resolver.resolve("dup.inc", Some("")).unwrap();
        assert_eq!(from_inc1.content, "// from inc1");
        let sub_a = stdin_resolver.resolve("sub/a.inc", Some("")).unwrap();
        let sub_b = stdin_resolver.resolve("b.inc", Some(&sub_a.id)).unwrap();
        assert_eq!(sub_b.content, "// sub b");
    }

    #[test]
    fn rejects_absolute_paths_and_parent_or_sibling_escapes_with_hint() {
        let root = TestDir::new("escape");
        let proj = root.path.join("proj");
        let proj_evil = root.path.join("proj_evil");
        fs::create_dir_all(&proj).unwrap();
        fs::create_dir_all(&proj_evil).unwrap();
        fs::write(proj_evil.join("secret.inc"), "// outside").unwrap();

        let canonical_proj = fs::canonicalize(&proj).unwrap();
        let root_id = canonical_proj.join("main.qasm");
        let root_id_str = root_id.to_str().unwrap();

        let resolver = DiskIncludeResolver::new(
            root_id_str,
            Some(&Directory::open(&canonical_proj).unwrap()),
            Some(Path::new("proj")),
            &[],
            1024,
        );

        let abs = resolver
            .resolve(
                proj_evil.join("secret.inc").to_str().unwrap(),
                Some(root_id_str),
            )
            .unwrap_err();
        assert!(matches!(abs, IncludeError::InvalidPath { .. }), "{abs:?}");

        let escaped = resolver
            .resolve("../proj_evil/secret.inc", Some(root_id_str))
            .unwrap_err();
        assert!(
            matches!(escaped, IncludeError::PermissionDenied { ref detail, .. } if detail.contains("-I <dir>")),
            "{escaped:?}"
        );

        // Explicitly allowing `proj_evil` via `-I` admits the same path via union containment.
        let allowed_dirs = resolve_include_dirs(&[proj_evil]).unwrap();
        let allowed_resolver = DiskIncludeResolver::new(
            root_id_str,
            Some(&Directory::open(&canonical_proj).unwrap()),
            Some(Path::new("proj")),
            &allowed_dirs,
            1024,
        );
        let ok = allowed_resolver
            .resolve("../proj_evil/secret.inc", Some(root_id_str))
            .unwrap();
        assert_eq!(ok.content, "// outside");
    }

    #[cfg(unix)]
    #[test]
    fn rejects_symlink_escape_outside_allowed_roots() {
        use std::os::unix::fs::symlink;

        let root = TestDir::new("symlink");
        let proj = root.path.join("proj");
        let outside = root.path.join("outside");
        fs::create_dir_all(&proj).unwrap();
        fs::create_dir_all(&outside).unwrap();
        fs::write(outside.join("secret.inc"), "// secret").unwrap();
        symlink(outside.join("secret.inc"), proj.join("link.inc")).unwrap();

        let canonical_proj = fs::canonicalize(&proj).unwrap();
        let root_id = canonical_proj.join("main.qasm");
        let root_id_str = root_id.to_str().unwrap();

        let resolver = DiskIncludeResolver::new(
            root_id_str,
            Some(&Directory::open(&canonical_proj).unwrap()),
            Some(Path::new("proj")),
            &[],
            1024,
        );
        let err = resolver.resolve("link.inc", Some(root_id_str)).unwrap_err();
        assert!(
            matches!(err, IncludeError::PermissionDenied { ref detail, .. } if detail.contains("-I <dir>")),
            "{err:?}"
        );
    }

    #[test]
    fn remaining_byte_budget_flags_exact_vs_over_limit() {
        let root = TestDir::new("budget");
        fs::write(root.path.join("five.inc"), "12345").unwrap();
        fs::write(root.path.join("six.inc"), "123456").unwrap();

        let canonical_root = fs::canonicalize(&root.path).unwrap();
        let root_id = canonical_root.join("main.qasm");
        let root_id_str = root_id.to_str().unwrap();

        let exact = DiskIncludeResolver::new(
            root_id_str,
            Some(&Directory::open(&canonical_root).unwrap()),
            Some(&root.path),
            &[],
            5,
        );
        assert_eq!(
            exact
                .resolve("five.inc", Some(root_id_str))
                .unwrap()
                .content,
            "12345"
        );
        assert!(!exact.budget_exceeded());
        // Remaining budget is now 0; reading even 5 more bytes trips budget_exceeded.
        assert!(exact.resolve("five.inc", Some(root_id_str)).is_err());
        assert!(exact.budget_exceeded());

        let over = DiskIncludeResolver::new(
            root_id_str,
            Some(&Directory::open(&canonical_root).unwrap()),
            Some(&root.path),
            &[],
            5,
        );
        assert!(over.resolve("six.inc", Some(root_id_str)).is_err());
        assert!(over.budget_exceeded());
    }

    #[test]
    fn partial_io_error_still_debits_bytes() {
        use io::Read;
        struct Fail;
        impl Read for Fail {
            fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
                Err(io::Error::other("simulated failure"))
            }
        }
        let remaining = Cell::new(8);
        let mut reader = b"abc".as_slice().chain(Fail);
        let mut metered = Metered {
            reader: &mut reader,
            remaining: &remaining,
        };
        assert!(matches!(
            read_bounded_utf8(&mut metered, 8, None),
            Err(ReadBoundedError::Io(_))
        ));
        assert_eq!(remaining.get(), 5);
    }

    #[cfg(unix)]
    #[test]
    fn swapped_directories_and_symlink_leaves_cannot_redirect_reads() {
        use std::os::unix::fs::symlink;
        let root = TestDir::new("pinned");
        let base = root.path.canonicalize().unwrap();
        let allowed = base.join("allowed");
        let outside = base.join("outside");
        fs::create_dir_all(allowed.join("child")).unwrap();
        fs::create_dir_all(outside.join("child")).unwrap();
        fs::write(outside.join("child/x"), "private").unwrap();
        let directory = Directory::open(&allowed).unwrap();
        let candidate = allowed.join("child/x");
        fs::write(&candidate, "safe").unwrap();
        let canonical = candidate.canonicalize().unwrap();
        fs::remove_file(&candidate).unwrap();
        symlink(outside.join("child/x"), &candidate).unwrap();
        assert!(directory.open_file(&canonical).is_err());
        fs::rename(allowed.join("child"), allowed.join("moved")).unwrap();
        symlink(outside.join("child"), allowed.join("child")).unwrap();
        assert!(directory.open_file(&canonical).is_err());
        fs::rename(&allowed, base.join("original")).unwrap();
        fs::rename(&outside, &allowed).unwrap();
        assert!(directory.open_file(&canonical).is_err());
    }
}
