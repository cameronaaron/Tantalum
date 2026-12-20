//! Configuration files: the root-owned system configuration and the per-user
//! settings that Tantalum Control writes.

use std::collections::BTreeMap;
use std::fs;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use tantalum_patchset::{Catalog, FeatureKind};
use thiserror::Error;

/// System configuration directory (the macOS counterpart of `/etc/trivalent`).
pub const SYSTEM_DIR: &str = "/Library/Application Support/Tantalum";
/// Main system file inside [`SYSTEM_DIR`].
pub const SYSTEM_FILE: &str = "tantalum.toml";
/// Drop-in directory inside [`SYSTEM_DIR`]; `*.toml` files, read in name order.
pub const SYSTEM_DROPIN_DIR: &str = "tantalum.toml.d";
/// Per-user settings, relative to `$HOME`.
pub const USER_FILE: &str = "Library/Application Support/Tantalum/launcher-settings.toml";

/// One system configuration file. Every field is optional; later files
/// override `log_level` and `allow_unsafe_flags` and append to the lists.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SystemConfig {
    /// `BROWSER_LOG_LEVEL`: 0 quiet, 1 report filtered flags, 2 verbose
    /// browser logging to stderr.
    pub log_level: Option<u8>,
    /// `ALLOW_UNSAFE_FLAGS`: pass every command-line argument through.
    pub allow_unsafe_flags: Option<bool>,
    /// Raw browser flags (`CHROMIUM_FLAGS`).
    #[serde(default)]
    pub flags: Vec<String>,
    /// Features to enable (`FEATURES+=,X`), any feature name.
    #[serde(default)]
    pub enable_features: Vec<String>,
    /// Features to disable, any feature name.
    #[serde(default)]
    pub disable_features: Vec<String>,
}

impl SystemConfig {
    /// Merges `later` over `self`.
    pub fn merge(&mut self, later: Self) {
        if later.log_level.is_some() {
            self.log_level = later.log_level;
        }
        if later.allow_unsafe_flags.is_some() {
            self.allow_unsafe_flags = later.allow_unsafe_flags;
        }
        self.flags.extend(later.flags);
        self.enable_features.extend(later.enable_features);
        self.disable_features.extend(later.disable_features);
    }
}

/// Per-user settings written by Tantalum Control.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UserSettings {
    pub log_level: Option<u8>,
    /// Feature name to on/off. Only features the series introduces are honoured.
    #[serde(default)]
    pub features: BTreeMap<String, bool>,
    /// Filter list id to on/off, overriding the list's default. Only ids the
    /// app's own list index names are honoured.
    #[serde(default)]
    pub filter_lists: BTreeMap<String, bool>,
}

impl UserSettings {
    /// Splits the user's feature switches into those the catalog lets a user
    /// change and those it does not (with the reason).
    #[must_use]
    pub fn checked_features(&self, catalog: &Catalog) -> (BTreeMap<String, bool>, Vec<String>) {
        let mut ok = BTreeMap::new();
        let mut rejected = Vec::new();
        for (name, &on) in &self.features {
            match catalog.get(name) {
                Some(f) if f.kind == FeatureKind::Introduced => {
                    ok.insert(name.clone(), on);
                }
                Some(_) => rejected.push(format!(
                    "{name}: part of Tantalum's hardened baseline; only {SYSTEM_DIR}/{SYSTEM_FILE} may change it"
                )),
                None => rejected.push(format!("{name}: not a Tantalum feature")),
            }
        }
        (ok, rejected)
    }

    /// Serialises the settings as Tantalum Control writes them.
    ///
    /// # Errors
    /// Never for these types; the `Result` mirrors `toml`'s API.
    pub fn to_toml(&self) -> Result<String, toml::ser::Error> {
        toml::to_string(self)
    }
}

#[derive(Debug, Error, PartialEq, Eq)]
pub enum TrustError {
    #[error("{0} is owned by uid {1}, not root")]
    NotRootOwned(PathBuf, u32),
    #[error("{0} is writable by group or others (mode {1:o})")]
    Writable(PathBuf, u32),
    #[error("{0} is not a regular file or directory")]
    WrongType(PathBuf),
}

/// What [`is_trusted`] needs from file metadata, so it can be tested
/// without creating root-owned files.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Ownership {
    pub uid: u32,
    pub mode: u32,
    pub is_file_or_dir: bool,
}

