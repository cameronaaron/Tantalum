//! Keeps the Vanadium patches in step with GrapheneOS/Vanadium.
//!
//! It covers `patches/third_party/vanadium` (shared with Linux) and
//! `patches/macos/vanadium`. Patches are matched by name without their
//! number, `modified-*` ones are left alone, and by default it syncs from
//! Vanadium's release tag for our Chromium version. It also lists Vanadium
//! patches we don't carry, and writes nothing without `--write`.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

use regex::Regex;
use thiserror::Error;

/// Where Vanadium is fetched from.
pub const REPO_URL: &str = "https://github.com/GrapheneOS/Vanadium.git";

#[derive(Debug, Error)]
pub enum VanadiumError {
    #[error("{0}: {1}")]
    Io(PathBuf, std::io::Error),
    #[error("{0}: expected a name like 0123-what-it-does.patch")]
    BadName(String),
    #[error("Vanadium has two patches named like {0:?}: {1} and {2}")]
    DuplicateKey(String, String, String),
    #[error("{0} must contain exactly one line `commit <40 hex digits> (<YYYY-MM-DD>)`")]
    NoCommitLine(String),
    #[error("{0:?} is not a git revision this tool accepts (letters, digits, . _ / -; not starting with -)")]
    BadRevision(String),
}

/// The directories under `patches/` that hold Vanadium patches.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Group {
    ThirdParty,
    Macos,
}

impl Group {
    #[must_use]
    pub const fn dir(self) -> &'static str {
        match self {
            Self::ThirdParty => "third_party/vanadium",
            Self::Macos => "macos/vanadium",
        }
    }
}

/// A local patch whose Vanadium version differs in name, content or both.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Update {
    pub group: Group,
    pub from: String,
    pub to: String,
    pub content_changed: bool,
    /// The files differ, but the lines they add and remove are the same, in
    /// the same files and hunks: only index hashes, hunk positions, context
    /// lines (as `refresh` re-fits them) or the message moved. Not a
    /// modification of what the patch does.
    pub same_changes: bool,
}

/// A Vanadium patch that no local directory carries.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Candidate {
    pub name: String,
    pub subject: String,
    /// Every file it touches only builds for Android.
    pub android_only: bool,
}

/// What a sync would do.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Plan {
    pub unchanged: usize,
    pub updates: Vec<Update>,
    /// Local patches Vanadium no longer has.
    pub removals: Vec<(Group, String)>,
    /// Vanadium's `args.gn` differs from the copy in `macos/vanadium`.
    pub args_gn_changed: bool,
    /// Vanadium's licence files that are missing from, or differ from the
    /// copies in, `third_party/vanadium`.
    pub licenses_changed: Vec<String>,
    pub not_carried: Vec<Candidate>,
}

/// `0123-name.patch` → `name.patch`.
fn key(name: &str) -> Option<&str> {
    let b = name.as_bytes();
    (b.len() > 5 && b[..4].iter().all(u8::is_ascii_digit) && b[4] == b'-').then(|| &name[5..])
}

fn read(path: &Path) -> Result<Vec<u8>, VanadiumError> {
    fs::read(path).map_err(|e| VanadiumError::Io(path.to_path_buf(), e))
}

/// Vanadium's licence files: `LICENSE` and every `LICENSE.*` at its root.
fn license_names(upstream: &Path) -> Result<Vec<String>, VanadiumError> {
    let mut out = Vec::new();
    for entry in fs::read_dir(upstream).map_err(|e| VanadiumError::Io(upstream.to_path_buf(), e))? {
        let entry = entry.map_err(|e| VanadiumError::Io(upstream.to_path_buf(), e))?;
        let name = entry.file_name().to_string_lossy().into_owned();
        if (name == "LICENSE" || name.starts_with("LICENSE.")) && entry.path().is_file() {
            out.push(name);
        }
    }
    out.sort();
    Ok(out)
}

fn patch_names(dir: &Path) -> Result<Vec<String>, VanadiumError> {
    let mut out = Vec::new();
    if !dir.is_dir() {
        return Ok(out);
    }
    for entry in fs::read_dir(dir).map_err(|e| VanadiumError::Io(dir.to_path_buf(), e))? {
        let entry = entry.map_err(|e| VanadiumError::Io(dir.to_path_buf(), e))?;
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.ends_with(".patch") && entry.path().is_file() {
            out.push(name);
        }
    }
    out.sort();
    Ok(out)
}

