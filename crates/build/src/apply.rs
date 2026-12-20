//! Applies the macOS patch series to a Chromium checkout.
//!
//! Each patch is parsed strictly, then applied with exact context by default.
//! A hunk that matches in two places is refused, and a patch that fails
//! writes nothing. Progress is kept in `src/.trivalent-applied`, so a rerun
//! picks up where it stopped, and refuses if the series changed underneath.

use std::collections::BTreeMap;
use std::fs;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use sha2::{Digest, Sha256};
use tantalum_patchset::apply::{HunkError, Placement};
use tantalum_patchset::{Manifest, diff};
use thiserror::Error;

/// Progress file, relative to Chromium's `src/`.
pub const STAMP: &str = ".trivalent-applied";

/// Patch fuzz, as in `%global _default_patch_fuzz 2`. `refresh` applies
/// with this much; `patch` and `preview` need exact context by default.
pub const FUZZ: u8 = 2;

/// What applies each patch.
#[derive(Debug, Clone, Copy)]
pub enum Applier<'a> {
    /// The Rust applier, with at most this many context lines dropped from
    /// each end of a hunk (0: exact context only).
    Rust { max_fuzz: u8 },
    /// A `patch` binary, run with `-F` [`FUZZ`] like the Linux build.
    System(&'a Path),
}

impl Applier<'_> {
    /// The default: the Rust applier with the Linux build's fuzz.
    pub const DEFAULT: Applier<'static> = Applier::Rust { max_fuzz: FUZZ };
}

/// A hunk that only applied with fuzz: its patch is stale there.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Fuzzed {
    pub patch: String,
    pub file: String,
    pub placement: Placement,
}

/// Rewrites, in the patch files under `patches_dir`, every hunk in
/// `fuzzed` with its exact-context version, keeping each file's other bytes.
/// Returns the patch files changed.
///
/// # Errors
/// A patch file that cannot be read, written or edited unambiguously.
pub fn refresh_patches(patches_dir: &Path, fuzzed: &[Fuzzed]) -> Result<Vec<String>, String> {
    let mut by_patch: BTreeMap<&str, Vec<&Fuzzed>> = BTreeMap::new();
    for f in fuzzed {
        by_patch.entry(f.patch.as_str()).or_default().push(f);
    }
    // Every new text first: one patch that cannot be edited stops them all.
    let mut new_texts = Vec::with_capacity(by_patch.len());
    for (patch, hunks) in by_patch {
        let path = patches_dir.join(patch);
        let mut text = fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))?;
        for f in hunks {
            let exact = f.placement.exact.as_ref().ok_or_else(|| format!("{patch}: {} has no exact hunk", f.file))?;
            text = diff::replace_hunk(&text, &f.file, f.placement.hunk, exact).map_err(|e| format!("{patch}: {e}"))?;
        }
        new_texts.push((patch.to_owned(), path, text));
    }
    let mut changed = Vec::with_capacity(new_texts.len());
    for (patch, path, text) in new_texts {
        fs::write(&path, text).map_err(|e| format!("{}: {e}", path.display()))?;
        changed.push(patch);
    }
    Ok(changed)
}

/// What [`apply_series`] did.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Applied {
    /// Patches applied by this run (a resumed run skips the recorded prefix).
    pub count: usize,
    /// Hunks that needed fuzz, in order. Always empty for [`Applier::System`],
    /// which does not report them.
    pub fuzzed: Vec<Fuzzed>,
}

/// One patch ready to apply.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Planned {
    /// Path relative to `patches/`.
    pub path: String,
    /// Normalised diff text.
    pub diff: String,
    /// Files the patch modifies (must exist) and creates (must not).
    pub modifies: Vec<String>,
    pub creates: Vec<String>,
    /// Every path the patch reads or writes, in patch order, without repeats.
    pub touches: Vec<String>,
    pub sha256: String,
}

