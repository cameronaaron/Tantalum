#![forbid(unsafe_code)]
#![allow(clippy::unwrap_used, clippy::expect_used)] // test-only crate

//! End to end on a miniature tree: apply a series with the build's applier
//! while recording images, let "upstream" move on, rebase the series onto it,
//! resolve the one conflict, and check that the moved series is a faithful,
//! self-contained patch series for the new version.

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

use tantalum_build::apply::{self, Applier, apply_series, planned_series};
use tantalum_build::rebase::{ConflictKind, OnConflict, Outcome, Progress, Rebase, reset_series, restore_pristine};
use tantalum_build::snapshot::{Snapshots, write_opt};

fn bsd() -> Applier<'static> {
    Applier::System(Path::new("/usr/bin/patch"))
}

fn lines(ls: &[&str]) -> String {
    ls.iter().map(|l| format!("{l}\n")).collect()
}

fn a_cc(top: &[&str], a2: &str, a5: &str, a9: &str) -> String {
    let mut v: Vec<&str> = top.to_vec();
    v.extend(["a1", a2, "a3", "a4", a5, "a6", "a7", "a8", a9, "a10"]);
    lines(&v)
}

/// The base version: what the series was written against.
fn base_tree() -> BTreeMap<&'static str, String> {
    BTreeMap::from([
        ("lib/a.cc", a_cc(&[], "a2", "a5", "a9")),
        ("lib/b.cc", lines(&["b1", "x", "b3"])),
        ("lib/same.cc", lines(&["s1", "s2", "s3", "s4"])),
    ])
}

/// The new version: an inserted line and an edit near patch 1 in a.cc,
/// patch 4's change already made in b.cc, a different edit to patch 5's line.
fn new_tree() -> BTreeMap<&'static str, String> {
    BTreeMap::from([
        ("lib/a.cc", a_cc(&["n0"], "a2-new", "a5", "a9")),
        ("lib/b.cc", lines(&["b1", "y", "b3"])),
        ("lib/same.cc", lines(&["s1", "s2", "U3", "s4"])),
    ])
}

const P1: &str = "Subject: Edit a5\n\nWhy this matters.\n---\n\
--- a/lib/a.cc\n+++ b/lib/a.cc\n@@ -2,7 +2,7 @@\n a2\n a3\n a4\n-a5\n+A5\n a6\n a7\n a8\n";
const P2: &str = "--- /dev/null\n+++ b/lib/new.cc\n@@ -0,0 +1,2 @@\n+new1\n+new2\n";
const P3: &str = "--- a/lib/a.cc\n+++ b/lib/a.cc\n@@ -6,5 +6,5 @@\n a6\n a7\n a8\n-a9\n+A9\n a10\n";
const P4: &str = "--- a/lib/b.cc\n+++ b/lib/b.cc\n@@ -1,3 +1,3 @@\n b1\n-x\n+y\n b3\n";
const P5: &str = "--- a/lib/same.cc\n+++ b/lib/same.cc\n@@ -1,4 +1,4 @@\n s1\n s2\n-s3\n+P3\n s4\n";

fn write_tree(src: &Path, tree: &BTreeMap<&str, String>) {
    for (f, c) in tree {
        write_opt(&src.join(f), Some(c.as_bytes())).unwrap();
    }
}

fn read_tree(src: &Path) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    for e in walk(src) {
        let rel = e.strip_prefix(src).unwrap().to_string_lossy().into_owned();
        if rel.starts_with('.') {
            continue;
        }
        out.insert(rel, fs::read_to_string(&e).unwrap());
    }
    out
}

fn walk(dir: &Path) -> Vec<std::path::PathBuf> {
    let mut out = Vec::new();
    for e in fs::read_dir(dir).unwrap() {
        let p = e.unwrap().path();
        if p.is_dir() { out.extend(walk(&p)) } else { out.push(p) }
    }
    out
}

struct Setup {
    _dir: tempfile::TempDir,
    root: std::path::PathBuf,
}