impl Ownership {
    /// Reads ownership without following a final symlink, so a symlink
    /// planted in a trusted directory is judged as itself, not its target.
    ///
    /// # Errors
    /// I/O errors from `lstat`.
    pub fn of(path: &Path) -> std::io::Result<Self> {
        let m = fs::symlink_metadata(path)?;
        Ok(Self { uid: m.uid(), mode: m.mode(), is_file_or_dir: m.is_file() || m.is_dir() })
    }
}

/// Root-owned and not writable by group or others.
///
/// # Errors
/// The first reason the path is not trusted.
pub fn is_trusted(path: &Path, own: Ownership) -> Result<(), TrustError> {
    if !own.is_file_or_dir {
        return Err(TrustError::WrongType(path.to_path_buf()));
    }
    if own.uid != 0 {
        return Err(TrustError::NotRootOwned(path.to_path_buf(), own.uid));
    }
    if own.mode & 0o022 != 0 {
        return Err(TrustError::Writable(path.to_path_buf(), own.mode & 0o7777));
    }
    Ok(())
}

/// Every system configuration file to read, in order, with the ones that
/// failed the trust check reported separately. A file is trusted only if it
/// and every directory from `/` down to it are trusted.
#[must_use]
pub fn system_files(
    dir: &Path,
    ownership: &dyn Fn(&Path) -> std::io::Result<Ownership>,
) -> (Vec<PathBuf>, Vec<String>) {
    let mut candidates = vec![dir.join(SYSTEM_FILE)];
    let dropins = dir.join(SYSTEM_DROPIN_DIR);
    if let Ok(entries) = fs::read_dir(&dropins) {
        let mut found: Vec<PathBuf> =
            entries.flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|e| e == "toml")).collect();
        found.sort();
        candidates.extend(found);
    }
    let mut trusted = Vec::new();
    let mut warnings = Vec::new();
    for file in candidates {
        let Ok(own) = ownership(&file) else { continue }; // absent: nothing to read
        let chain = file.ancestors().skip(1).collect::<Vec<_>>();
        let verdict = std::iter::once((file.as_path(), Ok(own)))
            .chain(chain.into_iter().map(|d| (d, ownership(d))))
            .try_for_each(|(p, o)| match o {
                Ok(o) => is_trusted(p, o).map_err(|e| e.to_string()),
                Err(e) => Err(format!("{}: {e}", p.display())),
            });
        match verdict {
            Ok(()) => trusted.push(file),
            Err(why) => warnings.push(format!("ignoring {}: {why}", file.display())),
        }
    }
    (trusted, warnings)
}

/// Reads and merges the trusted system files.
///
/// # Errors
/// A trusted file that is not valid configuration is an error: silently
/// skipping an administrator's settings would be worse than not starting.
pub fn load_system(files: &[PathBuf]) -> Result<SystemConfig, String> {
    let mut merged = SystemConfig::default();
    for f in files {
        let text = fs::read_to_string(f).map_err(|e| format!("{}: {e}", f.display()))?;
        let cfg: SystemConfig = toml::from_str(&text).map_err(|e| format!("{}: {e}", f.display()))?;
        merged.merge(cfg);
    }
    Ok(merged)
}