#[derive(Debug, Error)]
pub enum ApplyError {
    #[error(transparent)]
    Patchset(#[from] tantalum_patchset::Error),
    #[error("{0}: {1}")]
    Io(PathBuf, std::io::Error),
    #[error(
        "{STAMP} records {recorded} as patch #{index}, but the series now has {expected}; \
         the tree was patched with a different series. Run `patch --reset`, then `patch` and `brand` again"
    )]
    StampMismatch { index: usize, recorded: String, expected: String },
    #[error("{STAMP} lists more patches ({0}) than the series has ({1})")]
    StampTooLong(usize, usize),
    #[error(
        "{STAMP} records {0} as applied, but no patch with that name and content is in the series now, \
         so the files it touched are unknown; restore that patch file from git first"
    )]
    NotInSeries(String),
    #[error("{patch}: {file} does not exist in the source tree")]
    MissingFile { patch: String, file: String },
    #[error("{patch}: {file} would be created but already exists")]
    FileExists { patch: String, file: String },
    #[error("{patch} did not apply (patch exited with {status}):\n{output}")]
    Failed { patch: String, status: String, output: String },
    #[error("{patch} did not apply to {file}: {source}; nothing was written")]
    Hunk {
        patch: String,
        file: String,
        #[source]
        source: HunkError,
    },
    #[error("{patch}: {file} is not UTF-8")]
    NotUtf8 { patch: String, file: String },
    #[error("{patch}: refusing path {file:?}, which is absolute or leaves the source tree")]
    UnsafePath { patch: String, file: String },
}

fn sha256_hex(text: &str) -> String {
    Sha256::digest(text.as_bytes()).iter().map(|b| format!("{b:02x}")).collect()
}

/// The macOS series: every patch the manifest does not skip, normalised.
///
/// # Errors
/// Fails if the series cannot be loaded or the embedded manifest is invalid.
pub fn planned_series(patches_dir: &Path) -> Result<Vec<Planned>, ApplyError> {
    let manifest = Manifest::parse(tantalum_patchset::EMBEDDED_MANIFEST).map_err(tantalum_patchset::Error::from)?;
    plan(patches_dir, |path| manifest.applies_on_macos(path))
}

/// Every patch in `patches/`, those the macOS manifest skips included, in
/// series order. A checkout's stamp may record a patch that was in the
/// series when it was applied but is skipped now; undoing it needs its
/// diff, so `patch --reset` looks recorded patches up here.
///
/// # Errors
/// A patch that cannot be read or parsed.
pub fn known_patches(patches_dir: &Path) -> Result<Vec<Planned>, ApplyError> {
    plan(patches_dir, |_| true)
}

fn plan(patches_dir: &Path, keep: impl Fn(&str) -> bool) -> Result<Vec<Planned>, ApplyError> {
    let loaded = tantalum_patchset::load(patches_dir)?;
    Ok(loaded
        .into_iter()
        .filter(|p| keep(&p.entry.path))
        .map(|p| {
            let diff = diff::render(&p.files);
            let modifies = p.files.iter().filter_map(|f| f.old_path.clone()).collect();
            let creates = p.files.iter().filter(|f| f.old_path.is_none()).filter_map(|f| f.new_path.clone()).collect();
            let mut touches: Vec<String> = Vec::new();
            for path in p.files.iter().flat_map(|f| [f.old_path.clone(), f.new_path.clone()]).flatten() {
                if !touches.contains(&path) {
                    touches.push(path);
                }
            }
            Planned { sha256: sha256_hex(&diff), path: p.entry.path, diff, modifies, creates, touches }
        })
        .collect())
}

/// Lines for the stamp file.
#[must_use]
pub fn stamp_line(p: &Planned) -> String {
    format!("{} {}", p.sha256, p.path)
}

/// How many patches of `series` the stamp says are already applied.
///
/// # Errors
/// [`ApplyError::StampMismatch`] or [`ApplyError::StampTooLong`].
pub fn resume_point(stamp: &str, series: &[Planned]) -> Result<usize, ApplyError> {
    let lines: Vec<&str> = stamp.lines().filter(|l| !l.trim().is_empty()).collect();
    if lines.len() > series.len() {
        return Err(ApplyError::StampTooLong(lines.len(), series.len()));
    }
    for (i, (line, p)) in lines.iter().zip(series).enumerate() {
        let expected = stamp_line(p);
        if *line != expected {
            return Err(ApplyError::StampMismatch { index: i + 1, recorded: (*line).to_owned(), expected });
        }
    }
    Ok(lines.len())
}

/// The series as the stamp records it was applied, in that order: each line
/// matched to the patch of the same name and content in `series`. Snapshot
/// images are numbered by this order, so undoing the series needs it rather
/// than the current series, which may have gained, lost or reordered patches.
///
/// # Errors
/// [`ApplyError::NotInSeries`] for a recorded patch that is gone or changed.
pub fn recorded_series(stamp: &str, series: &[Planned]) -> Result<Vec<Planned>, ApplyError> {
    stamp
        .lines()
        .filter(|l| !l.trim().is_empty())
        .map(|line| {
            series
                .iter()
                .find(|p| stamp_line(p) == line)
                .cloned()
                .ok_or_else(|| ApplyError::NotInSeries(line.to_owned()))
        })
        .collect()
}