/// The patch's `Subject:`, without `[PATCH]` and with folded lines joined.
#[must_use]
pub fn subject(text: &str) -> String {
    static SUBJECT: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?m)^Subject: (?:\[PATCH[^\]]*\] )?(.*(?:\n [^\n]+)*)").unwrap_or_else(|_| unreachable!())
    });
    SUBJECT
        .captures(text)
        .and_then(|c| c.get(1))
        .map(|m| m.as_str().split_whitespace().collect::<Vec<_>>().join(" "))
        .unwrap_or_default()
}

/// Whether two patch texts make the same changes: same files, same hunk
/// bodies in the same order, wherever the hunks start.
fn same_changes(a: &[u8], b: &[u8]) -> bool {
    use tantalum_patchset::diff::{Line, parse};
    let shape = |t: &[u8]| {
        parse(&String::from_utf8_lossy(t)).ok().map(|files| {
            files
                .into_iter()
                .map(|f| {
                    let changes = |h: tantalum_patchset::diff::Hunk| {
                        h.lines.into_iter().filter(|l| !matches!(l, Line::Context(_))).collect::<Vec<_>>()
                    };
                    (f.old_path, f.new_path, f.hunks.into_iter().map(changes).collect::<Vec<_>>())
                })
                .collect::<Vec<_>>()
        })
    };
    matches!((shape(a), shape(b)), (Some(x), Some(y)) if x == y)
}

fn normalised(subject: &str) -> String {
    subject.to_lowercase().chars().filter(char::is_ascii_alphanumeric).collect()
}

fn touched_files(text: &str) -> Vec<String> {
    static FILE: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?m)^(?:\+\+\+ b/|--- a/)(\S+)").unwrap_or_else(|_| unreachable!()));
    let set: BTreeSet<String> =
        FILE.captures_iter(text).filter_map(|c| c.get(1)).map(|m| m.as_str().to_owned()).collect();
    set.into_iter().collect()
}

/// True for a path that only builds for Android (or the Android WebView).
#[must_use]
pub fn is_android_only_source(path: &str) -> bool {
    const DIRS: [&str; 5] = ["android", "android_webview", "java", "javatests", "res"];
    let segments: Vec<&str> = path.split('/').collect();
    let (dirs, file) = segments.split_at(segments.len().saturating_sub(1));
    let file = file.first().copied().unwrap_or("");
    let stem_android = file.rsplit_once('.').is_some_and(|(stem, ext)| {
        matches!(ext, "cc" | "h" | "mm" | "gn" | "gni")
            && stem.rsplit_once("_android").is_some_and(|(_, rest)| {
                rest.is_empty()
                    || rest
                        .strip_prefix('_')
                        .is_some_and(|r| !r.is_empty() && r.bytes().all(|b| b.is_ascii_lowercase()))
            })
    });
    dirs.iter().any(|d| DIRS.contains(d))
        || stem_android
        || ["chrome/android", "build/android", "weblayer"].iter().any(|p| path.starts_with(p))
        || [".java", ".aidl"].iter().any(|e| path.ends_with(e))
        || path.contains("android_webview")
        || path.contains("AndroidManifest")
}

