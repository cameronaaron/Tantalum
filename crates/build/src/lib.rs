//! The macOS build pipeline for Trivalent: what `build/trivalent.spec`,
//! `copr_script.sh` and the RPM tooling do on Linux.
//!
//! | Linux                                   | macOS (`tantalum-build …`)          |
//! |-----------------------------------------|--------------------------------------|
//! | clean-source RPM tarball                | `fetch`: gclient checkout of the tag |
//! | `copr_script.sh` + `%autopatch`         | `patch`: strict, resumable series    |
//! | `%prep` string branding, logo copies    | `brand` (+ bundle ID, Keychain, icns)|
//! | `%build` `gn gen`                       | `gn`                                 |
//! | `%build` `autoninja … chrome`           | `compile`                            |
//! | `%install`, `.desktop`, RPM signing     | `package`: launcher, sign, `.dmg`    |
#![forbid(unsafe_code)]

pub mod apply;
pub mod components;
pub mod doctor;
pub mod fetch;
pub mod filterprep;
pub mod filters;
pub mod gitiles;
pub mod guard;
pub mod licenses;
pub mod mac_features;
pub mod netlog;
pub mod package;
pub mod preview;
pub mod rebase;
pub mod release;
pub mod snapshot;
pub mod times;
pub mod vanadium;

use std::path::{Path, PathBuf};

/// Where everything lives.
#[derive(Debug, Clone)]
pub struct Layout {
    /// This repository.
    pub repo: PathBuf,
    /// Work directory: depot_tools, the checkout and the output.
    pub work: PathBuf,
}

impl Layout {
    #[must_use]
    pub fn new(repo: PathBuf, work: PathBuf) -> Self {
        Self { repo, work }
    }

    #[must_use]
    pub fn patches(&self) -> PathBuf {
        self.repo.join("patches")
    }

    #[must_use]
    pub fn depot_tools(&self) -> PathBuf {
        self.work.join("depot_tools")
    }

    /// The gclient root (holds `.gclient`).
    #[must_use]
    pub fn checkout(&self) -> PathBuf {
        self.work.join("chromium")
    }

    #[must_use]
    pub fn src(&self) -> PathBuf {
        self.checkout().join("src")
    }

    /// GN output directory, relative to `src/` as `gn` and `autoninja` want it.
    #[must_use]
    pub fn out_rel() -> &'static Path {
        Path::new("out/Trivalent")
    }

    #[must_use]
    pub fn out(&self) -> PathBuf {
        self.src().join(Self::out_rel())
    }

    #[must_use]
    pub fn dist(&self) -> PathBuf {
        self.work.join("dist")
    }

    /// The Chromium version this branch's patch series targets, checked in.
    /// `rebase` moves a checkout, not this record: set it when adopting a
    /// moved series into `patches/`.
    #[must_use]
    pub fn series_version_file(&self) -> PathBuf {
        self.repo.join("macos/chromium-version.txt")
    }

    /// Records which Chromium version the checkout in `work` is at (written by
    /// `fetch` and `rebase`; [`Layout::series_version_file`] is the one the
    /// patches target).
    #[must_use]
    pub fn version_file(&self) -> PathBuf {
        self.work.join("chromium-version.txt")
    }

    /// What `compile` last built from: commit, uncommitted changes, Chromium
    /// version (see `licenses::BuiltFrom`).
    #[must_use]
    pub fn built_from_file(&self) -> PathBuf {
        self.work.join("built-from.txt")
    }

    /// Where `filters` downloads the lists and compiles the rules.
    pub fn filters_dir(&self) -> PathBuf {
        self.work.join("filters")
    }

    /// The compiled blocking-rules component `package` bundles.
    pub fn filters_component(&self) -> PathBuf {
        self.filters_dir().join("component")
    }

    /// The prepared list texts and their index, as the app carries them.
    #[must_use]
    pub fn filters_lists(&self) -> PathBuf {
        self.filters_dir().join("lists")
    }

    /// The version the checkout is at.
    ///
    /// # Errors
    /// No version recorded yet.
    pub fn current_version(&self) -> Result<String, String> {
        let path = self.version_file();
        let text = std::fs::read_to_string(&path)
            .map_err(|e| format!("{}: {e}; run `tantalum-build fetch` first", path.display()))?;
        Ok(crate::fetch::validate_version(text.trim()).map_err(|e| e.to_string())?.to_owned())
    }

    /// Before/after images of the series as applied to `version`.
    #[must_use]
    pub fn snapshots(&self, version: &str) -> PathBuf {
        self.work.join("snapshots").join(version)
    }

    /// Output and state of a rebase onto `version`: `patches/` holds the moved series.
    #[must_use]
    pub fn rebase_dir(&self, version: &str) -> PathBuf {
        self.work.join("rebase").join(version)
    }

    /// Present while a rebase is paused: `<from version> <to version>`.
    #[must_use]
    pub fn rebase_marker(&self) -> PathBuf {
        self.work.join("rebase-in-progress")
    }

    /// Fails unless `src()` is a Chromium checkout, so later steps never write into an empty tree.
    ///
    /// # Errors
    /// Names the missing marker file and the step that creates it.
    pub fn require_checkout(&self) -> Result<(), String> {
        if self.rebase_marker().is_file() {
            return Err("a rebase is paused; finish it with `tantalum-build rebase --continue` or `--abort`".into());
        }
        for marker in [".gn", "chrome/VERSION"] {
            let path = self.src().join(marker);
            if !path.is_file() {
                return Err(format!(
                    "{} is missing: no Chromium checkout; run `tantalum-build fetch` first",
                    path.display()
                ));
            }
        }
        Ok(())
    }

    /// Environment for depot_tools commands: [`Layout::path_env`], plus
    /// [`git_lfs_off`] after any `GIT_CONFIG_COUNT` settings the caller has.
    ///
    /// # Errors
    /// If the caller's `GIT_CONFIG_COUNT` is not a number.
    pub fn depot_env(&self) -> Result<Vec<(std::ffi::OsString, std::ffi::OsString)>, String> {
        let inherited = std::env::var("GIT_CONFIG_COUNT").ok();
        let mut env = vec![("PATH".into(), self.path_env())];
        env.extend(git_lfs_off(inherited.as_deref())?.into_iter().map(|(k, v)| (k.into(), v.into())));
        Ok(env)
    }

    /// `PATH` for depot_tools commands: depot_tools in front of the caller's
    /// `PATH`, as Chromium's instructions say.
    #[must_use]
    pub fn path_env(&self) -> std::ffi::OsString {
        Self::path_with(&self.depot_tools(), std::env::var_os("PATH"))
    }

    fn path_with(depot_tools: &Path, inherited: Option<std::ffi::OsString>) -> std::ffi::OsString {
        let mut p = depot_tools.as_os_str().to_owned();
        match inherited.filter(|v| !v.is_empty()) {
            Some(rest) => {
                p.push(":");
                p.push(rest);
            }
            None => p.push(":/usr/bin:/bin:/usr/sbin:/sbin"),
        }
        p
    }
}

