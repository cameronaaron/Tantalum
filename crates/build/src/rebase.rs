//! Moves the patch series to another Chromium version.
//!
//! Each patch is replayed file by file as a three-way merge (`git merge-file`)
//! between its before and after images and the new version's file, much like
//! `git rebase`. A conflict stops with markers in the tree; fix the files and
//! run `rebase --continue`. A patch upstream already has comes out empty and
//! is dropped.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use thiserror::Error;

use crate::apply::Planned;
use crate::snapshot::{Snapshots, Stage, read_opt, write_opt};

/// Why a file of a patch could not be moved automatically.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConflictKind {
    /// Overlapping edits: the file now holds this many conflict regions.
    Text(u32),
    /// The patch edits or deletes the file, but the new version has no such file.
    RemovedUpstream,
    /// The patch creates the file, but the new version already has one.
    ExistsUpstream,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Conflict {
    pub file: String,
    pub kind: ConflictKind,
}

/// How a patch came across.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    /// Every file was unchanged upstream: the patch applies as it is.
    Unchanged,
    /// Upstream changed some files and the merge resolved it.
    Merged,
    /// Upstream already contains the change; the patch is dropped.
    Upstreamed,
    /// A person resolved a conflict (`--continue`).
    Resolved,
    /// Preview only: the patch conflicts with the new version. To keep going,
    /// each conflict was settled in the patch's favour; a person must check it.
    Conflicted,
}

/// What to do when a patch conflicts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OnConflict {
    /// Stop with conflict markers in the tree, for a person (`rebase`).
    Pause,
    /// Settle it in the patch's favour, record it, go on (`preview`): shows
    /// every patch that needs work in one run, at the cost of a result that is
    /// only a starting point for the conflicted patches.
    PreferPatch,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Report {
    pub patches: Vec<(String, Outcome)>,
    /// For [`Outcome::Conflicted`] patches: the files that conflicted.
    pub conflicts: Vec<(String, Vec<String>)>,
}

/// Where a run ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Progress {
    Done(Report),
    Paused { index: usize, patch: String, conflicts: Vec<Conflict>, report: Report },
}