impl Setup {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().to_path_buf();
        let patches = root.join("patches");
        fs::create_dir_all(patches.join("third_party/vanadium")).unwrap();
        for (name, text) in [("1-a5", P1), ("2-new", P2), ("3-a9", P3), ("4-b", P4), ("5-same", P5)] {
            write_opt(&patches.join(format!("trivalent/{name}.patch")), Some(text.as_bytes())).unwrap();
        }
        write_tree(&root.join("src"), &base_tree());
        Self { _dir: dir, root }
    }

    fn p(&self, rel: &str) -> std::path::PathBuf {
        self.root.join(rel)
    }

    /// Applies the series to the base tree, recording images, then moves the
    /// tree to the new version the way `rebase` does (restore, then sync).
    fn applied_then_upstream_moved(&self) -> Vec<apply::Planned> {
        let series = planned_series(&self.p("patches")).unwrap();
        assert_eq!(series.len(), 5);
        let base = Snapshots::new(self.p("snap/base"));
        apply_series(Applier::DEFAULT, &self.p("src"), &series, Some(&base), |_, _| {}).unwrap();
        let n = restore_pristine(&base, &series, &self.p("src")).unwrap();
        assert_eq!(n, 4, "a.cc, new.cc, b.cc, same.cc");
        fs::remove_file(self.p("src").join(apply::STAMP)).unwrap();
        assert_eq!(read_tree(&self.p("src")), base_tree().into_iter().map(|(k, v)| (k.to_owned(), v)).collect());
        write_tree(&self.p("src"), &new_tree());
        series
    }
}

fn job<'a>(s: &'a Setup, series: &'a [apply::Planned], base: &'a Snapshots, target: &'a Snapshots) -> Rebase<'a> {
    // Leak the paths for the borrow: fine in a test.
    let leak = |p: std::path::PathBuf| -> &'a Path { Box::leak(p.into_boxed_path()) };
    Rebase {
        series,
        snapshots: base,
        patches_dir: leak(s.p("patches")),
        src: leak(s.p("src")),
        out: leak(s.p("moved/patches")),
        state: leak(s.p("moved/state")),
        target,
        on_conflict: OnConflict::Pause,
    }
}

/// A patch added to the middle of the series after the tree was patched
/// shifts every later patch's number, and the snapshots are numbered by the
/// applied order: the reset must follow the stamp, not the new series.
#[test]
fn a_reset_after_the_series_gained_a_patch_gives_back_the_unpatched_tree() {
    let s = Setup::new();
    let series = planned_series(&s.p("patches")).unwrap();
    let base = Snapshots::new(s.p("snap/base"));
    apply_series(Applier::DEFAULT, &s.p("src"), &series, Some(&base), |_, _| {}).unwrap();
    // "15-b" sorts between "1-a5" and "2-new".
    let p6 = "--- a/lib/b.cc\n+++ b/lib/b.cc\n@@ -1,3 +1,4 @@\n b1\n x\n+inserted\n b3\n";
    write_opt(&s.p("patches/trivalent/15-b.patch"), Some(p6.as_bytes())).unwrap();
    let grown = planned_series(&s.p("patches")).unwrap();
    assert_eq!(grown[1].path, "trivalent/15-b.patch");
    let err = apply_series(Applier::DEFAULT, &s.p("src"), &grown, Some(&base), |_, _| {}).unwrap_err();
    assert!(err.to_string().contains("patch --reset"), "{err}");

    assert_eq!(reset_series(&base, &s.p("patches"), &s.p("src")).unwrap(), 4, "a.cc, new.cc, b.cc, same.cc");
    assert_eq!(read_tree(&s.p("src")), base_tree().into_iter().map(|(k, v)| (k.to_owned(), v)).collect());
    assert!(!s.p("src").join(apply::STAMP).exists());
    // And the grown series now applies from the top.
    apply_series(Applier::DEFAULT, &s.p("src"), &grown, Some(&base), |_, _| {}).unwrap();
}

