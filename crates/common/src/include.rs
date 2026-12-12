//! `include` resolution abstraction with stable canonical file identity.
//!
//! Frontends never touch the file system directly; callers inject an
//! [`IncludeResolver`] instead (which keeps WASM and sandboxed hosts working).

use std::collections::BTreeMap;
use std::error::Error;
use std::fmt;

/// Failure to resolve an include target.
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum IncludeError {
    /// The target file does not exist in this resolver.
    NotFound {
        /// Requested include path as written by the caller.
        path: String,
    },
    /// Access to the target file was denied by policy or host permissions.
    PermissionDenied {
        /// Requested include path as written by the caller.
        path: String,
        /// Human-readable reason for the denial.
        detail: String,
    },
    /// The requested path is malformed (for example, empty or containing NUL).
    InvalidPath {
        /// Requested include path as written by the caller.
        path: String,
        /// Human-readable explanation of why the path is invalid.
        detail: String,
    },
    /// Any other host or I/O failure while reading the target file.
    Other {
        /// Requested include path as written by the caller.
        path: String,
        /// Human-readable error detail.
        detail: String,
    },
}

impl IncludeError {
    /// Returns the requested path as written by the caller.
    pub fn path(&self) -> &str {
        match self {
            Self::NotFound { path }
            | Self::PermissionDenied { path, .. }
            | Self::InvalidPath { path, .. }
            | Self::Other { path, .. } => path,
        }
    }
}

impl fmt::Display for IncludeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotFound { path } => write!(f, "file `{path}` not found"),
            Self::PermissionDenied { path, detail } => {
                write!(f, "permission denied for `{path}`: {detail}")
            }
            Self::InvalidPath { path, detail } => write!(f, "invalid path `{path}`: {detail}"),
            Self::Other { path, detail } => write!(f, "cannot read `{path}`: {detail}"),
        }
    }
}

impl Error for IncludeError {}

/// Result of resolving an include target with stable canonical identity.
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ResolvedInclude {
    /// Stable canonical file identity used for cycle detection, deduplication,
    /// and caching (e.g. canonical path, normalized virtual URI, or `builtin:...`).
    /// Must map deterministically to the same logical file within one expansion.
    pub id: String,
    /// Human-facing name stored in `SourceFile` for diagnostic display.
    pub display_name: String,
    /// Full UTF-8 source text of the included file.
    pub content: String,
}

impl ResolvedInclude {
    /// Creates a resolved include.
    pub fn new(
        id: impl Into<String>,
        display_name: impl Into<String>,
        content: impl Into<String>,
    ) -> Self {
        Self {
            id: id.into(),
            display_name: display_name.into(),
            content: content.into(),
        }
    }
}

/// Resolves `include` targets into source text with a stable identity.
///
/// Not required to be `Send + Sync`, so single-threaded hosts may wrap `Rc` /
/// `RefCell` state. [`NoopIncludeResolver`] and [`MemoryIncludeResolver`] are
/// `Send + Sync`; [`ChainIncludeResolver`] stores `dyn IncludeResolver` trait
/// objects without a `Send + Sync` bound so it can compose single-threaded
/// resolvers.
pub trait IncludeResolver {
    /// Resolves `path` requested from the file identified by `requester_id`
    /// (the canonical `id` of the including file, if known).
    fn resolve(
        &self,
        path: &str,
        requester_id: Option<&str>,
    ) -> Result<ResolvedInclude, IncludeError>;
}

impl<T: IncludeResolver + ?Sized> IncludeResolver for &T {
    fn resolve(
        &self,
        path: &str,
        requester_id: Option<&str>,
    ) -> Result<ResolvedInclude, IncludeError> {
        (**self).resolve(path, requester_id)
    }
}

impl<T: IncludeResolver + ?Sized> IncludeResolver for Box<T> {
    fn resolve(
        &self,
        path: &str,
        requester_id: Option<&str>,
    ) -> Result<ResolvedInclude, IncludeError> {
        (**self).resolve(path, requester_id)
    }
}

/// Resolver that never finds anything.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
pub struct NoopIncludeResolver;