#[derive(Debug, Error)]
pub enum RebaseError {
    #[error(transparent)]
    Io(#[from] std::io::Error),
    #[error("{0}: {1}")]
    Tool(String, String),
    #[error("the snapshots cover {have} of {need} patches; run `tantalum-build patch` on the base version first")]
    Incomplete { have: usize, need: usize },
    #[error("{file} still has conflict markers; resolve it, then run `rebase --continue`")]
    Unresolved { file: String },
    #[error("no rebase is in progress here")]
    NotInProgress,
    #[error("a rebase is already in progress; use `rebase --continue` or `rebase --abort`")]
    InProgress,
    #[error("{0} produced a diff that does not parse: {1}")]
    BadDiff(String, String),
    #[error(transparent)]
    Apply(#[from] crate::apply::ApplyError),
}

/// A rebase of `series` (recorded in `snapshots`) onto the tree at `src`.
#[derive(Debug, Clone)]
pub struct Rebase<'a> {
    pub series: &'a [Planned],
    pub snapshots: &'a Snapshots,
    /// The original patches directory, for each patch's description.
    pub patches_dir: &'a Path,
    /// The new version's source tree.
    pub src: &'a Path,
    /// Where the moved series is written, in the same layout as `patches/`.
    pub out: &'a Path,
    /// Bookkeeping: progress and the files of a paused patch.
    pub state: &'a Path,
    /// Where to record the series' images on the new version, so a later
    /// rebase can start from there.
    pub target: &'a Snapshots,
    pub on_conflict: OnConflict,
}

/// Runs a git subcommand with no user or system configuration, so output
/// does not depend on the machine's `diff.*` or `merge.*` settings.
fn git(args: &[&str], cwd: &Path) -> Result<std::process::Output, RebaseError> {
    Command::new("git")
        .args(args)
        .current_dir(cwd)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .output()
        .map_err(|e| RebaseError::Tool("git".into(), e.to_string()))
}

/// Three-way merge of one file. Returns the merged bytes and the number of conflicts.
fn merge(tmp: &Path, ours: &[u8], base: &[u8], theirs: &[u8]) -> Result<(Vec<u8>, u32), RebaseError> {
    merge_with(tmp, ours, base, theirs, None)
}

fn merge_with(
    tmp: &Path,
    ours: &[u8],
    base: &[u8],
    theirs: &[u8],
    favor: Option<&str>,
) -> Result<(Vec<u8>, u32), RebaseError> {
    fs::create_dir_all(tmp)?;
    for (name, bytes) in [("ours", ours), ("base", base), ("theirs", theirs)] {
        fs::write(tmp.join(name), bytes)?;
    }
    let mut args = vec!["merge-file", "-p"];
    args.extend(favor);
    args.extend(["-L", "new version", "-L", "base version", "-L", "patch", "ours", "base", "theirs"]);
    let out = git(&args, tmp)?;
    match out.status.code() {
        Some(n) if (0..=127).contains(&n) => Ok((out.stdout, u32::try_from(n).unwrap_or(0))),
        _ => Err(RebaseError::Tool("git merge-file".into(), String::from_utf8_lossy(&out.stderr).into_owned())),
    }
}

/// Unified diff (`-p1`, `a/` and `b/`) of one file from `old` to `new`.
fn file_diff(tmp: &Path, file: &str, old: Option<&[u8]>, new: Option<&[u8]>) -> Result<String, RebaseError> {
    if fs::exists(tmp)? {
        fs::remove_dir_all(tmp)?;
    }
    let a = format!("a/{file}");
    let b = format!("b/{file}");
    write_opt(&tmp.join(&a), old)?;
    write_opt(&tmp.join(&b), new)?;
    let left = if old.is_some() { a.as_str() } else { "/dev/null" };
    let right = if new.is_some() { b.as_str() } else { "/dev/null" };
    let out = git(
        &["diff", "--no-index", "--no-prefix", "--no-color", "--no-ext-diff", "--no-renames", "-U3", "--", left, right],
        tmp,
    )?;
    match out.status.code() {
        Some(0 | 1) => Ok(String::from_utf8_lossy(&out.stdout).into_owned()),
        _ => Err(RebaseError::Tool("git diff".into(), String::from_utf8_lossy(&out.stderr).into_owned())),
    }
}

/// The text of a patch file before its first diff: its description.
#[must_use]
pub fn preamble(patch_text: &str) -> &str {
    let mut at = 0;
    for line in patch_text.split_inclusive('\n') {
        if line.starts_with("diff --git ") || line.starts_with("--- ") || line.starts_with("Index: ") {
            break;
        }
        at += line.len();
    }
    &patch_text[..at]
}

/// Whether `bytes` still contain a conflict region written by `merge`.
#[must_use]
pub fn has_markers(bytes: &[u8]) -> bool {
    String::from_utf8_lossy(bytes)
        .lines()
        .any(|l| l.starts_with("<<<<<<< new version") || l.starts_with(">>>>>>> patch"))
}

/// One file of a patch: its path, its content before (ours) and its result.
type FileImages = (String, Option<Vec<u8>>, Option<Vec<u8>>);

/// What the merge decided for one file.
enum FileResult {
    Clean { result: Option<Vec<u8>>, merged: bool },
    Conflict { written: Option<Vec<u8>>, kind: ConflictKind },
}

fn move_file(
    tmp: &Path,
    ours: Option<&[u8]>,
    base: Option<&[u8]>,
    theirs: Option<&[u8]>,
) -> Result<FileResult, RebaseError> {
    use FileResult::{Clean, Conflict};
    if base == theirs || ours == theirs {
        // The patch does not change this file, or upstream already made the change.
        return Ok(Clean { result: ours.map(<[u8]>::to_vec), merged: false });
    }
    if ours == base {
        return Ok(Clean { result: theirs.map(<[u8]>::to_vec), merged: false });
    }
    Ok(match (ours, base, theirs) {
        (Some(o), Some(b), Some(t)) => {
            let (bytes, n) = merge(tmp, o, b, t)?;
            if n == 0 {
                Clean { result: Some(bytes), merged: true }
            } else {
                Conflict { written: Some(bytes), kind: ConflictKind::Text(n) }
            }
        }
        (None, Some(_), _) => Conflict { written: None, kind: ConflictKind::RemovedUpstream },
        (Some(o), None, Some(_)) => Conflict { written: Some(o.to_vec()), kind: ConflictKind::ExistsUpstream },
        // Deleting a file that upstream changed: keep upstream's file for a person to decide.
        (Some(o), Some(_), None) => Conflict { written: Some(o.to_vec()), kind: ConflictKind::Text(0) },
        // The rest have ours == base or base == theirs, both handled above.
        (None, None, _) | (_, None, None) => Clean { result: theirs.map(<[u8]>::to_vec), merged: false },
    })
}

/// Preview mode: the patch's side wins every conflict region.
fn settle(
    tmp: &Path,
    kind: &ConflictKind,
    ours: Option<&[u8]>,
    base: Option<&[u8]>,
    theirs: Option<&[u8]>,
) -> Result<Option<Vec<u8>>, RebaseError> {
    Ok(match (kind, ours, base, theirs) {
        (ConflictKind::Text(n), Some(o), Some(b), Some(t)) if *n > 0 => {
            Some(merge_with(tmp, o, b, t, Some("--theirs"))?.0)
        }
        // Delete-vs-modify and create-vs-exists: take the patch's result. A file
        // gone upstream stays gone: there is nothing to apply the change to.
        _ => theirs.map(<[u8]>::to_vec).filter(|_| ours.is_some() || base.is_none()),
    })
}

impl Rebase<'_> {
    fn state_file(&self) -> PathBuf {
        self.state.join("next")
    }

