//! The patch series: which patch files are applied, and in what order.
//!
//! This reproduces what `copr_script.sh` and the Lua block in
//! `build/trivalent.spec` do on Linux:
//!
//! * `patches/third_party/vanadium/*.patch`, in glob order, numbered from 2000.
//! * every `*.patch` in `patches/trivalent/` and its direct subdirectories,
//!   copied flat, then taken in glob order and numbered from 3000. Vanadium
//!   patches come before Trivalent ones.
//! * the macOS groups come last: `patches/macos/vanadium/` and then
//!   `patches/macos/trivalent/`. Only the macOS build applies them, so the
//!   Linux RPM is unchanged.
//! * a file whose name starts with `REVERSE-` is never applied by `%autopatch`.
//!
//! `copr_script.sh` silently overwrites a patch when two subdirectories hold
//! files with the same name. Here that is an error.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use thiserror::Error;

/// Where a patch comes from; decides its position and its RPM patch number.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Origin {
    /// `patches/third_party/vanadium` (GPL-2.0-only), applied first.
    Vanadium,
    /// `patches/trivalent` and its subdirectories (Apache-2.0), applied second.
    Trivalent,
    /// `patches/macos/vanadium` (GPL-2.0-only, from GrapheneOS/Vanadium),
    /// applied after every Linux patch and only by the macOS build.
    MacosVanadium,
    /// `patches/macos/trivalent` (Apache-2.0), the macOS port's own patches,
    /// applied last and only by the macOS build.
    MacosTrivalent,
}

impl Origin {
    /// The first RPM `PatchN` number the spec assigns to this origin, or
    /// `None` for patches the RPM build does not apply.
    #[must_use]
    pub const fn first_number(self) -> Option<u32> {
        match self {
            Self::Vanadium => Some(2000),
            Self::Trivalent => Some(3000),
            Self::MacosVanadium | Self::MacosTrivalent => None,
        }
    }
}

/// One patch in application order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub origin: Origin,
    /// Path relative to the `patches/` directory, with `/` separators.
    pub path: String,
    /// The `PatchN` number the RPM spec gives this patch; `None` if only the
    /// macOS build applies it.
    pub rpm_number: Option<u32>,
}

/// A patch file that exists but that the Linux build never applies.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Ignored {
    pub path: String,
    pub reason: &'static str,
}

/// The ordered series plus the files it skips.
#[derive(Debug, Clone, Default)]
pub struct Series {
    pub entries: Vec<Entry>,
    pub ignored: Vec<Ignored>,
}

#[derive(Debug, Error)]
pub enum SeriesError {
    #[error("reading {path}: {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error(
        "patch name {name:?} occurs more than once ({paths:?}); the Linux build \
         flattens these into one directory, so all but one would be silently dropped"
    )]
    Collision { name: String, paths: Vec<String> },
    #[error("{0} is not valid UTF-8")]
    NonUtf8(PathBuf),
}

const REVERSE_PREFIX: &str = "REVERSE-";

impl Series {
    /// Discovers the series under `patches_dir` (the repository's `patches/`).
    ///
    /// # Errors
    /// Fails on I/O errors, non-UTF-8 names, or a name collision in the
    /// flattened Trivalent set.
    pub fn discover(patches_dir: &Path) -> Result<Self, SeriesError> {
        let mut series = Self::default();

        let vanadium_dir = patches_dir.join("third_party").join("vanadium");
        let mut vanadium = patch_files_in(&vanadium_dir)?;
        vanadium.sort_by(|a, b| a.0.as_bytes().cmp(b.0.as_bytes()));
        series.push_group(Origin::Vanadium, "third_party/vanadium", vanadium.into_iter().map(|(n, _)| (n.clone(), n)));

        // Flatten trivalent/ and its direct subdirectories, refusing collisions.
        let trivalent_dir = patches_dir.join("trivalent");
        let mut by_name: BTreeMap<String, Vec<String>> = BTreeMap::new();
        for (name, _) in patch_files_in(&trivalent_dir)? {
            by_name.entry(name.clone()).or_default().push(name);
        }
        for sub in subdirectories(&trivalent_dir)? {
            let sub_name = utf8_name(&sub)?;
            for (name, _) in patch_files_in(&sub)? {
                by_name.entry(name.clone()).or_default().push(format!("{sub_name}/{name}"));
            }
        }
        let mut flat = Vec::with_capacity(by_name.len());
        for (name, mut paths) in by_name {
            if paths.len() > 1 {
                paths.sort();
                return Err(SeriesError::Collision { name, paths });
            }
            let rel = paths.pop().unwrap_or_default();
            flat.push((name, rel));
        }
        // BTreeMap iteration is already byte-ordered by name, matching a C-locale glob.
        series.push_group(Origin::Trivalent, "trivalent", flat.into_iter());

        // Optional: a tree without the macOS groups is still a valid series.
        for (origin, sub) in [(Origin::MacosVanadium, "vanadium"), (Origin::MacosTrivalent, "trivalent")] {
            let dir = patches_dir.join("macos").join(sub);
            if dir.is_dir() {
                let files = patch_files_in(&dir)?;
                series.push_group(origin, &format!("macos/{sub}"), files.into_iter().map(|(n, _)| (n.clone(), n)));
            }
        }
        Ok(series)
    }

    fn push_group(&mut self, origin: Origin, prefix: &str, files: impl Iterator<Item = (String, String)>) {
        let mut number = origin.first_number();
        for (name, rel) in files {
            let path = format!("{prefix}/{rel}");
            if name.starts_with(REVERSE_PREFIX) {
                self.ignored.push(Ignored {
                    path,
                    reason: "REVERSE- patches are copied unnumbered by copr_script.sh, so %autopatch never applies them",
                });
                continue;
            }
            self.entries.push(Entry { origin, path, rpm_number: number });
            number = number.map(|n| n + 1);
        }
    }

    /// Looks a patch up by its path relative to `patches/`.
    #[must_use]
    pub fn get(&self, path: &str) -> Option<&Entry> {
        self.entries.iter().find(|e| e.path == path)
    }
}

fn read_dir_sorted(dir: &Path) -> Result<Vec<PathBuf>, SeriesError> {
    let io = |source| SeriesError::Io { path: dir.to_path_buf(), source };
    let mut out = Vec::new();
    for entry in fs::read_dir(dir).map_err(io)? {
        out.push(entry.map_err(io)?.path());
    }
    out.sort();
    Ok(out)
}

fn utf8_name(path: &Path) -> Result<String, SeriesError> {
    path.file_name().and_then(|n| n.to_str()).map(str::to_owned).ok_or_else(|| SeriesError::NonUtf8(path.to_path_buf()))
}

/// Regular files directly in `dir` whose name ends in `.patch`.
fn patch_files_in(dir: &Path) -> Result<Vec<(String, PathBuf)>, SeriesError> {
    let mut out = Vec::new();
    for path in read_dir_sorted(dir)? {
        let meta = fs::metadata(&path).map_err(|source| SeriesError::Io { path: path.clone(), source })?;
        if !meta.is_file() {
            continue;
        }
        let name = utf8_name(&path)?;
        if name.ends_with(".patch") {
            out.push((name, path));
        }
    }
    Ok(out)
}

fn subdirectories(dir: &Path) -> Result<Vec<PathBuf>, SeriesError> {
    let mut out = Vec::new();
    for path in read_dir_sorted(dir)? {
        let meta = fs::metadata(&path).map_err(|source| SeriesError::Io { path: path.clone(), source })?;
        if meta.is_dir() {
            out.push(path);
        }
    }
    Ok(out)
}