impl IncludeResolver for NoopIncludeResolver {
    fn resolve(&self, path: &str, _: Option<&str>) -> Result<ResolvedInclude, IncludeError> {
        Err(IncludeError::NotFound {
            path: path.to_owned(),
        })
    }
}

/// Deterministic in-memory resolver keyed by normalized `/`-separated paths.
///
/// For relative paths (neither starting with `/` nor carrying a `scheme://`
/// URI prefix), lookup first tries `path` relative to the requester's directory
/// (taken from `requester_id`). Bare relative paths (such as `lib/part.inc`)
/// then fall back to `path` as given; relative paths containing any `.` or `..`
/// segment (such as `./part.inc`, `../part.inc`, or `x/../../part.inc`) do not
/// fall back to the root map when `requester_id` has a parent directory. This lookup order is a policy of
/// `MemoryIncludeResolver`; hosts wanting CWD-relative or search-path semantics
/// can implement [`IncludeResolver`] directly. Empty paths and paths containing
/// NUL (`\0`) bytes are rejected with [`IncludeError::InvalidPath`]. Keys are normalized by dropping redundant empty and `.` segments and
/// folding `..`, while preserving URI prefixes and trailing directory markers,
/// so `a.inc` and `./a.inc` resolve to the same entry without collapsing
/// empty paths, `.`, or trailing slashes onto file names.
///
/// # Examples
///
/// ```
/// use qasmkit_common::{IncludeResolver, MemoryIncludeResolver};
///
/// let mut resolver = MemoryIncludeResolver::new();
/// resolver.insert("lib/gates.inc", "gate my_x a { x a; }");
///
/// let hit = resolver.resolve("gates.inc", Some("lib/main.qasm")).unwrap();
/// assert_eq!(hit.id, "lib/gates.inc");
/// assert!(resolver.contains("./lib/gates.inc"));
/// ```
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MemoryIncludeResolver {
    files: BTreeMap<String, ResolvedInclude>,
}

impl MemoryIncludeResolver {
    /// Creates an empty resolver.
    pub fn new() -> Self {
        Self::default()
    }

    /// Registers `content` under `path`; the normalized path is used as both
    /// the canonical id and the display name.
    pub fn insert(&mut self, path: &str, content: impl Into<String>) -> &mut Self {
        let key = normalize_path(path);
        let resolved = ResolvedInclude::new(key.clone(), key.clone(), content);
        self.files.insert(key, resolved);
        self
    }

    /// Registers an explicit resolution for `request_path`, allowing several
    /// request paths to alias the same canonical id.
    pub fn insert_resolved(&mut self, request_path: &str, resolved: ResolvedInclude) -> &mut Self {
        self.files.insert(normalize_path(request_path), resolved);
        self
    }

    /// Looks up a registered entry directly by its normalized request path
    /// (without requester-relative fallback).
    pub fn get(&self, path: &str) -> Option<&ResolvedInclude> {
        self.files.get(&normalize_path(path))
    }

    /// Returns `true` if a file is registered under the normalized `path`.
    pub fn contains(&self, path: &str) -> bool {
        self.files.contains_key(&normalize_path(path))
    }

    /// Removes and returns the entry registered under the normalized `path`, if any.
    pub fn remove(&mut self, path: &str) -> Option<ResolvedInclude> {
        self.files.remove(&normalize_path(path))
    }

    /// Removes all registered entries.
    pub fn clear(&mut self) {
        self.files.clear();
    }

    /// Iterates over all `(normalized_key, entry)` pairs in deterministic sorted order.
    pub fn iter(&self) -> impl Iterator<Item = (&str, &ResolvedInclude)> {
        self.files.iter().map(|(k, v)| (k.as_str(), v))
    }

    /// Returns the number of registered request paths.
    pub fn len(&self) -> usize {
        self.files.len()
    }

    /// Returns `true` if nothing is registered.
    pub fn is_empty(&self) -> bool {
        self.files.is_empty()
    }
}