/// Arguments for the system `patch`, reading the diff on stdin.
///
/// `-f` keeps BSD patch from guessing that a patch is reversed (`-t` would
/// *assume* so and un-apply it); missing files, which `-f` would skip, are
/// ruled out before `patch` runs. `-V none` writes no backup files.
#[must_use]
pub fn patch_args(src: &Path) -> Vec<std::ffi::OsString> {
    vec![
        "-p1".into(),
        "-F".into(),
        FUZZ.to_string().into(),
        "-f".into(),
        "-V".into(),
        "none".into(),
        "-d".into(),
        src.as_os_str().to_owned(),
    ]
}

/// A path from a patch, refused if it is absolute or climbs out of `src`.
fn checked_path(p: &Planned, file: &str) -> Result<(), ApplyError> {
    use std::path::Component;
    let ok = !file.is_empty() && Path::new(file).components().all(|c| matches!(c, Component::Normal(_)));
    if ok { Ok(()) } else { Err(ApplyError::UnsafePath { patch: p.path.clone(), file: file.to_owned() }) }
}

/// Applies one patch. Returns the hunks that needed fuzz.
///
/// # Errors
/// Missing or pre-existing files, unsafe paths, or a hunk that does not
/// apply. With [`Applier::Rust`] a failing patch leaves every file as it was.
pub fn apply_one(how: Applier<'_>, src: &Path, p: &Planned) -> Result<Vec<Fuzzed>, ApplyError> {
    for f in &p.touches {
        checked_path(p, f)?;
    }
    for f in &p.modifies {
        if !src.join(f).is_file() {
            return Err(ApplyError::MissingFile { patch: p.path.clone(), file: f.clone() });
        }
    }
    for f in &p.creates {
        if src.join(f).exists() {
            return Err(ApplyError::FileExists { patch: p.path.clone(), file: f.clone() });
        }
    }
    match how {
        Applier::Rust { max_fuzz } => apply_rust(src, p, max_fuzz),
        Applier::System(patch_bin) => apply_system(patch_bin, src, p).map(|()| Vec::new()),
    }
}

fn apply_rust(src: &Path, p: &Planned, max_fuzz: u8) -> Result<Vec<Fuzzed>, ApplyError> {
    let files = diff::parse(&p.diff).map_err(|e| ApplyError::Failed {
        patch: p.path.clone(),
        status: "unparseable".into(),
        output: e.to_string(),
    })?;
    // Work out every file first; write only if all of them apply. Files are
    // kept by path, so a patch with two sections for one file applies them
    // one after the other, as `patch` does. `None`: deleted.
    let mut state: BTreeMap<String, Option<String>> = BTreeMap::new();
    let mut fuzzed = Vec::new();
    for f in &files {
        let old = match &f.old_path {
            Some(old) => match state.get(old) {
                Some(Some(text)) => text.clone(),
                Some(None) => return Err(ApplyError::MissingFile { patch: p.path.clone(), file: old.clone() }),
                None => {
                    let path = src.join(old);
                    let bytes = fs::read(&path).map_err(|e| ApplyError::Io(path.clone(), e))?;
                    String::from_utf8(bytes)
                        .map_err(|_| ApplyError::NotUtf8 { patch: p.path.clone(), file: old.clone() })?
                }
            },
            None => String::new(),
        };
        let (new, placements) = tantalum_patchset::apply::apply(&old, &f.hunks, max_fuzz)
            .map_err(|source| ApplyError::Hunk { patch: p.path.clone(), file: f.path().to_owned(), source })?;
        fuzzed.extend(placements.into_iter().filter(|pl| pl.fuzz > 0).map(|placement| Fuzzed {
            patch: p.path.clone(),
            file: f.path().to_owned(),
            placement,
        }));
        if let Some(old_path) = &f.old_path
            && f.new_path.as_ref() != Some(old_path)
        {
            state.insert(old_path.clone(), None);
        }
        if let Some(new_path) = &f.new_path {
            state.insert(new_path.clone(), Some(new));
        }
    }
    for (rel, content) in state {
        let path = src.join(&rel);
        match content {
            Some(text) => {
                if let Some(parent) = path.parent() {
                    fs::create_dir_all(parent).map_err(|e| ApplyError::Io(parent.to_path_buf(), e))?;
                }
                fs::write(&path, text).map_err(|e| ApplyError::Io(path.clone(), e))?;
            }
            None => fs::remove_file(&path).map_err(|e| ApplyError::Io(path.clone(), e))?,
        }
    }
    Ok(fuzzed)
}