    fn ours_dir(&self) -> PathBuf {
        self.state.join("ours")
    }

    /// Patch index to resume at, if a rebase is in progress.
    ///
    /// # Errors
    /// I/O errors.
    pub fn in_progress(&self) -> Result<Option<usize>, RebaseError> {
        Ok(read_opt(&self.state_file())?.and_then(|b| String::from_utf8_lossy(&b).trim().parse().ok()))
    }

    /// Starts moving the series onto `src` (which must hold the new version, unpatched).
    ///
    /// # Errors
    /// [`RebaseError`].
    pub fn start(&self) -> Result<Progress, RebaseError> {
        if self.in_progress()?.is_some() {
            return Err(RebaseError::InProgress);
        }
        let have = self.snapshots.complete_prefix(self.series)?;
        if have < self.series.len() {
            return Err(RebaseError::Incomplete { have, need: self.series.len() });
        }
        if fs::exists(self.out)? {
            fs::remove_dir_all(self.out)?;
        }
        fs::create_dir_all(self.state)?;
        write_opt(&self.state.join("report"), Some(b""))?;
        self.run(0, false)
    }

    /// Continues after a person resolved the conflicts of the paused patch.
    ///
    /// # Errors
    /// [`RebaseError`].
    pub fn resume(&self) -> Result<Progress, RebaseError> {
        let index = self.in_progress()?.ok_or(RebaseError::NotInProgress)?;
        self.run(index, true)
    }

    fn report(&self) -> Result<Report, RebaseError> {
        let text = read_opt(&self.state.join("report"))?.unwrap_or_default();
        let patches = String::from_utf8_lossy(&text)
            .lines()
            .filter_map(|l| {
                let (o, rest) = l.split_once(' ')?;
                let p = rest.split('\t').next()?;
                let o = match o {
                    "unchanged" => Outcome::Unchanged,
                    "merged" => Outcome::Merged,
                    "upstreamed" => Outcome::Upstreamed,
                    "resolved" => Outcome::Resolved,
                    "conflicted" => Outcome::Conflicted,
                    _ => return None,
                };
                Some((p.to_owned(), o))
            })
            .collect();
        let conflicts = String::from_utf8_lossy(&text)
            .lines()
            .filter_map(|l| l.strip_prefix("conflicted "))
            .filter_map(|rest| {
                let mut parts = rest.split('\t');
                let p = parts.next()?.to_owned();
                Some((p, parts.map(str::to_owned).collect()))
            })
            .collect();
        Ok(Report { patches, conflicts })
    }