impl IncludeResolver for MemoryIncludeResolver {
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
        if !is_rooted(path)
            && let Some(dir) = requester_id.and_then(parent_dir)
        {
            if let Some(found) = self.files.get(&normalize_path(&format!("{dir}/{path}"))) {
                return Ok(found.clone());
            }
            if has_relative_dot_segment(path) {
                return Err(IncludeError::NotFound {
                    path: path.to_owned(),
                });
            }
        }
        self.files
            .get(&normalize_path(path))
            .cloned()
            .ok_or_else(|| IncludeError::NotFound {
                path: path.to_owned(),
            })
    }
}

fn has_relative_dot_segment(path: &str) -> bool {
    path.split('/').any(|seg| matches!(seg, "." | ".."))
}

/// Splits a hierarchical URI prefix (`scheme://authority`) from its path part.
/// Returns `("", path)` when `path` does not start with a valid RFC 3986 scheme.
fn split_uri_prefix(path: &str) -> (&str, &str) {
    let Some(scheme_end) = path.find("://") else {
        return ("", path);
    };
    let mut bytes = path[..scheme_end].bytes();
    let valid_scheme = bytes.next().is_some_and(|b| b.is_ascii_alphabetic())
        && bytes.all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'-' | b'.'));
    if !valid_scheme {
        return ("", path);
    }
    let after_slashes = &path[scheme_end + 3..];
    let authority_len = after_slashes.find('/').unwrap_or(after_slashes.len());
    let prefix_end = scheme_end + 3 + authority_len;
    (&path[..prefix_end], &path[prefix_end..])
}

/// Returns `true` if `path` is absolute or begins with a `scheme://` prefix.
fn is_rooted(path: &str) -> bool {
    let (prefix, rest) = split_uri_prefix(path);
    !prefix.is_empty() || rest.starts_with('/')
}

/// Returns the directory part of a `/`-separated path (or URI), if any.
fn parent_dir(path: &str) -> Option<&str> {
    let (prefix, rest) = split_uri_prefix(path);
    if rest.is_empty() {
        return None;
    }
    if rest.starts_with('/') && !rest[1..].contains('/') {
        return Some(&path[..prefix.len() + 1]);
    }
    let (dir, _) = rest.rsplit_once('/')?;
    if dir.is_empty() {
        return None;
    }
    Some(&path[..prefix.len() + dir.len()])
}

/// Normalizes a `/`-separated path (preserving any leading `scheme://authority`
/// prefix): drops redundant empty and `.` segments, folds `..` where possible,
/// and preserves directory markers so empty paths, `.`, and trailing slashes
/// do not collapse onto file names.
fn normalize_path(path: &str) -> String {
    let (prefix, rest) = split_uri_prefix(path);
    if rest.is_empty() {
        return prefix.to_owned();
    }
    let absolute = rest.starts_with('/');
    let is_dir = rest.ends_with('/') || matches!(rest.rsplit('/').next(), Some("." | ".."));
    let mut parts: Vec<&str> = Vec::new();
    for seg in rest.split('/') {
        match seg {
            "" | "." => {}
            ".." => match parts.last() {
                Some(&last) if last != ".." => {
                    parts.pop();
                }
                _ if absolute => {}
                _ => parts.push(".."),
            },
            other => parts.push(other),
        }
    }
    let mut out = String::with_capacity(path.len());
    out.push_str(prefix);
    if absolute {
        out.push('/');
    }
    if parts.is_empty() {
        if !absolute && is_dir {
            out.push('.');
        }
    } else {
        out.push_str(&parts.join("/"));
        if is_dir && parts.last() != Some(&"..") {
            out.push('/');
        }
    }
    out
}