/// Reads the per-user settings. A missing file is empty settings; an
/// invalid one is reported and ignored, so a broken user file cannot keep
/// the browser from starting.
#[must_use]
pub fn load_user(path: &Path) -> (UserSettings, Option<String>) {
    match fs::read_to_string(path) {
        Err(_) => (UserSettings::default(), None),
        Ok(text) => match toml::from_str(&text) {
            Ok(s) => (s, None),
            Err(e) => (UserSettings::default(), Some(format!("ignoring {}: {e}", path.display()))),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn own(uid: u32, mode: u32) -> Ownership {
        Ownership { uid, mode, is_file_or_dir: true }
    }

    #[test]
    fn root_owned_unwritable_is_trusted() {
        assert_eq!(is_trusted(Path::new("/x"), own(0, 0o100644)), Ok(()));
        assert_eq!(is_trusted(Path::new("/x"), own(0, 0o040755)), Ok(()));
    }

    #[test]
    fn user_owned_or_group_writable_is_not() {
        assert!(matches!(is_trusted(Path::new("/x"), own(501, 0o100644)), Err(TrustError::NotRootOwned(_, 501))));
        assert!(matches!(is_trusted(Path::new("/x"), own(0, 0o100664)), Err(TrustError::Writable(..))));
        assert!(matches!(is_trusted(Path::new("/x"), own(0, 0o100646)), Err(TrustError::Writable(..))));
        let link = Ownership { uid: 0, mode: 0o120755, is_file_or_dir: false };
        assert!(matches!(is_trusted(Path::new("/x"), link), Err(TrustError::WrongType(_))));
    }

    #[test]
    fn a_writable_parent_directory_taints_the_file() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join(SYSTEM_FILE), "log_level = 1").unwrap();
        let target = dir.path().to_path_buf();
        // Pretend everything is root-owned and 0755, except the config directory.
        let fake = move |p: &Path| -> std::io::Result<Ownership> {
            fs::symlink_metadata(p)?;
            Ok(if p == target { own(0, 0o040777) } else { own(0, 0o100644) })
        };
        let (trusted, warnings) = system_files(dir.path(), &fake);
        assert!(trusted.is_empty());
        assert!(warnings[0].contains("writable by group or others"), "{warnings:?}");
    }

    #[test]
    fn dropins_are_read_in_name_order_after_the_main_file() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join(SYSTEM_FILE), "flags = [\"--a\"]").unwrap();
        let d = dir.path().join(SYSTEM_DROPIN_DIR);
        fs::create_dir(&d).unwrap();
        fs::write(d.join("20-b.toml"), "flags = [\"--c\"]\nlog_level = 2").unwrap();
        fs::write(d.join("10-a.toml"), "flags = [\"--b\"]\nlog_level = 1").unwrap();
        fs::write(d.join("ignored.conf"), "this is not toml").unwrap();
        let all_root = |p: &Path| -> std::io::Result<Ownership> {
            fs::symlink_metadata(p)?;
            Ok(own(0, 0o100644))
        };
        let (trusted, warnings) = system_files(dir.path(), &all_root);
        assert!(warnings.is_empty());
        let cfg = load_system(&trusted).unwrap();
        assert_eq!(cfg.flags, ["--a", "--b", "--c"]);
        assert_eq!(cfg.log_level, Some(2));
    }

    #[test]
    fn unknown_keys_in_system_config_are_errors() {
        let dir = tempfile::tempdir().unwrap();
        let f = dir.path().join("x.toml");
        fs::write(&f, "CHROMIUM_FLAGS = \"--evil\"").unwrap();
        assert!(load_system(&[f]).is_err());
    }

    #[test]
    fn real_tmp_files_are_not_trusted_since_they_are_not_root_owned() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join(SYSTEM_FILE), "log_level = 1").unwrap();
        let (trusted, warnings) = system_files(dir.path(), &|p| Ownership::of(p));
        assert!(trusted.is_empty());
        assert_eq!(warnings.len(), 1);
    }

    #[test]
    fn users_may_only_switch_introduced_features() {
        let catalog = Catalog::parse(tantalum_patchset::EMBEDDED_CATALOG).unwrap();
        let mut s = UserSettings::default();
        s.features.insert("ShowPunycodeDomains".into(), true);
        s.features.insert("StrictOriginIsolation".into(), false);
        s.features.insert("NoSuchFeature".into(), true);
        let (ok, rejected) = s.checked_features(&catalog);
        assert_eq!(ok.into_iter().collect::<Vec<_>>(), vec![("ShowPunycodeDomains".to_owned(), true)]);
        assert_eq!(rejected.len(), 2);
        assert!(rejected.iter().any(|r| r.starts_with("StrictOriginIsolation: part of Tantalum's hardened baseline")));
    }

    #[test]
    fn a_broken_user_file_is_ignored_not_fatal() {
        let dir = tempfile::tempdir().unwrap();
        let f = dir.path().join("s.toml");
        fs::write(&f, "features = 3").unwrap();
        let (s, warning) = load_user(&f);
        assert_eq!(s, UserSettings::default());
        assert!(warning.is_some());
        assert_eq!(load_user(&dir.path().join("absent.toml")), (UserSettings::default(), None));
    }

    #[test]
    fn user_settings_round_trip() {
        let mut s = UserSettings { log_level: Some(1), ..UserSettings::default() };
        s.features.insert("PdfJavaScript".into(), false);
        let text = s.to_toml().unwrap();
        assert_eq!(toml::from_str::<UserSettings>(&text).unwrap(), s);
    }
}