/// Compares a Vanadium checkout (`upstream`, its root) with `patches/`.
///
/// # Errors
/// Unreadable files, or names that do not follow Vanadium's numbering.
pub fn plan(upstream: &Path, patches: &Path) -> Result<Plan, VanadiumError> {
    let upstream_dir = upstream.join("patches");
    let mut by_key: BTreeMap<String, String> = BTreeMap::new();
    for name in patch_names(&upstream_dir)? {
        let k = key(&name).ok_or_else(|| VanadiumError::BadName(name.clone()))?.to_owned();
        if let Some(other) = by_key.insert(k.clone(), name.clone()) {
            return Err(VanadiumError::DuplicateKey(k, other, name));
        }
    }

    let mut out = Plan::default();
    let mut carried_keys = BTreeSet::new();
    let mut carried_subjects = BTreeSet::new();
    for group in [Group::ThirdParty, Group::Macos] {
        let dir = patches.join(group.dir());
        for name in patch_names(&dir)? {
            let local = read(&dir.join(&name))?;
            carried_subjects.insert(normalised(&subject(&String::from_utf8_lossy(&local))));
            if name.starts_with("modified-") {
                continue;
            }
            let k = key(&name).ok_or_else(|| VanadiumError::BadName(format!("{}/{name}", group.dir())))?;
            carried_keys.insert(k.to_owned());
            match by_key.get(k) {
                None => out.removals.push((group, name)),
                Some(remote) => {
                    let theirs = read(&upstream_dir.join(remote))?;
                    let content_changed = theirs != local;
                    if *remote == name && !content_changed {
                        out.unchanged += 1;
                    } else {
                        let same_changes = same_changes(&theirs, &local);
                        out.updates.push(Update {
                            group,
                            from: name,
                            to: remote.clone(),
                            content_changed,
                            same_changes,
                        });
                    }
                }
            }
        }
    }

    for (k, name) in &by_key {
        if carried_keys.contains(k) {
            continue;
        }
        let text = String::from_utf8_lossy(&read(&upstream_dir.join(name))?).into_owned();
        let subject = subject(&text);
        if carried_subjects.contains(&normalised(&subject)) {
            continue; // carried under another name, e.g. as a modified-* patch
        }
        let files = touched_files(&text);
        let android_only = !files.is_empty() && files.iter().all(|f| is_android_only_source(f));
        out.not_carried.push(Candidate { name: name.clone(), subject, android_only });
    }

    // In Vanadium's order.
    out.not_carried.sort_by(|a, b| a.name.cmp(&b.name));

    let ours = patches.join(Group::Macos.dir()).join("args.gn");
    let theirs = upstream.join("args.gn");
    out.args_gn_changed = ours.is_file() && theirs.is_file() && read(&ours)? != read(&theirs)?;

    let local = patches.join(Group::ThirdParty.dir());
    for name in license_names(upstream)? {
        let mine = local.join(&name);
        if !mine.is_file() || read(&mine)? != read(&upstream.join(&name))? {
            out.licenses_changed.push(name);
        }
    }
    Ok(out)
}

/// Replaces the `commit <sha> (<date>)` line in a README.
///
/// # Errors
/// [`VanadiumError::NoCommitLine`] unless exactly one such line exists.
pub fn stamp_commit(readme: &str, what: &str, commit: &str, date: &str) -> Result<String, VanadiumError> {
    static LINE: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"commit [0-9a-f]{40} \(\d{4}-\d{2}-\d{2}\)").unwrap_or_else(|_| unreachable!()));
    if LINE.find_iter(readme).count() != 1 {
        return Err(VanadiumError::NoCommitLine(what.to_owned()));
    }
    Ok(LINE.replace(readme, format!("commit {commit} ({date})").as_str()).into_owned())
}

/// A revision that is safe to hand to `git fetch` (no option injection).
///
/// # Errors
/// [`VanadiumError::BadRevision`].
pub fn check_revision(rev: &str) -> Result<&str, VanadiumError> {
    let ok = !rev.is_empty()
        && !rev.starts_with('-')
        && !rev.contains("..")
        && rev.bytes().all(|b| b.is_ascii_alphanumeric() || b"._/-".contains(&b));
    if ok { Ok(rev) } else { Err(VanadiumError::BadRevision(rev.to_owned())) }
}

/// Carries out `plan`: copies updated patches, licence files and `args.gn` from
/// `upstream`, deletes removed ones, and renames renumbered paths in
/// `manifest` (the text of `macos/patches.toml`). Returns the new manifest.
///
/// # Errors
/// I/O errors.
pub fn write(plan: &Plan, upstream: &Path, patches: &Path, manifest: &str) -> Result<String, VanadiumError> {
    let io = |p: &Path| {
        let p = p.to_path_buf();
        move |e| VanadiumError::Io(p, e)
    };
    let mut manifest = manifest.to_owned();
    for u in &plan.updates {
        let dir = patches.join(u.group.dir());
        let src = upstream.join("patches").join(&u.to);
        let dst = dir.join(&u.to);
        fs::copy(&src, &dst).map_err(io(&dst))?;
        if u.from != u.to {
            let old = dir.join(&u.from);
            fs::remove_file(&old).map_err(io(&old))?;
            manifest = manifest
                .replace(&format!("\"{}/{}\"", u.group.dir(), u.from), &format!("\"{}/{}\"", u.group.dir(), u.to));
        }
    }
    for (group, name) in &plan.removals {
        let path = patches.join(group.dir()).join(name);
        fs::remove_file(&path).map_err(io(&path))?;
    }
    if plan.args_gn_changed {
        let dst = patches.join(Group::Macos.dir()).join("args.gn");
        fs::copy(upstream.join("args.gn"), &dst).map_err(io(&dst))?;
    }
    for name in &plan.licenses_changed {
        let dst = patches.join(Group::ThirdParty.dir()).join(name);
        fs::copy(upstream.join(name), &dst).map_err(io(&dst))?;
    }
    Ok(manifest)
}

