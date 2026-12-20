//! Previews moving the series to another Chromium version, without a checkout.
//!
//! The series is applied to the base version's copies of the touched files,
//! then merged onto the target's copies the same way `rebase` does. One run
//! lists every patch that needs a person.

use std::fs;
use std::path::{Path, PathBuf};

use thiserror::Error;

use crate::apply::{self, ApplyError, Planned};
use crate::rebase::{OnConflict, Progress, Rebase, RebaseError, Report};
use crate::snapshot::{Snapshots, write_opt};

#[derive(Debug, Error)]
pub enum PreviewError {
    #[error("fetching {file}: {why}")]
    Fetch { file: String, why: String },
    #[error("the series does not apply to its own base version: {0}")]
    Base(ApplyError),
    #[error(transparent)]
    Rebase(#[from] RebaseError),
    #[error(transparent)]
    Io(#[from] std::io::Error),
}

/// Every file the series touches, in first-touch order.
#[must_use]
pub fn touched(series: &[Planned]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for f in series.iter().flat_map(|p| &p.touches) {
        if !out.contains(f) {
            out.push(f.clone());
        }
    }
    out
}

/// Where a preview keeps its trees and results.
#[derive(Debug, Clone)]
pub struct PreviewDirs {
    pub root: PathBuf,
}

impl PreviewDirs {
    #[must_use]
    pub fn base_src(&self) -> PathBuf {
        self.root.join("base/src")
    }
    #[must_use]
    pub fn target_src(&self) -> PathBuf {
        self.root.join("target/src")
    }
    /// The moved series.
    #[must_use]
    pub fn patches(&self) -> PathBuf {
        self.root.join("patches")
    }
}

type Fetcher<'a> = dyn FnMut(&str) -> Result<Option<Vec<u8>>, String> + 'a;

fn materialise(dir: &Path, files: &[String], fetch: &mut Fetcher<'_>) -> Result<(), PreviewError> {
    if fs::exists(dir)? {
        fs::remove_dir_all(dir)?;
    }
    fs::create_dir_all(dir)?;
    for f in files {
        let content = fetch(f).map_err(|why| PreviewError::Fetch { file: f.clone(), why })?;
        write_opt(&dir.join(f), content.as_deref())?;
    }
    Ok(())
}

/// Applies the series, with up to [`apply::FUZZ`] fuzz, to the files it
/// touches at one version (`base` gives a file's content, `None`: no such
/// file), in `dir`. Returns the hunks that needed fuzz, each with its
/// exact-context version, for [`apply::refresh_patches`].
///
/// # Errors
/// [`PreviewError`].
pub fn fuzzed_hunks(
    series: &[Planned],
    dir: &Path,
    base: &mut Fetcher<'_>,
) -> Result<Vec<apply::Fuzzed>, PreviewError> {
    materialise(dir, &touched(series), base)?;
    let how = apply::Applier::Rust { max_fuzz: apply::FUZZ };
    Ok(apply::apply_series(how, dir, series, None, |_, _| {}).map_err(PreviewError::Base)?.fuzzed)
}

/// Runs the preview. `base` and `target` give a file's content at each
/// version (`None`: no such file).
///
/// # Errors
/// [`PreviewError`].
pub fn run(
    series: &[Planned],
    patches_dir: &Path,
    dirs: &PreviewDirs,
    how: apply::Applier<'_>,
    base: &mut Fetcher<'_>,
    target: &mut Fetcher<'_>,
) -> Result<(Report, Vec<apply::Fuzzed>), PreviewError> {
    let files = touched(series);
    materialise(&dirs.base_src(), &files, base)?;
    let base_snaps = Snapshots::new(dirs.root.join("base/images"));
    if fs::exists(base_snaps.root())? {
        fs::remove_dir_all(base_snaps.root())?;
    }
    let applied =
        apply::apply_series(how, &dirs.base_src(), series, Some(&base_snaps), |_, _| {}).map_err(PreviewError::Base)?;

    materialise(&dirs.target_src(), &files, target)?;
    let target_snaps = Snapshots::new(dirs.root.join("target/images"));
    if fs::exists(target_snaps.root())? {
        fs::remove_dir_all(target_snaps.root())?;
    }
    let state = dirs.root.join("state");
    if fs::exists(&state)? {
        fs::remove_dir_all(&state)?;
    }
    let target_src = dirs.target_src();
    let out = dirs.patches();
    let job = Rebase {
        series,
        snapshots: &base_snaps,
        patches_dir,
        src: &target_src,
        out: &out,
        state: &state,
        target: &target_snaps,
        on_conflict: OnConflict::PreferPatch,
    };
    match job.start()? {
        Progress::Done(report) => Ok((report, applied.fuzzed)),
        // PreferPatch never pauses.
        Progress::Paused { report, .. } => Ok((report, applied.fuzzed)),
    }
}