/// Queries resolvers in registration order.
///
/// Falls through to the next resolver only on [`IncludeError::NotFound`];
/// any other error is returned immediately so real failures are not masked.
///
/// # Examples
///
/// ```
/// use qasmkit_common::{ChainIncludeResolver, IncludeResolver, MemoryIncludeResolver};
///
/// let mut primary = MemoryIncludeResolver::new();
/// primary.insert("a.inc", "// from primary");
///
/// let mut fallback = MemoryIncludeResolver::new();
/// fallback.insert("a.inc", "// from fallback");
/// fallback.insert("b.inc", "// only in fallback");
///
/// let chain = ChainIncludeResolver::new().with(&primary).with(&fallback);
/// assert_eq!(chain.len(), 2);
/// assert_eq!(chain.resolve("a.inc", None).unwrap().content, "// from primary");
/// assert_eq!(chain.resolve("b.inc", None).unwrap().content, "// only in fallback");
/// ```
#[derive(Default)]
pub struct ChainIncludeResolver<'a> {
    resolvers: Vec<Box<dyn IncludeResolver + 'a>>,
}

impl<'a> ChainIncludeResolver<'a> {
    /// Creates an empty chain (which resolves nothing).
    pub fn new() -> Self {
        Self {
            resolvers: Vec::new(),
        }
    }

    /// Appends a resolver; pass `&resolver` to borrow instead of moving.
    pub fn push(&mut self, resolver: impl IncludeResolver + 'a) -> &mut Self {
        self.resolvers.push(Box::new(resolver));
        self
    }

    /// Builder-style variant of [`ChainIncludeResolver::push`].
    pub fn with(mut self, resolver: impl IncludeResolver + 'a) -> Self {
        self.push(resolver);
        self
    }

    /// Removes all resolvers from this chain.
    pub fn clear(&mut self) {
        self.resolvers.clear();
    }

    /// Returns the number of chained resolvers.
    pub fn len(&self) -> usize {
        self.resolvers.len()
    }

    /// Returns `true` if the chain is empty.
    pub fn is_empty(&self) -> bool {
        self.resolvers.is_empty()
    }
}

impl fmt::Debug for ChainIncludeResolver<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ChainIncludeResolver")
            .field("len", &self.resolvers.len())
            .finish()
    }
}