/// Re-patching after a patch was added to the middle of the series keeps
/// the mtime of every file whose bytes end up the same, so ninja does not
/// rebuild what depends on them; the file the new patch changes gets a new
/// one.
#[test]
fn a_reapply_keeps_the_mtime_of_files_that_end_up_the_same() {
    use tantalum_build::times;
    let s = Setup::new();
    let series = planned_series(&s.p("patches")).unwrap();
    let base = Snapshots::new(s.p("snap/base"));
    apply_series(Applier::DEFAULT, &s.p("src"), &series, Some(&base), |_, _| {}).unwrap();
    let old = std::time::SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_000_000);
    let files = ["lib/a.cc", "lib/new.cc", "lib/b.cc", "lib/same.cc"];
    for f in files {
        std::fs::File::options().write(true).open(s.p("src").join(f)).unwrap().set_modified(old).unwrap();
    }
    let p6 = "--- a/lib/b.cc\n+++ b/lib/b.cc\n@@ -1,3 +1,4 @@\n b1\n x\n+inserted\n b3\n";
    write_opt(&s.p("patches/trivalent/15-b.patch"), Some(p6.as_bytes())).unwrap();
    let grown = planned_series(&s.p("patches")).unwrap();
    let rels = series.iter().chain(&grown).flat_map(|p| p.touches.iter().cloned()).collect();
    let before = times::capture(&s.p("src"), &rels).unwrap();

    reset_series(&base, &s.p("patches"), &s.p("src")).unwrap();
    apply_series(Applier::DEFAULT, &s.p("src"), &grown, Some(&base), |_, _| {}).unwrap();
    assert_eq!(before.restore_unchanged().unwrap(), 3);

    let mtime = |f: &str| std::fs::metadata(s.p("src").join(f)).unwrap().modified().unwrap();
    for f in ["lib/a.cc", "lib/new.cc", "lib/same.cc"] {
        assert_eq!(mtime(f), old, "{f}");
    }
    assert_ne!(mtime("lib/b.cc"), old, "b.cc changed, so ninja must see a new mtime");
}

/// A checkout patched while a patch was in the series, reset after the
/// macOS manifest started skipping it: the reset still undoes that patch,
/// whose diff it finds among all patches, not only the current series.
#[test]
fn a_reset_undoes_a_patch_the_manifest_now_skips() {
    let s = Setup::new();
    // A path the embedded manifest marks `skip`.
    let skipped = "trivalent/fixes/remove-sysroot-dependency.patch";
    let text = "--- /dev/null\n+++ b/lib/skipped.cc\n@@ -0,0 +1 @@\n+skipped\n";
    write_opt(&s.p("patches").join(skipped), Some(text.as_bytes())).unwrap();
    let known = apply::known_patches(&s.p("patches")).unwrap();
    assert!(known.iter().any(|p| p.path == skipped));
    assert!(planned_series(&s.p("patches")).unwrap().iter().all(|p| p.path != skipped));
    let base = Snapshots::new(s.p("snap/base"));
    apply_series(Applier::DEFAULT, &s.p("src"), &known, Some(&base), |_, _| {}).unwrap();
    assert!(s.p("src/lib/skipped.cc").exists());

    reset_series(&base, &s.p("patches"), &s.p("src")).unwrap();
    assert_eq!(read_tree(&s.p("src")), base_tree().into_iter().map(|(k, v)| (k.to_owned(), v)).collect());
    assert!(!s.p("src").join(apply::STAMP).exists());
}

/// A patch edited after it was applied: its snapshot records which files
/// the old version touched, created ones included, so the reset still
/// gives back the unpatched tree.
#[test]
fn a_reset_undoes_a_patch_edited_since_it_was_applied() {
    let s = Setup::new();
    let series = planned_series(&s.p("patches")).unwrap();
    assert_eq!(series[1].path, "trivalent/2-new.patch");
    let base = Snapshots::new(s.p("snap/base"));
    apply_series(Applier::DEFAULT, &s.p("src"), &series, Some(&base), |_, _| {}).unwrap();
    assert!(s.p("src/lib/new.cc").exists());
    // The edited patch creates a different file: only the snapshot knows
    // the old one made lib/new.cc.
    write_opt(&s.p("patches/trivalent/2-new.patch"), Some(P2.replace("lib/new.cc", "lib/other.cc").as_bytes()))
        .unwrap();
    reset_series(&base, &s.p("patches"), &s.p("src")).unwrap();
    assert_eq!(read_tree(&s.p("src")), base_tree().into_iter().map(|(k, v)| (k.to_owned(), v)).collect());
    assert!(!s.p("src").join(apply::STAMP).exists());
}

/// Without a complete snapshot of the edited patch, which files its old
/// version created is unknown, so the reset refuses rather than guess.
#[test]
fn a_reset_refuses_when_an_edited_patch_has_no_snapshot() {
    let s = Setup::new();
    let series = planned_series(&s.p("patches")).unwrap();
    let base = Snapshots::new(s.p("snap/base"));
    apply_series(Applier::DEFAULT, &s.p("src"), &series, Some(&base), |_, _| {}).unwrap();
    write_opt(&s.p("patches/trivalent/2-new.patch"), Some(P2.replace("new2", "changed").as_bytes())).unwrap();
    fs::remove_file(s.p("snap/base/0001/post.done")).unwrap();
    let err = reset_series(&base, &s.p("patches"), &s.p("src")).unwrap_err();
    assert!(err.to_string().contains("2-new.patch"), "{err}");
    assert!(s.p("src").join(apply::STAMP).exists(), "nothing is undone on refusal");
}