/// Refuses `--write` from a Vanadium revision other than its release for
/// `series`, the Chromium version the patch series targets (a tag
/// `<series>.N`, as `refs/tags/<series>.N` or bare). `rev` is `None` for a
/// local checkout. Otherwise a branch already moved past Vanadium's newest
/// tag would get its hand-moved patches replaced with older ones.
///
/// # Errors
/// A message saying why, and that `--any-version` overrides it.
pub fn check_write_revision(rev: Option<&str>, series: &str) -> Result<(), String> {
    let tag = rev.map(|r| r.strip_prefix("refs/tags/").unwrap_or(r));
    let is_release = tag
        .and_then(|t| t.strip_prefix(series)?.strip_prefix('.'))
        .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()));
    if is_release {
        return Ok(());
    }
    let what = rev.map_or_else(|| "a local Vanadium checkout".to_owned(), |r| format!("Vanadium {r}"));
    Err(format!(
        "{what} is not Vanadium's release for {series}, the version the series targets \
         (macos/chromium-version.txt); writing would carry another version's patches into it. \
         Compare without --write, or pass --any-version"
    ))
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    #[test]
    fn only_the_series_release_may_be_written() {
        use super::check_write_revision as c;
        let s = "161.0.8219.4";
        assert!(c(Some("refs/tags/161.0.8219.4.0"), s).is_ok());
        assert!(c(Some("161.0.8219.4.2"), s).is_ok());
        for bad in [
            "refs/tags/159.0.8154.112.0",
            "main",
            "refs/tags/161.0.8219.40.0",
            "161.0.8219.4",
            "161.0.8219.4.",
            "161.0.8219.4.x",
        ] {
            let err = c(Some(bad), s).unwrap_err();
            assert!(err.contains("--any-version") && err.contains(bad), "{bad}: {err}");
        }
        assert!(c(None, s).unwrap_err().contains("local"));
    }

    fn patch(subject: &str, file: &str) -> String {
        format!(
            "From 0 Mon Sep 17 00:00:00 2001\nSubject: [PATCH] {subject}\n---\n--- a/{file}\n+++ b/{file}\n@@ -1 +1 @@\n-a\n+b\n"
        )
    }

    struct Trees {
        _root: tempfile::TempDir,
        upstream: PathBuf,
        patches: PathBuf,
    }

    fn trees(upstream: &[(&str, String)], third: &[(&str, String)], macos: &[(&str, String)]) -> Trees {
        let root = tempfile::tempdir().unwrap();
        let up = root.path().join("Vanadium");
        let patches = root.path().join("patches");
        for (dir, files) in [
            (up.join("patches"), upstream),
            (patches.join(Group::ThirdParty.dir()), third),
            (patches.join(Group::Macos.dir()), macos),
        ] {
            fs::create_dir_all(&dir).unwrap();
            for (name, text) in files {
                fs::write(dir.join(name), text).unwrap();
            }
        }
        Trees { upstream: up, patches, _root: root }
    }

    #[test]
    fn names_are_matched_without_their_number() {
        assert_eq!(key("0123-disable-x.patch"), Some("disable-x.patch"));
        assert_eq!(key("modified-disable-x.patch"), None);
        assert_eq!(key("123-x.patch"), None);
    }

    #[test]
    fn a_sync_updates_renumbers_removes_and_lists_what_is_not_carried() {
        let a = patch("Disable A", "chrome/a.cc");
        let b = patch("Disable B", "chrome/b.cc");
        let t = trees(
            &[
                ("0001-disable-a.patch", a.clone()),
                ("0007-disable-b.patch", b.replace("@@ -1 +1 @@", "@@ -1,1 +1,1 @@").replace("-a\n+b", "-a\n+B")),
                ("0009-disable-c.patch", patch("Disable C", "net/c.cc")),
                ("0010-android-only.patch", patch("Android thing", "chrome/android/java/X.java")),
                ("0011-renamed-upstream.patch", patch("Kept As Modified", "x/y.cc")),
            ],
            &[
                ("0001-disable-a.patch", a),
                ("0002-disable-b.patch", b),
                ("0003-gone.patch", patch("Gone", "z.cc")),
                ("modified-kept-as-modified.patch", patch("Kept as modified", "x/y.cc")),
            ],
            &[],
        );
        let p = plan(&t.upstream, &t.patches).unwrap();
        assert_eq!(p.unchanged, 1);
        assert_eq!(
            p.updates,
            vec![Update {
                group: Group::ThirdParty,
                from: "0002-disable-b.patch".into(),
                to: "0007-disable-b.patch".into(),
                content_changed: true,
                same_changes: false,
            }]
        );
        assert_eq!(p.removals, vec![(Group::ThirdParty, "0003-gone.patch".into())]);
        let names: Vec<(&str, bool)> = p.not_carried.iter().map(|c| (c.name.as_str(), c.android_only)).collect();
        assert_eq!(names, vec![("0009-disable-c.patch", false), ("0010-android-only.patch", true)]);

        let manifest = "path = \"third_party/vanadium/0002-disable-b.patch\"\n";
        let new = write(&p, &t.upstream, &t.patches, manifest).unwrap();
        assert_eq!(new, "path = \"third_party/vanadium/0007-disable-b.patch\"\n");
        let dir = t.patches.join(Group::ThirdParty.dir());
        let mut left = patch_names(&dir).unwrap();
        left.sort();
        assert_eq!(left, ["0001-disable-a.patch", "0007-disable-b.patch", "modified-kept-as-modified.patch"]);
        assert!(fs::read_to_string(dir.join("0007-disable-b.patch")).unwrap().ends_with("+B\n"));
        // Synced: nothing left to do.
        let again = plan(&t.upstream, &t.patches).unwrap();
        assert!(again.updates.is_empty() && again.removals.is_empty(), "{again:?}");
    }

    #[test]
    fn vanadiums_licence_files_are_copied_byte_for_byte() {
        let t = trees(&[], &[], &[]);
        fs::write(t.upstream.join("LICENSE"), "Copyright 2016-2026 GrapheneOS\n").unwrap();
        fs::write(t.upstream.join("LICENSE.GPL-2.0"), "GPL\n").unwrap();
        fs::write(t.upstream.join("LICENSE.FTL-note"), "FTL\n").unwrap();
        fs::write(t.upstream.join("README.md"), "not a licence\n").unwrap();
        let local = t.patches.join(Group::ThirdParty.dir());
        fs::write(local.join("LICENSE"), "Copyright 2016-2025 GrapheneOS").unwrap();
        fs::write(local.join("LICENSE.GPL-2.0"), "GPL\n").unwrap();

        let p = plan(&t.upstream, &t.patches).unwrap();
        // Changed, missing; the identical GPL text and the README are not listed.
        assert_eq!(p.licenses_changed, ["LICENSE", "LICENSE.FTL-note"]);
        write(&p, &t.upstream, &t.patches, "").unwrap();
        for name in ["LICENSE", "LICENSE.FTL-note", "LICENSE.GPL-2.0"] {
            assert_eq!(fs::read(local.join(name)).unwrap(), fs::read(t.upstream.join(name)).unwrap(), "{name}");
        }
        assert!(!local.join("README.md").exists());
        assert!(plan(&t.upstream, &t.patches).unwrap().licenses_changed.is_empty());
    }

    #[test]
    fn a_patch_that_only_moved_is_told_apart_from_one_that_changed() {
        let moved =
            patch("X", "a.cc").replace("@@ -1 +1 @@", "@@ -7 +7 @@").replace("Subject:", "Date: later\nSubject:");
        let t = trees(&[("0001-x.patch", moved)], &[("0001-x.patch", patch("X", "a.cc"))], &[]);
        let p = plan(&t.upstream, &t.patches).unwrap();
        assert!(p.updates[0].content_changed && p.updates[0].same_changes, "{p:?}");
    }

    /// `refresh` re-fits context lines to a new Chromium; the patch still
    /// adds and removes the same lines. A changed added line is a change.
    #[test]
    fn refitted_context_is_not_a_change_but_a_changed_line_is() {
        let with = |ctx: &str, add: &str| {
            format!(
                "From 0 Mon Sep 17 00:00:00 2001\nSubject: [PATCH] X\n---\n--- a/a.cc\n+++ b/a.cc\n@@ -1,2 +1,2 @@\n {ctx}\n-a\n+{add}\n"
            )
        };
        let t = trees(&[("0001-x.patch", with("upstream", "b"))], &[("0001-x.patch", with("moved", "b"))], &[]);
        assert!(plan(&t.upstream, &t.patches).unwrap().updates[0].same_changes);
        let t = trees(&[("0001-x.patch", with("upstream", "b"))], &[("0001-x.patch", with("upstream", "c"))], &[]);
        assert!(!plan(&t.upstream, &t.patches).unwrap().updates[0].same_changes);
    }

    #[test]
    fn the_macos_group_and_args_gn_are_synced_too() {
        let t = trees(
            &[("0303-disable-x.patch", patch("X", "a.cc"))],
            &[],
            &[("0300-disable-x.patch", patch("X", "a.cc"))],
        );
        fs::write(t.upstream.join("args.gn"), "a = true\n").unwrap();
        fs::write(t.patches.join("macos/vanadium/args.gn"), "a = false\n").unwrap();
        let p = plan(&t.upstream, &t.patches).unwrap();
        assert_eq!(p.updates.len(), 1);
        assert_eq!(p.updates[0].group, Group::Macos);
        assert!(!p.updates[0].content_changed);
        assert!(p.args_gn_changed);
        write(&p, &t.upstream, &t.patches, "").unwrap();
        assert_eq!(fs::read_to_string(t.patches.join("macos/vanadium/args.gn")).unwrap(), "a = true\n");
        assert_eq!(patch_names(&t.patches.join("macos/vanadium")).unwrap(), ["0303-disable-x.patch"]);
    }

    #[test]
    fn badly_named_or_duplicate_upstream_patches_stop_the_sync() {
        let t = trees(&[("readme.patch", patch("X", "a.cc"))], &[], &[]);
        assert!(matches!(plan(&t.upstream, &t.patches), Err(VanadiumError::BadName(_))));
        let t = trees(&[("0001-x.patch", patch("X", "a.cc")), ("0002-x.patch", patch("Y", "b.cc"))], &[], &[]);
        assert!(matches!(plan(&t.upstream, &t.patches), Err(VanadiumError::DuplicateKey(..))));
    }

    #[test]
    fn android_paths_are_recognised() {
        for p in [
            "chrome/android/java/src/Foo.java",
            "android_webview/browser/aw.cc",
            "components/foo/android/bar.cc",
            "chrome/browser/foo_android.cc",
            "chrome/browser/foo_android_bar.h",
            "chrome/android/BUILD.gn",
        ] {
            assert!(is_android_only_source(p), "{p}");
        }
        for p in ["chrome/browser/foo.cc", "chrome/browser/androidx_thing.cc", "net/base/features.cc", "res.cc"] {
            assert!(!is_android_only_source(p), "{p}");
        }
    }

    #[test]
    fn subjects_are_unfolded() {
        assert_eq!(subject("Subject: [PATCH] Disable the\n thing by default\n\nbody"), "Disable the thing by default");
    }

    #[test]
    fn the_readme_commit_line_is_replaced_once() {
        let r = "from Vanadium\ncommit 112d89e35f651ac4d3b46d59cca592cb63f26e75 (2026-12-17). Like\n";
        let sha = "a".repeat(40);
        assert_eq!(
            stamp_commit(r, "README", &sha, "2027-01-02").unwrap(),
            format!("from Vanadium\ncommit {sha} (2027-01-02). Like\n")
        );
        assert!(stamp_commit("no line", "README", &sha, "2027-01-02").is_err());
    }

    #[test]
    fn revisions_cannot_inject_options() {
        assert!(check_revision("main").is_ok());
        assert!(check_revision("112d89e35f651ac4d3b46d59cca592cb63f26e75").is_ok());
        assert!(check_revision("refs/tags/159.0.8154.112.0").is_ok());
        for bad in ["", "--upload-pack=x", "a b", "a..b", "a;b"] {
            assert!(check_revision(bad).is_err(), "{bad}");
        }
    }
}
