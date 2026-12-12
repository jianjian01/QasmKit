//! Language version representation.

use std::fmt;

/// OpenQASM language version such as `2.0` or `3`.
///
/// The original literal text is kept by each frontend's AST; this type stays
/// lightweight and `Copy`.
///
/// # Examples
///
/// ```
/// use qasmkit_common::Version;
///
/// assert_eq!(Version::new(2, 0).to_string(), "2.0");
/// assert_eq!(Version::major_only(3).to_string(), "3");
/// ```
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Version {
    /// Major language version component (e.g. `2` in `2.0`).
    pub major: u32,
    /// Optional minor version component (`None` for integer-only versions like `OPENQASM 2;`).
    pub minor: Option<u32>,
}

impl Version {
    /// Creates a version with an explicit minor component.
    pub const fn new(major: u32, minor: u32) -> Self {
        Self {
            major,
            minor: Some(minor),
        }
    }

    /// Creates a version written without a minor component (e.g. `OPENQASM 2;`).
    pub const fn major_only(major: u32) -> Self {
        Self { major, minor: None }
    }
}

impl fmt::Display for Version {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.minor {
            Some(minor) => write!(f, "{}.{}", self.major, minor),
            None => write!(f, "{}", self.major),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn constructors_and_display() {
        assert_eq!(Version::new(2, 0).to_string(), "2.0");
        assert_eq!(Version::major_only(3).to_string(), "3");
        assert_ne!(Version::new(2, 0), Version::major_only(2));
    }

    #[test]
    fn ordering() {
        assert!(Version::major_only(2) < Version::new(2, 0));
        assert!(Version::new(2, 0) < Version::new(3, 0));
    }
}