#[test]
fn restoring_from_the_images_gives_back_the_unpatched_tree() {
    // Checked inside applied_then_upstream_moved.
    Setup::new().applied_then_upstream_moved();
}

#[test]
fn the_series_moves_to_the_new_version_and_stays_a_real_series() {
    let s = Setup::new();
    let series = s.applied_then_upstream_moved();
    let base = Snapshots::new(s.p("snap/base"));
    let target = Snapshots::new(s.p("snap/new"));
    let r = job(&s, &series, &base, &target);

    let Progress::Paused { index, patch, conflicts, report } = r.start().unwrap() else {
        panic!("expected a pause on patch 5")
    };
    assert_eq!((index, patch.as_str()), (4, "trivalent/5-same.patch"));
    assert_eq!(conflicts.len(), 1);
    assert_eq!(conflicts[0].file, "lib/same.cc");
    assert_eq!(conflicts[0].kind, ConflictKind::Text(1));
    let outcomes: Vec<Outcome> = report.patches.iter().map(|(_, o)| *o).collect();
    assert_eq!(outcomes, [Outcome::Merged, Outcome::Unchanged, Outcome::Merged, Outcome::Upstreamed]);

    // --continue with the markers still there is refused.
    assert!(r.resume().unwrap_err().to_string().contains("conflict markers"));
    fs::write(s.p("src/lib/same.cc"), lines(&["s1", "s2", "U3+P3", "s4"])).unwrap();
    let Progress::Done(report) = r.resume().unwrap() else { panic!("expected done") };
    assert_eq!(report.patches.last().unwrap(), &("trivalent/5-same.patch".to_owned(), Outcome::Resolved));
    assert!(!s.p("moved/state").exists(), "state is cleaned up");

    // The tree is the new version with every change carried over.
    let moved_tree = read_tree(&s.p("src"));
    assert_eq!(moved_tree["lib/a.cc"], a_cc(&["n0"], "a2-new", "A5", "A9"));
    assert_eq!(moved_tree["lib/new.cc"], lines(&["new1", "new2"]));
    assert_eq!(moved_tree["lib/b.cc"], lines(&["b1", "y", "b3"]));

    // Patch 4 is upstream now, so the moved series drops it; descriptions are kept.
    assert!(!s.p("moved/patches/trivalent/4-b.patch").exists());
    let p1 = fs::read_to_string(s.p("moved/patches/trivalent/1-a5.patch")).unwrap();
    assert!(p1.starts_with("Subject: Edit a5\n\nWhy this matters.\n---\n"), "{p1}");
    assert!(p1.contains(" a2-new\n"), "context is the new version's: {p1}");

    // The property that matters: the moved series, applied by plain `patch`
    // to a fresh copy of the new version, gives exactly the moved tree. It
    // is regenerated from the images, so its context is exact: the Rust
    // applier must need no fuzz for it either.
    fs::create_dir_all(s.p("moved/patches/third_party/vanadium")).unwrap();
    let moved_series = planned_series(&s.p("moved/patches")).unwrap();
    assert_eq!(moved_series.len(), 4);
    let fresh = s.p("fresh");
    write_tree(&fresh, &new_tree());
    apply_series(bsd(), &fresh, &moved_series, None, |_, _| {}).unwrap();
    assert_eq!(read_tree(&fresh), moved_tree);
    let exact = s.p("exact");
    write_tree(&exact, &new_tree());
    apply_series(Applier::Rust { max_fuzz: 0 }, &exact, &moved_series, None, |_, _| {}).unwrap();
    assert_eq!(read_tree(&exact), moved_tree);

    // The new version's images are complete, so the next rebase can start here.
    assert_eq!(target.complete_prefix(&series).unwrap(), series.len());
    restore_pristine(&target, &series, &s.p("src")).unwrap();
    assert_eq!(read_tree(&s.p("src")), new_tree().into_iter().map(|(k, v)| (k.to_owned(), v)).collect());
}