    fn note(&self, patch: &str, outcome: Outcome, files: &[String]) -> Result<(), RebaseError> {
        let word = match outcome {
            Outcome::Unchanged => "unchanged",
            Outcome::Merged => "merged",
            Outcome::Upstreamed => "upstreamed",
            Outcome::Resolved => "resolved",
            Outcome::Conflicted => "conflicted",
        };
        let path = self.state.join("report");
        let mut text = read_opt(&path)?.unwrap_or_default();
        let mut line = format!("{word} {patch}");
        for f in files {
            line.push('\t');
            line.push_str(f);
        }
        text.extend_from_slice(format!("{line}\n").as_bytes());
        write_opt(&path, Some(&text))?;
        Ok(())
    }

    /// Writes patch `p` of the new series from the before (`ours`) and after
    /// images of its files. Returns false if the patch came out empty.
    fn emit(&self, p: &Planned, images: &[FileImages]) -> Result<bool, RebaseError> {
        let tmp = self.state.join("tmp-diff");
        let mut body = String::new();
        for (file, old, new) in images {
            if old != new {
                body.push_str(&file_diff(&tmp, file, old.as_deref(), new.as_deref())?);
            }
        }
        if fs::exists(&tmp)? {
            fs::remove_dir_all(&tmp)?;
        }
        if body.is_empty() {
            return Ok(false);
        }
        tantalum_patchset::diff::parse_strict(&body)
            .map_err(|e| RebaseError::BadDiff(p.path.clone(), e.to_string()))?;
        let original = fs::read_to_string(self.patches_dir.join(&p.path))?;
        let text = format!("{}{body}", preamble(&original));
        write_opt(&self.out.join(&p.path), Some(text.as_bytes()))?;
        Ok(true)
    }

    fn run(&self, start: usize, resolving: bool) -> Result<Progress, RebaseError> {
        let tmp = self.state.join("tmp-merge");
        for (i, p) in self.series.iter().enumerate().skip(start) {
            let mut images = Vec::new();
            let mut conflicts = Vec::new();
            let mut any_merged = false;
            if resolving && i == start {
                // Results are what the person left in the tree; "ours" was saved when pausing.
                for file in &p.touches {
                    let now = read_opt(&self.src.join(file))?;
                    if now.as_deref().is_some_and(has_markers) {
                        return Err(RebaseError::Unresolved { file: file.clone() });
                    }
                    let ours = read_opt(&self.ours_dir().join(file))?;
                    images.push((file.clone(), ours, now));
                }
            } else {
                for file in &p.touches {
                    let ours = read_opt(&self.src.join(file))?;
                    let base = self.snapshots.image(i, Stage::Pre, file)?;
                    let theirs = self.snapshots.image(i, Stage::Post, file)?;
                    match move_file(&tmp, ours.as_deref(), base.as_deref(), theirs.as_deref())? {
                        FileResult::Clean { result, merged } => {
                            any_merged |= merged;
                            images.push((file.clone(), ours, result));
                        }
                        FileResult::Conflict { written, kind } => {
                            let written = if self.on_conflict == OnConflict::PreferPatch {
                                settle(&tmp, &kind, ours.as_deref(), base.as_deref(), theirs.as_deref())?
                            } else {
                                written
                            };
                            conflicts.push(Conflict { file: file.clone(), kind });
                            images.push((file.clone(), ours, written));
                        }
                    }
                }
            }
            // The tree still holds "ours": that is this patch's before-image on the new version.
            self.target.record(i, p, self.src, Stage::Pre)?;
            // Write every file's result into the tree (conflicted ones with markers).
            for (file, _, result) in &images {
                write_opt(&self.src.join(file), result.as_deref())?;
            }
            if !conflicts.is_empty() && self.on_conflict == OnConflict::Pause {
                let ours = self.ours_dir();
                if fs::exists(&ours)? {
                    fs::remove_dir_all(&ours)?;
                }
                for (file, before, _) in &images {
                    write_opt(&ours.join(file), before.as_deref())?;
                }
                write_opt(&self.state_file(), Some(i.to_string().as_bytes()))?;
                return Ok(Progress::Paused { index: i, patch: p.path.clone(), conflicts, report: self.report()? });
            }
            let emitted = self.emit(p, &images)?;
            let outcome = if !conflicts.is_empty() {
                Outcome::Conflicted
            } else if !emitted {
                Outcome::Upstreamed
            } else if resolving && i == start {
                Outcome::Resolved
            } else if any_merged {
                Outcome::Merged
            } else {
                Outcome::Unchanged
            };
            self.target.record(i, p, self.src, Stage::Post)?;
            let files: Vec<String> = conflicts.iter().map(|c| c.file.clone()).collect();
            self.note(&p.path, outcome, &files)?;
            write_opt(&self.state_file(), Some((i + 1).to_string().as_bytes()))?;
        }
        let report = self.report()?;
        fs::remove_dir_all(self.state)?;
        Ok(Progress::Done(report))
    }