fn apply_system(patch_bin: &Path, src: &Path, p: &Planned) -> Result<(), ApplyError> {
    let mut child = Command::new(patch_bin)
        .args(patch_args(src))
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| ApplyError::Io(patch_bin.to_path_buf(), e))?;
    if let Some(mut stdin) = child.stdin.take() {
        stdin.write_all(p.diff.as_bytes()).map_err(|e| ApplyError::Io(patch_bin.to_path_buf(), e))?;
    }
    let out = child.wait_with_output().map_err(|e| ApplyError::Io(patch_bin.to_path_buf(), e))?;
    if !out.status.success() {
        return Err(ApplyError::Failed {
            patch: p.path.clone(),
            status: out.status.to_string(),
            output: format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr)),
        });
    }
    Ok(())
}

/// Applies the series to `src`, resuming after the recorded prefix.
///
/// # Errors
/// See [`ApplyError`].
pub fn apply_series(
    how: Applier<'_>,
    src: &Path,
    series: &[Planned],
    snapshots: Option<&crate::snapshot::Snapshots>,
    mut progress: impl FnMut(usize, &Planned),
) -> Result<Applied, ApplyError> {
    let stamp_path = src.join(STAMP);
    let stamp = match fs::read_to_string(&stamp_path) {
        Ok(s) => s,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(e) => return Err(ApplyError::Io(stamp_path, e)),
    };
    let start = resume_point(&stamp, series)?;
    let mut file = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&stamp_path)
        .map_err(|e| ApplyError::Io(stamp_path.clone(), e))?;
    let mut fuzzed = Vec::new();
    for (i, p) in series.iter().enumerate().skip(start) {
        progress(i, p);
        if let Some(snap) = snapshots {
            snap.record(i, p, src, crate::snapshot::Stage::Pre).map_err(|e| ApplyError::Io(snap.root().into(), e))?;
        }
        fuzzed.extend(apply_one(how, src, p)?);
        if let Some(snap) = snapshots {
            snap.record(i, p, src, crate::snapshot::Stage::Post).map_err(|e| ApplyError::Io(snap.root().into(), e))?;
        }
        writeln!(file, "{}", stamp_line(p)).map_err(|e| ApplyError::Io(stamp_path.clone(), e))?;
    }
    Ok(Applied { count: series.len() - start, fuzzed })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn planned(path: &str, diff: &str) -> Planned {
        Planned {
            path: path.into(),
            diff: diff.into(),
            modifies: vec![],
            creates: vec![],
            touches: vec![],
            sha256: sha256_hex(diff),
        }
    }

    #[test]
    fn resume_continues_after_a_matching_prefix() {
        let s = [planned("a", "1"), planned("b", "2"), planned("c", "3")];
        let stamp = format!("{}\n{}\n", stamp_line(&s[0]), stamp_line(&s[1]));
        assert_eq!(resume_point(&stamp, &s).unwrap(), 2);
        assert_eq!(resume_point("", &s).unwrap(), 0);
    }

    #[test]
    fn a_changed_patch_in_the_applied_prefix_stops_the_build() {
        let s = [planned("a", "1"), planned("b", "2")];
        let stamp = format!("{}\n", stamp_line(&planned("a", "1-changed")));
        assert!(matches!(resume_point(&stamp, &s), Err(ApplyError::StampMismatch { index: 1, .. })));
    }

    #[test]
    fn a_stamp_longer_than_the_series_stops_the_build() {
        let s = [planned("a", "1")];
        let stamp = format!("{}\n{}\n", stamp_line(&s[0]), stamp_line(&planned("b", "2")));
        assert!(matches!(resume_point(&stamp, &s), Err(ApplyError::StampTooLong(2, 1))));
    }

    #[test]
    fn the_macos_series_skips_only_manifest_skips() {
        let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../patches");
        let all = tantalum_patchset::load(&dir).unwrap().len();
        let mac = planned_series(&dir).unwrap();
        let manifest = Manifest::parse(tantalum_patchset::EMBEDDED_MANIFEST).unwrap();
        let skipped = manifest.patches.iter().filter(|e| e.status == tantalum_patchset::MacStatus::Skip).count();
        assert_eq!(mac.len(), all - skipped);
        assert!(mac.iter().all(|p| !p.path.starts_with("trivalent/fixes/")));
    }
}
