//! A comparable `major.minor.patch` version, used by the marketplace
//! catalog and the installed-extension records.
//!
//! The manifest keeps `version` as a plain string (see
//! [`crate::Manifest`]); anywhere versions must be *ordered* — picking
//! the latest catalog release, detecting an update, pinning, rollback —
//! this type is used instead. Ordering is numeric, so `2.0.0 > 1.9.9`
//! and `1.10.0 > 1.9.0`, unlike a string comparison. Serialisation is
//! the plain `"1.2.3"` string, so catalog JSON stays human-readable.

use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Deserializer, Serialize, Serializer};

use crate::error::{ExtensionError, Result};
use crate::manifest::parse_version;

/// An extension version: `major.minor.patch`, digits only, no
/// pre-release suffix (the same grammar [`parse_version`] accepts for
/// manifests).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Version {
    /// Breaking-change component.
    pub major: u64,
    /// Feature component.
    pub minor: u64,
    /// Fix component.
    pub patch: u64,
}

impl Version {
    /// Build a version from its components.
    pub const fn new(major: u64, minor: u64, patch: u64) -> Self {
        Version {
            major,
            minor,
            patch,
        }
    }

    /// Parse `major.minor.patch`; anything else is
    /// [`ExtensionError::InvalidVersion`] with field `version`.
    pub fn parse(value: &str) -> Result<Self> {
        let (major, minor, patch) = parse_version("version", value)?;
        Ok(Version::new(major, minor, patch))
    }

    /// Whether this version is a newer release than `other`.
    pub fn is_newer_than(self, other: Version) -> bool {
        self > other
    }
}

impl fmt::Display for Version {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}.{}.{}", self.major, self.minor, self.patch)
    }
}

impl FromStr for Version {
    type Err = ExtensionError;

    fn from_str(s: &str) -> Result<Self> {
        Version::parse(s)
    }
}

impl Serialize for Version {
    fn serialize<S: Serializer>(&self, serializer: S) -> std::result::Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.to_string())
    }
}

impl<'de> Deserialize<'de> for Version {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> std::result::Result<Self, D::Error> {
        let text = String::deserialize(deserializer)?;
        Version::parse(&text).map_err(serde::de::Error::custom)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ordering_is_numeric_not_lexicographic() {
        assert!(Version::new(2, 0, 0) > Version::new(1, 9, 9));
        assert!(Version::new(1, 10, 0) > Version::new(1, 9, 0));
        assert!(Version::new(1, 0, 0).is_newer_than(Version::new(0, 9, 9)));
        assert!(!Version::new(1, 0, 0).is_newer_than(Version::new(1, 0, 0)));
    }

    #[test]
    fn parses_and_displays_round_trip() {
        let version = Version::parse("1.2.3").expect("valid version");
        assert_eq!(version, Version::new(1, 2, 3));
        assert_eq!(version.to_string(), "1.2.3");
        assert_eq!(
            "2.0.0".parse::<Version>().expect("valid"),
            Version::new(2, 0, 0)
        );
    }

    #[test]
    fn rejects_malformed_versions() {
        for bad in [
            "",
            "1",
            "1.2",
            "1.2.3.4",
            "1.2.x",
            "v1.2.3",
            "1.2.3-beta",
            "-1.2.3",
        ] {
            assert!(Version::parse(bad).is_err(), "{bad:?} must be rejected");
        }
    }

    #[test]
    fn serialises_as_plain_string() {
        let json = serde_json::to_string(&Version::new(1, 2, 3)).expect("serialise");
        assert_eq!(json, "\"1.2.3\"");
        let back: Version = serde_json::from_str(&json).expect("deserialise");
        assert_eq!(back, Version::new(1, 2, 3));
        assert!(serde_json::from_str::<Version>("\"1.2\"").is_err());
    }
}