    /// Abandons a paused rebase and puts every file it touched back to the
    /// new version's unpatched content.
    ///
    /// # Errors
    /// [`RebaseError::NotInProgress`] or I/O errors.
    pub fn abort(&self) -> Result<usize, RebaseError> {
        let index = self.in_progress()?.ok_or(RebaseError::NotInProgress)?;
        let upto = (index + 1).min(self.series.len());
        let mut restored = std::collections::BTreeSet::new();
        for (i, p) in self.series[..upto].iter().enumerate() {
            for file in &p.touches {
                if restored.contains(file) || !self.target.has(i, p, Stage::Pre)? {
                    continue;
                }
                write_opt(&self.src.join(file), self.target.image(i, Stage::Pre, file)?.as_deref())?;
                restored.insert(file.clone());
            }
        }
        fs::remove_dir_all(self.state)?;
        Ok(restored.len())
    }
}

/// Puts every file the series touches back to its unpatched content, from
/// the snapshots: the starting point for syncing the checkout to another version.
///
/// # Errors
/// I/O errors.
pub fn restore_pristine(snapshots: &Snapshots, series: &[Planned], src: &Path) -> Result<usize, RebaseError> {
    let files = snapshots.pristine(series)?;
    for (file, content) in &files {
        write_opt(&src.join(file), content.as_deref())?;
    }
    Ok(files.len())
}

/// The patches `stamp` records, in order. Each is looked up among `known`
/// (every patch in `patches/`); one that was edited or removed since it was
/// applied is rebuilt from its snapshot, which records the files it
/// touched, so it can still be undone.
///
/// # Errors
/// [`crate::apply::ApplyError::NotInSeries`] for a recorded patch that is
/// neither known nor fully snapshotted, or I/O errors.
pub fn recorded_patches(stamp: &str, known: &[Planned], snapshots: &Snapshots) -> Result<Vec<Planned>, RebaseError> {
    let mut out = Vec::new();
    for (index, line) in stamp.lines().filter(|l| !l.trim().is_empty()).enumerate() {
        if let Some(p) = known.iter().find(|p| crate::apply::stamp_line(p) == line) {
            out.push(p.clone());
            continue;
        }
        let touches = snapshots
            .recorded_touches(index, line)?
            .ok_or_else(|| crate::apply::ApplyError::NotInSeries(line.to_owned()))?;
        let (sha256, path) = line.split_once(' ').unwrap_or((line, ""));
        out.push(Planned {
            path: path.to_owned(),
            diff: String::new(),
            modifies: Vec::new(),
            creates: Vec::new(),
            touches,
            sha256: sha256.to_owned(),
        });
    }
    Ok(out)
}