#[test]
fn abort_puts_the_new_version_back() {
    let s = Setup::new();
    let series = s.applied_then_upstream_moved();
    let base = Snapshots::new(s.p("snap/base"));
    let target = Snapshots::new(s.p("snap/new"));
    let r = job(&s, &series, &base, &target);
    assert!(matches!(r.start().unwrap(), Progress::Paused { .. }));
    assert!(r.start().unwrap_err().to_string().contains("in progress"));
    let restored = r.abort().unwrap();
    assert_eq!(restored, 4);
    assert_eq!(read_tree(&s.p("src")), new_tree().into_iter().map(|(k, v)| (k.to_owned(), v)).collect());
    assert!(r.resume().unwrap_err().to_string().contains("no rebase"));
}

#[test]
fn a_rebase_needs_complete_images() {
    let s = Setup::new();
    let series = planned_series(&s.p("patches")).unwrap();
    let empty = Snapshots::new(s.p("snap/none"));
    let target = Snapshots::new(s.p("snap/new"));
    let err = job(&s, &series, &empty, &target).start().unwrap_err().to_string();
    assert!(err.contains("0 of 5"), "{err}");
}

#[test]
fn preview_reports_every_conflict_in_one_run() {
    let s = Setup::new();
    let series = s.applied_then_upstream_moved();
    let base = Snapshots::new(s.p("snap/base"));
    let target = Snapshots::new(s.p("snap/new"));
    let r = Rebase { on_conflict: OnConflict::PreferPatch, ..job(&s, &series, &base, &target) };
    let Progress::Done(report) = r.start().unwrap() else { panic!("preview never pauses") };
    let outcomes: Vec<Outcome> = report.patches.iter().map(|(_, o)| *o).collect();
    assert_eq!(
        outcomes,
        [Outcome::Merged, Outcome::Unchanged, Outcome::Merged, Outcome::Upstreamed, Outcome::Conflicted]
    );
    assert_eq!(report.conflicts, vec![("trivalent/5-same.patch".to_owned(), vec!["lib/same.cc".to_owned()])]);
    // Settled toward the patch, so later patches see the patch's line.
    assert_eq!(fs::read_to_string(s.p("src/lib/same.cc")).unwrap(), lines(&["s1", "s2", "P3", "s4"]));
}

#[test]
fn preview_needs_only_the_touched_files_of_each_version() {
    use tantalum_build::preview::{PreviewDirs, run};
    let s = Setup::new();
    let series = planned_series(&s.p("patches")).unwrap();
    let dirs = PreviewDirs { root: s.p("preview") };
    let (base, new) = (base_tree(), new_tree());
    let mut asked = Vec::new();
    let (report, fuzzed) = run(
        &series,
        &s.p("patches"),
        &dirs,
        Applier::DEFAULT,
        &mut |f| {
            asked.push(f.to_owned());
            Ok(base.get(f).map(|c| c.as_bytes().to_vec()))
        },
        &mut |f| Ok(new.get(f).map(|c| c.as_bytes().to_vec())),
    )
    .unwrap();
    assert_eq!(asked, ["lib/a.cc", "lib/new.cc", "lib/b.cc", "lib/same.cc"]);
    assert!(fuzzed.is_empty(), "{fuzzed:?}");
    assert_eq!(report.conflicts.len(), 1);
    assert_eq!(report.patches.len(), 5);
    // The checkout itself is never touched.
    assert_eq!(read_tree(&s.p("src")), base.into_iter().map(|(k, v)| (k.to_owned(), v)).collect());
}

#[test]
fn preview_says_when_the_series_does_not_fit_its_own_base() {
    use tantalum_build::preview::{PreviewDirs, PreviewError, run};
    let s = Setup::new();
    let series = planned_series(&s.p("patches")).unwrap();
    let dirs = PreviewDirs { root: s.p("preview") };
    let new = new_tree();
    // Use the new version as the "base": patch 4 (x -> y) cannot apply there.
    let err = run(
        &series,
        &s.p("patches"),
        &dirs,
        Applier::DEFAULT,
        &mut |f| Ok(new.get(f).map(|c| c.as_bytes().to_vec())),
        &mut |f| Ok(new.get(f).map(|c| c.as_bytes().to_vec())),
    )
    .unwrap_err();
    assert!(matches!(err, PreviewError::Base(_)), "{err}");
}