/// Git settings, as `GIT_CONFIG_*` environment variables, that switch the
/// Git LFS filter off: files a dependency keeps in LFS stay pointer files,
/// as they are on Chromium's own bots, which do not install git-lfs.
///
/// chromium.googlesource.com serves no LFS objects, so a global
/// `git lfs install` breaks dependencies that mark files for LFS. The
/// settings are appended after the caller's `inherited` count.
///
/// # Errors
/// If `inherited` is not a number.
pub fn git_lfs_off(inherited: Option<&str>) -> Result<Vec<(String, String)>, String> {
    let n: usize = match inherited.map(str::trim).filter(|s| !s.is_empty()) {
        None => 0,
        Some(s) => s.parse().map_err(|_| format!("GIT_CONFIG_COUNT={s} is not a number"))?,
    };
    let settings = [("filter.lfs.process", ""), ("filter.lfs.required", "false")];
    let mut env = vec![("GIT_CONFIG_COUNT".to_owned(), (n + settings.len()).to_string())];
    for (i, (key, value)) in settings.into_iter().enumerate() {
        env.push((format!("GIT_CONFIG_KEY_{}", n + i), key.to_owned()));
        env.push((format!("GIT_CONFIG_VALUE_{}", n + i), value.to_owned()));
    }
    Ok(env)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lfs_settings_go_after_the_callers_own() {
        let env = git_lfs_off(Some("2")).unwrap();
        assert_eq!(env[0], ("GIT_CONFIG_COUNT".into(), "4".into()));
        assert_eq!(env[1], ("GIT_CONFIG_KEY_2".into(), "filter.lfs.process".into()));
        assert!(env.contains(&("GIT_CONFIG_KEY_3".into(), "filter.lfs.required".into())));
        assert!(!env.iter().any(|(k, _)| k == "GIT_CONFIG_KEY_0" || k == "GIT_CONFIG_KEY_1"));
        assert_eq!(git_lfs_off(None).unwrap()[0].1, "2");
        assert_eq!(git_lfs_off(Some("")).unwrap()[0].1, "2");
        assert!(git_lfs_off(Some("x")).is_err());
    }

    #[test]
    fn depot_tools_goes_in_front_of_the_callers_path() {
        let dt = Path::new("/w/depot_tools");
        assert_eq!(
            Layout::path_with(dt, Some("/opt/homebrew/bin:/usr/bin".into())),
            "/w/depot_tools:/opt/homebrew/bin:/usr/bin"
        );
        assert_eq!(Layout::path_with(dt, None), "/w/depot_tools:/usr/bin:/bin:/usr/sbin:/sbin");
        assert_eq!(Layout::path_with(dt, Some("".into())), "/w/depot_tools:/usr/bin:/bin:/usr/sbin:/sbin");
    }

    #[test]
    fn steps_refuse_an_empty_work_tree() {
        let dir = tempfile::tempdir().unwrap();
        let l = Layout::new(dir.path().into(), dir.path().join("work"));
        let err = l.require_checkout().unwrap_err();
        assert!(err.contains("fetch"), "{err}");
        assert!(!l.work.exists(), "the check must not create anything");
        std::fs::create_dir_all(l.src().join("chrome")).unwrap();
        std::fs::write(l.src().join(".gn"), "").unwrap();
        assert!(l.require_checkout().unwrap_err().contains("chrome/VERSION"));
        std::fs::write(l.src().join("chrome/VERSION"), "MAJOR=160\n").unwrap();
        l.require_checkout().unwrap();
    }
}