/// Undoes the series that `src`'s stamp records, whatever the series in
/// `patches/` looks like now: every file it touched goes back to its content
/// before the first recorded patch that touched it, and the stamp is removed,
/// so `patch` starts again from the top. Branding is not undone; run `brand`
/// again after `patch`. Returns how many files were restored. Patches
/// skipped or edited since they were applied are still undone.
///
/// # Errors
/// [`crate::apply::ApplyError::NotInSeries`] if a recorded patch is neither
/// in `patches_dir` nor fully snapshotted, or I/O errors.
pub fn reset_series(snapshots: &Snapshots, patches_dir: &Path, src: &Path) -> Result<usize, RebaseError> {
    let stamp_path = src.join(crate::apply::STAMP);
    let Some(stamp) = read_opt(&stamp_path)? else {
        return Ok(0);
    };
    let known = crate::apply::known_patches(patches_dir)?;
    let recorded = recorded_patches(&String::from_utf8_lossy(&stamp), &known, snapshots)?;
    let n = restore_pristine(snapshots, &recorded, src)?;
    write_opt(&stamp_path, None)?;
    Ok(n)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_preamble_is_everything_before_the_first_diff() {
        let p = "From: x\nSubject: y\n\nWhy.\n---\n a | 1\ndiff --git a/a b/a\n--- a/a\n+++ b/a\n";
        assert_eq!(preamble(p), "From: x\nSubject: y\n\nWhy.\n---\n a | 1\n");
        assert_eq!(preamble("--- a/x\n+++ b/x\n"), "");
    }

    #[test]
    fn conflict_markers_are_detected() {
        assert!(has_markers(b"a\n<<<<<<< new version\nx\n=======\ny\n>>>>>>> patch\n"));
        assert!(!has_markers(b"a\n// <<<<<<< not at line start\n"));
    }

    #[test]
    fn file_level_decisions() {
        let dir = tempfile::tempdir().unwrap();
        let t = dir.path();
        let clean = |r: FileResult| match r {
            FileResult::Clean { result, merged } => (result, merged),
            FileResult::Conflict { kind, .. } => panic!("unexpected conflict {kind:?}"),
        };
        let conflict = |r: FileResult| match r {
            FileResult::Conflict { kind, .. } => kind,
            FileResult::Clean { .. } => panic!("expected a conflict"),
        };
        // Upstream unchanged: the patch's result.
        assert_eq!(
            clean(move_file(t, Some(b"a\n"), Some(b"a\n"), Some(b"b\n")).unwrap()),
            (Some(b"b\n".to_vec()), false)
        );
        // Upstream already has it.
        assert_eq!(
            clean(move_file(t, Some(b"b\n"), Some(b"a\n"), Some(b"b\n")).unwrap()),
            (Some(b"b\n".to_vec()), false)
        );
        // Upstream edited elsewhere: merged.
        let (r, merged) =
            clean(move_file(t, Some(b"0\na\nx\ny\nz\n"), Some(b"a\nx\ny\nz\n"), Some(b"a\nx\ny\nZ\n")).unwrap());
        assert_eq!((r.unwrap(), merged), (b"0\na\nx\ny\nZ\n".to_vec(), true));
        // Same line edited both ways.
        assert_eq!(conflict(move_file(t, Some(b"c\n"), Some(b"a\n"), Some(b"b\n")).unwrap()), ConflictKind::Text(1));
        // File gone upstream; file created on both sides.
        assert_eq!(conflict(move_file(t, None, Some(b"a\n"), Some(b"b\n")).unwrap()), ConflictKind::RemovedUpstream);
        assert_eq!(conflict(move_file(t, Some(b"x\n"), None, Some(b"y\n")).unwrap()), ConflictKind::ExistsUpstream);
        // Created by the patch, absent upstream: created.
        assert_eq!(clean(move_file(t, None, None, Some(b"y\n")).unwrap()), (Some(b"y\n".to_vec()), false));
    }
}
