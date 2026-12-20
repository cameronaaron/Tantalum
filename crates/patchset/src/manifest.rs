//! `macos/patches.toml`: what each patch means for the macOS build.
//!
//! The Chromium tree is the same on every platform, so a patch applies on macOS
//! as on Linux unless the manifest says otherwise:
//!
//! * `linux-only`: applied, but the code it changes compiles only on Linux.
//!   `macos_equivalent` says what gives the same protection on macOS, if anything.
//! * `partial`: applied, and some hunks take effect on macOS. `note` says which.
//! * `skip`: not applied on macOS. Only for Fedora source-tarball and toolchain fixes.

use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::series::Series;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum MacStatus {
    LinuxOnly,
    Partial,
    Skip,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ManifestEntry {
    /// Path relative to `patches/`.
    pub path: String,
    pub status: MacStatus,
    /// Why this status: which hunks matter where, or why it is skipped.
    pub note: String,
    /// What provides the same protection on macOS, if anything.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub macos_equivalent: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Manifest {
    #[serde(default, rename = "patch")]
    pub patches: Vec<ManifestEntry>,
}

#[derive(Debug, Error, PartialEq, Eq)]
pub enum ManifestError {
    #[error("macos/patches.toml: {0}")]
    Parse(String),
    #[error("macos/patches.toml lists {0}, which is not in the patch series")]
    Unknown(String),
    #[error("macos/patches.toml lists {0} more than once")]
    Duplicate(String),
    #[error("macos/patches.toml entry {0} has an empty note")]
    EmptyNote(String),
    #[error(
        "macos/patches.toml marks {0} linux-only without saying what replaces it on macOS (write \"none\" if nothing does)"
    )]
    MissingEquivalent(String),
}

impl Manifest {
    /// Parses the manifest text.
    ///
    /// # Errors
    /// Returns [`ManifestError::Parse`] for invalid TOML or unknown keys.
    pub fn parse(text: &str) -> Result<Self, ManifestError> {
        toml::from_str(text).map_err(|e| ManifestError::Parse(e.to_string()))
    }

    /// Checks the manifest against the series.
    ///
    /// # Errors
    /// Returns the first inconsistency found.
    pub fn validate(&self, series: &Series) -> Result<(), ManifestError> {
        let mut seen = BTreeSet::new();
        for e in &self.patches {
            if series.get(&e.path).is_none() {
                return Err(ManifestError::Unknown(e.path.clone()));
            }
            if !seen.insert(e.path.as_str()) {
                return Err(ManifestError::Duplicate(e.path.clone()));
            }
            if e.note.trim().is_empty() {
                return Err(ManifestError::EmptyNote(e.path.clone()));
            }
            if e.status == MacStatus::LinuxOnly && e.macos_equivalent.as_deref().is_none_or(|s| s.trim().is_empty()) {
                return Err(ManifestError::MissingEquivalent(e.path.clone()));
            }
        }
        Ok(())
    }

    /// The manifest entry for a patch, if it has one.
    #[must_use]
    pub fn entry(&self, path: &str) -> Option<&ManifestEntry> {
        self.patches.iter().find(|e| e.path == path)
    }

    /// Whether the macOS build applies this patch.
    #[must_use]
    pub fn applies_on_macos(&self, path: &str) -> bool {
        self.entry(path).is_none_or(|e| e.status != MacStatus::Skip)
    }
}

/// True for source paths that only build for Linux (or other non-Apple
/// platforms) in Chromium's tree. Used to make sure a patch touching only
/// such files is listed in the manifest.
#[must_use]
pub fn is_linux_only_source(path: &str) -> bool {
    const MARKERS: &[&str] = &[
        "/linux/",
        "_linux.",
        "_linux/",
        "sandbox/linux",
        "ui/linux",
        "ui/ozone",
        "_ozone.",
        "/libffi/",
        "_android.",
        "/android/",
        "_chromeos.",
        "/chromeos/",
    ];
    path.starts_with("sandbox/linux") || MARKERS.iter().any(|m| path.contains(m))
}