impl IncludeResolver for ChainIncludeResolver<'_> {
    fn resolve(
        &self,
        path: &str,
        requester_id: Option<&str>,
    ) -> Result<ResolvedInclude, IncludeError> {
        for resolver in &self.resolvers {
            match resolver.resolve(path, requester_id) {
                Err(IncludeError::NotFound { .. }) => continue,
                other => return other,
            }
        }
        Err(IncludeError::NotFound {
            path: path.to_owned(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    fn assert_send_sync<T: Send + Sync>() {}

    #[test]
    fn builtin_resolvers_are_send_sync() {
        assert_send_sync::<NoopIncludeResolver>();
        assert_send_sync::<MemoryIncludeResolver>();
    }

    #[test]
    fn noop_is_not_found() {
        let err = NoopIncludeResolver.resolve("a.inc", None).unwrap_err();
        assert_eq!(
            err,
            IncludeError::NotFound {
                path: "a.inc".into()
            }
        );
        assert_eq!(err.path(), "a.inc");
        assert_eq!(err.to_string(), "file `a.inc` not found");
    }

    #[test]
    fn normalize() {
        assert_eq!(normalize_path("a.inc"), "a.inc");
        assert_eq!(normalize_path("./a.inc"), "a.inc");
        assert_eq!(normalize_path("x//./y/../a.inc"), "x/a.inc");
        assert_eq!(normalize_path("../a.inc"), "../a.inc");
        assert_eq!(normalize_path("/../a.inc"), "/a.inc");
        assert_eq!(normalize_path("/x/a.inc"), "/x/a.inc");
        assert_eq!(normalize_path(""), "");
        assert_eq!(normalize_path("."), ".");
        assert_eq!(normalize_path("./"), ".");
        assert_eq!(normalize_path(".."), "..");
        assert_eq!(normalize_path("a.inc/"), "a.inc/");
        assert_eq!(normalize_path("dir/."), "dir/");
        assert_eq!(normalize_path("dir/sub/.."), "dir/");
        assert_eq!(normalize_path("dir/.."), ".");
        assert_eq!(normalize_path("/"), "/");
        assert_eq!(normalize_path("file:///lib/q.inc"), "file:///lib/q.inc");
        assert_eq!(
            normalize_path("file:///../../lib/q.inc"),
            "file:///lib/q.inc"
        );
        assert_eq!(normalize_path("vfs://ws/dir/../q.inc"), "vfs://ws/q.inc");
        assert_eq!(normalize_path("vfs://ws/../../q.inc"), "vfs://ws/q.inc");
    }

    #[test]
    fn memory_absolute_uri_and_directory_paths() {
        let mut m = MemoryIncludeResolver::new();
        m.insert("dir_a/part.inc", "// rel")
            .insert("/part.inc", "// abs")
            .insert("dir_a", "// file named like dir")
            .insert("a.inc", "// file")
            .insert("file:///lib/q.inc", "// uri")
            .insert("file:///lib/sub.inc", "// uri sibling");

        assert_eq!(
            m.resolve("/part.inc", Some("dir_a/main.inc")).unwrap().id,
            "/part.inc"
        );
        assert!(matches!(
            m.resolve("/missing.inc", Some("dir_a/main.inc")),
            Err(IncludeError::NotFound { .. })
        ));
        for bad in [".", "./", "a.inc/"] {
            assert!(
                matches!(
                    m.resolve(bad, Some("dir_a/main.inc")),
                    Err(IncludeError::NotFound { .. })
                ),
                "expected `{bad}` not to match"
            );
        }
        m.insert("", "// empty").insert("a\0b.inc", "// nul");
        for invalid in ["", "a\0b.inc"] {
            assert!(
                matches!(
                    m.resolve(invalid, Some("dir_a/main.inc")),
                    Err(IncludeError::InvalidPath { .. })
                ),
                "expected `{invalid:?}` to be rejected as InvalidPath"
            );
        }
        // InvalidPath short-circuits ChainIncludeResolver instead of falling through.
        let fallback = Fixed(Ok(ResolvedInclude::new("x", "x", "")), Cell::new(0));
        let chain = ChainIncludeResolver::new().with(&m).with(&fallback);
        assert!(matches!(
            chain.resolve("", None),
            Err(IncludeError::InvalidPath { .. })
        ));
        assert!(matches!(
            chain.resolve("a\0b.inc", None),
            Err(IncludeError::InvalidPath { .. })
        ));
        assert_eq!(fallback.1.get(), 0);
        assert!(matches!(
            m.resolve("..", Some("dir_a/sub/main.inc")),
            Err(IncludeError::NotFound { .. })
        ));
        let uri = m
            .resolve("file:///lib/q.inc", Some("dir_a/main.inc"))
            .unwrap();
        assert_eq!(uri.id, "file:///lib/q.inc");
        assert_eq!(uri.display_name, "file:///lib/q.inc");
        assert_eq!(
            m.resolve("sub.inc", Some("file:///lib/q.inc")).unwrap().id,
            "file:///lib/sub.inc"
        );
        assert_eq!(parent_dir("file:///q.inc"), Some("file:///"));
        assert_eq!(parent_dir("vfs://ws"), None);
    }

    #[test]
    fn memory_aliases_share_id() {
        let mut m = MemoryIncludeResolver::new();
        m.insert("./a.inc", "gate g a { }");
        let a = m.resolve("a.inc", None).unwrap();
        let b = m.resolve("./a.inc", Some("main.qasm")).unwrap();
        assert_eq!(a.id, "a.inc");
        assert_eq!(a.display_name, "a.inc");
        assert_eq!(a, b);
        assert!(matches!(
            m.resolve("b.inc", None),
            Err(IncludeError::NotFound { .. })
        ));
    }

    #[test]
    fn memory_resolves_relative_to_requester() {
        let mut m = MemoryIncludeResolver::new();
        m.insert("dir_a/part.inc", "// a")
            .insert("dir_b/part.inc", "// b")
            .insert("part.inc", "// root");
        let a = m.resolve("part.inc", Some("dir_a/main.inc")).unwrap();
        let b = m.resolve("part.inc", Some("dir_b/main.inc")).unwrap();
        let root = m.resolve("part.inc", Some("main.qasm")).unwrap();
        assert_eq!(a.id, "dir_a/part.inc");
        assert_eq!(b.id, "dir_b/part.inc");
        assert_eq!(root.id, "part.inc");
        assert_eq!(
            m.resolve("../part.inc", Some("dir_a/x.inc")).unwrap().id,
            "part.inc"
        );
        // Bare paths fall back to the root map when absent beside the requester.
        m.insert("lib/only.inc", "");
        assert_eq!(
            m.resolve("lib/only.inc", Some("dir_a/x.inc")).unwrap().id,
            "lib/only.inc"
        );
        // Explicit `./` and `../` paths stay anchored to the requester's directory.
        assert_eq!(
            m.resolve("./part.inc", Some("dir_a/main.inc")).unwrap().id,
            "dir_a/part.inc"
        );
        assert!(matches!(
            m.resolve("./part.inc", Some("dir_a/sub/main.inc")),
            Err(IncludeError::NotFound { path }) if path == "./part.inc"
        ));
        m.insert("other.inc", "// root other");
        assert!(matches!(
            m.resolve("../other.inc", Some("dir_a/sub/main.inc")),
            Err(IncludeError::NotFound { path }) if path == "../other.inc"
        ));
    }

    #[test]
    fn memory_insert_resolved_alias() {
        let mut m = MemoryIncludeResolver::new();
        let r = ResolvedInclude::new("file:///lib/q.inc", "q.inc", "");
        m.insert_resolved("q.inc", r.clone())
            .insert_resolved("lib/q.inc", r.clone());
        assert_eq!(m.len(), 2);
        assert_eq!(m.resolve("q.inc", None).unwrap().id, r.id);
        assert_eq!(m.resolve("./lib/q.inc", None).unwrap().id, r.id);
    }

    struct Fixed(Result<ResolvedInclude, IncludeError>, Cell<usize>);

    impl IncludeResolver for Fixed {
        fn resolve(&self, _: &str, _: Option<&str>) -> Result<ResolvedInclude, IncludeError> {
            self.1.set(self.1.get() + 1);
            self.0.clone()
        }
    }

    #[test]
    fn chain_order_and_fallthrough() {
        let mut first = MemoryIncludeResolver::new();
        first.insert("a.inc", "first");
        let mut second = MemoryIncludeResolver::new();
        second.insert("a.inc", "second").insert("b.inc", "second-b");

        let chain = ChainIncludeResolver::new().with(&first).with(&second);
        assert_eq!(chain.len(), 2);
        assert_eq!(chain.resolve("a.inc", None).unwrap().content, "first");
        assert_eq!(chain.resolve("b.inc", None).unwrap().content, "second-b");
        assert!(matches!(
            chain.resolve("c.inc", None),
            Err(IncludeError::NotFound { path }) if path == "c.inc"
        ));
        assert!(matches!(
            ChainIncludeResolver::new().resolve("x", None),
            Err(IncludeError::NotFound { .. })
        ));
    }

    #[test]
    fn chain_propagates_non_not_found_errors() {
        let denied = Fixed(
            Err(IncludeError::PermissionDenied {
                path: "a.inc".into(),
                detail: "no".into(),
            }),
            Cell::new(0),
        );
        let fallback = Fixed(Ok(ResolvedInclude::new("a", "a", "")), Cell::new(0));
        let chain = ChainIncludeResolver::new().with(&denied).with(&fallback);
        assert!(matches!(
            chain.resolve("a.inc", None),
            Err(IncludeError::PermissionDenied { .. })
        ));
        assert_eq!(denied.1.get(), 1);
        assert_eq!(fallback.1.get(), 0);

        let invalid = Fixed(
            Err(IncludeError::InvalidPath {
                path: "a".into(),
                detail: "bad".into(),
            }),
            Cell::new(0),
        );
        let chain = ChainIncludeResolver::new()
            .with(NoopIncludeResolver)
            .with(&invalid)
            .with(&fallback);
        assert!(matches!(
            chain.resolve("a", None),
            Err(IncludeError::InvalidPath { .. })
        ));
        assert_eq!(fallback.1.get(), 0);
    }

    #[test]
    fn chain_accepts_owned_boxed_and_dyn() {
        let dyn_ref: &dyn IncludeResolver = &NoopIncludeResolver;
        let boxed: Box<dyn IncludeResolver> = Box::new(NoopIncludeResolver);
        let mut chain = ChainIncludeResolver::new();
        chain.push(dyn_ref).push(boxed).push(NoopIncludeResolver);
        assert_eq!(chain.len(), 3);
        assert!(chain.resolve("x", None).is_err());
    }

    #[test]
    fn memory_overwrite_invalid_schemes_and_chain_other_error() {
        let mut m = MemoryIncludeResolver::new();
        assert!(m.is_empty());
        m.insert("a.inc", "v1").insert("./a.inc", "v2");
        assert_eq!(m.len(), 1);
        assert_eq!(m.resolve("a.inc", None).unwrap().content, "v2");

        for non_uri in ["a/b://c.inc", "://c.inc", "1http://a.inc"] {
            assert_eq!(split_uri_prefix(non_uri), ("", non_uri));
        }

        let other = Fixed(
            Err(IncludeError::Other {
                path: "a.inc".into(),
                detail: "io".into(),
            }),
            Cell::new(0),
        );
        let fallback = Fixed(Ok(ResolvedInclude::new("a", "a", "")), Cell::new(0));
        let mut chain = ChainIncludeResolver::new();
        assert!(chain.is_empty());
        chain.push(&other).push(&fallback);
        assert!(!chain.is_empty());
        assert!(matches!(
            chain.resolve("a.inc", None),
            Err(IncludeError::Other { .. })
        ));
        assert_eq!(fallback.1.get(), 0);

        // Interior `.` / `..` segments stay relative to the requester directory without root fallback.
        let mut scoped = MemoryIncludeResolver::new();
        scoped.insert("part.inc", "root");
        scoped.insert("../part.inc", "escaped-root");
        scoped.insert("dir_a/sub/keep.inc", "rel");
        assert_eq!(
            scoped
                .resolve("x/../keep.inc", Some("dir_a/sub/main.inc"))
                .unwrap()
                .content,
            "rel"
        );
        assert!(matches!(
            scoped.resolve("x/../part.inc", Some("dir_a/sub/main.inc")),
            Err(IncludeError::NotFound { .. })
        ));
        assert!(matches!(
            scoped.resolve("x/../../part.inc", Some("dir_a/sub/main.inc")),
            Err(IncludeError::NotFound { .. })
        ));
        assert!(matches!(
            scoped.resolve("./part.inc", Some("dir_a/sub/main.inc")),
            Err(IncludeError::NotFound { .. })
        ));
        // Bare relative paths without dot segments still fall back to the root map.
        assert_eq!(
            scoped
                .resolve("part.inc", Some("dir_a/sub/main.inc"))
                .unwrap()
                .content,
            "root"
        );
    }

    #[test]
    fn memory_and_chain_inspection_and_mutation_helpers() {
        let mut mem = MemoryIncludeResolver::new();
        mem.insert("./b.inc", "B");
        mem.insert("a/c.inc", "C");

        assert!(mem.contains("b.inc"));
        assert!(mem.contains("./b.inc"));
        assert!(!mem.contains("missing.inc"));
        assert_eq!(mem.get("b.inc").map(|r| r.content.as_str()), Some("B"));
        assert_eq!(mem.get("missing.inc"), None);

        let keys: Vec<&str> = mem.iter().map(|(k, _)| k).collect();
        assert_eq!(keys, ["a/c.inc", "b.inc"]);

        let removed = mem.remove("./b.inc").expect("removed normalized key");
        assert_eq!(removed.content, "B");
        assert_eq!(mem.remove("b.inc"), None);
        assert_eq!(mem.len(), 1);

        mem.clear();
        assert!(mem.is_empty());
        assert_eq!(mem.len(), 0);

        let mut chain = ChainIncludeResolver::new().with(NoopIncludeResolver);
        assert_eq!(chain.len(), 1);
        chain.clear();
        assert!(chain.is_empty());
        assert_eq!(chain.len(), 0);
    }
}
