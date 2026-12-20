//! Applies every patch in the series with both the Rust applier and the
//! system `patch`, and checks the results match line for line. Each file's
//! original text is rebuilt from the hunks themselves, so no checkout is
//! needed.
#![forbid(unsafe_code)]
#![allow(clippy::unwrap_used, clippy::expect_used)] // test-only crate

use std::fs;
use std::path::{Path, PathBuf};

use tantalum_build::apply::{self, Applier, Planned};

fn bsd() -> Applier<'static> {
    Applier::System(Path::new("/usr/bin/patch"))
}
const EXACT: Applier<'static> = Applier::Rust { max_fuzz: 0 };
use tantalum_patchset::diff::{self, FilePatch, Line};

struct Images {
    before: Option<String>,
    after: String,
}

fn filler(n: u32) -> String {
    format!("/* trivalent filler line {n} */")
}

/// Rebuilds the file before and after the patch.
fn images(file: &FilePatch) -> Images {
    let mut before = Vec::new();
    let mut after = Vec::new();
    let mut old_line = 1u32; // next line number in the old file
    let (mut old_nonl, mut new_nonl) = (false, false);
    for h in &file.hunks {
        // For an insertion-only hunk (old_len 0), old_start is the line it follows.
        let first = if h.old_len == 0 { h.old_start + 1 } else { h.old_start };
        while old_line < first {
            before.push(filler(old_line));
            after.push(filler(old_line));
            old_line += 1;
        }
        let mut prev: Option<&Line> = None;
        for l in &h.lines {
            match l {
                Line::Context(t) => {
                    before.push(t.clone());
                    after.push(t.clone());
                }
                Line::Removed(t) => before.push(t.clone()),
                Line::Added(t) => after.push(t.clone()),
                Line::NoNewline => match prev {
                    Some(Line::Context(_)) => (old_nonl, new_nonl) = (true, true),
                    Some(Line::Removed(_)) => old_nonl = true,
                    Some(Line::Added(_)) => new_nonl = true,
                    _ => {}
                },
            }
            prev = Some(l);
        }
        old_line += h.old_len;
    }
    // Trailing filler, unless the file ends inside the last hunk: short
    // trailing context means end of file, and `patch` anchors such a hunk
    // there, so filler after it would fail a correct patch.
    let ends_in_hunk = old_nonl
        || new_nonl
        || file.hunks.iter().any(|h| h.padded > 0)
        || file.hunks.last().is_some_and(|h| {
            let is_context = |l: &&Line| matches!(l, Line::Context(_));
            let leading = h.lines.iter().take_while(is_context).count();
            let trailing = h.lines.iter().rev().take_while(is_context).count();
            trailing < leading || trailing == 0
        });
    if file.old_path.is_some() && !ends_in_hunk {
        for n in 0..3 {
            before.push(filler(old_line + n));
            after.push(filler(old_line + n));
        }
    }
    let join = |v: Vec<String>, nonl: bool| {
        let mut s = v.join("\n");
        if !nonl && !v.is_empty() {
            s.push('\n');
        }
        s
    };
    Images { before: file.old_path.as_ref().map(|_| join(before, old_nonl)), after: join(after, new_nonl) }
}

fn check(how: Applier<'_>, p: &Planned, root: &Path) {
    let files = diff::parse(&p.diff).unwrap();
    let src = root.join(p.path.replace('/', "__"));
    let mut expected = Vec::new();
    for f in &files {
        let img = images(f);
        if let (Some(path), Some(before)) = (&f.old_path, &img.before) {
            let full = src.join(path);
            fs::create_dir_all(full.parent().unwrap()).unwrap();
            fs::write(&full, before).unwrap();
        }
        if let Some(path) = &f.new_path {
            expected.push((src.join(path), img.after));
        }
    }
    fs::create_dir_all(&src).unwrap();
    if let Err(e) = apply::apply_one(how, &src, p) {
        let mut rejects = String::new();
        for f in &files {
            if let Some(path) = &f.new_path
                && let Ok(r) = fs::read_to_string(src.join(format!("{path}.rej")))
            {
                rejects.push_str(&r);
            }
        }
        panic!("{e}\nrejects:\n{rejects}");
    }
    for (path, want) in expected {
        let got = fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
        assert!(got == want, "{}: {} differs from the expected result", p.path, path.display());
    }
}

#[test]
fn every_macos_patch_applies_with_bsd_patch_and_gives_the_expected_text() {
    let patches = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../patches");
    let series = apply::planned_series(&patches).unwrap();
    assert!(series.len() > 100);
    let root = tempfile::tempdir().unwrap();
    for p in &series {
        check(bsd(), p, &root.path().join("bsd"));
    }
}

/// The synthetic files hold each hunk's text exactly once, so the Rust
/// applier must place every hunk with no fuzz and no ambiguity.
#[test]
fn every_macos_patch_applies_exactly_with_the_rust_applier() {
    let patches = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../patches");
    let series = apply::planned_series(&patches).unwrap();
    let root = tempfile::tempdir().unwrap();
    for p in &series {
        check(EXACT, p, &root.path().join("rust"));
    }
}

#[test]
fn the_series_resumes_and_refuses_a_changed_prefix() {
    let root = tempfile::tempdir().unwrap();
    let src = root.path();
    fs::write(src.join("f.txt"), "a\nb\nc\n").unwrap();
    let mk = |path: &str, from: &str, to: &str| {
        let text = format!("--- a/f.txt\n+++ b/f.txt\n@@ -1,3 +1,3 @@\n a\n-{from}\n+{to}\n c\n");
        let files = diff::parse(&text).unwrap();
        let rendered = diff::render(&files);
        Planned {
            path: path.into(),
            sha256: format!("{:x}", sha2_digest(&rendered)),
            diff: rendered,
            modifies: vec!["f.txt".into()],
            creates: vec![],
            touches: vec!["f.txt".into()],
        }
    };
    let series = vec![mk("one.patch", "b", "B"), mk("two.patch", "B", "BB")];
    let run = |s: &[Planned]| apply::apply_series(EXACT, src, s, None, |_, _| {});
    assert_eq!(run(&series[..1]).unwrap().count, 1);
    assert_eq!(run(&series).unwrap().count, 1);
    assert_eq!(fs::read_to_string(src.join("f.txt")).unwrap(), "a\nBB\nc\n");
    assert_eq!(run(&series).unwrap().count, 0);

    let changed = vec![mk("one.patch", "b", "X"), series[1].clone()];
    assert!(matches!(run(&changed), Err(apply::ApplyError::StampMismatch { index: 1, .. })));
}

#[test]
fn a_patch_that_does_not_fit_fails_loudly_and_is_not_recorded() {
    let root = tempfile::tempdir().unwrap();
    let src = root.path();
    fs::write(src.join("f.txt"), "x\ny\nz\n").unwrap();
    let text = "--- a/f.txt\n+++ b/f.txt\n@@ -1,3 +1,3 @@\n a\n-b\n+B\n c\n";
    let rendered = diff::render(&diff::parse(text).unwrap());
    let p = Planned {
        path: "bad.patch".into(),
        sha256: "0".into(),
        diff: rendered,
        modifies: vec!["f.txt".into()],
        creates: vec![],
        touches: vec!["f.txt".into()],
    };
    let err = apply::apply_series(bsd(), src, std::slice::from_ref(&p), None, |_, _| {}).unwrap_err();
    assert!(matches!(err, apply::ApplyError::Failed { .. }), "{err}");
    assert_eq!(fs::read_to_string(src.join(apply::STAMP)).unwrap_or_default(), "");
    let err = apply::apply_series(apply::Applier::DEFAULT, src, &[p], None, |_, _| {}).unwrap_err();
    assert!(matches!(err, apply::ApplyError::Hunk { .. }), "{err}");
    assert_eq!(fs::read_to_string(src.join(apply::STAMP)).unwrap_or_default(), "");
}

#[test]
fn a_missing_target_file_is_an_error_not_a_skip() {
    let root = tempfile::tempdir().unwrap();
    let text = "--- a/absent.txt\n+++ b/absent.txt\n@@ -1 +1 @@\n-a\n+b\n";
    let rendered = diff::render(&diff::parse(text).unwrap());
    let p = Planned {
        path: "p.patch".into(),
        sha256: "0".into(),
        diff: rendered,
        modifies: vec!["absent.txt".into()],
        creates: vec![],
        touches: vec!["absent.txt".into()],
    };
    for how in [bsd(), EXACT] {
        assert!(matches!(apply::apply_one(how, root.path(), &p), Err(apply::ApplyError::MissingFile { .. })));
    }
}

fn planned(text: &str) -> Planned {
    let files = diff::parse(text).unwrap();
    let rendered = diff::render(&files);
    let mut touches = Vec::new();
    for f in &files {
        for path in [&f.old_path, &f.new_path].into_iter().flatten() {
            if !touches.contains(path) {
                touches.push(path.clone());
            }
        }
    }
    Planned {
        path: "p.patch".into(),
        sha256: "0".into(),
        diff: rendered,
        modifies: files.iter().filter_map(|f| f.old_path.clone()).collect(),
        creates: files.iter().filter(|f| f.old_path.is_none()).filter_map(|f| f.new_path.clone()).collect(),
        touches,
    }
}

/// `patch` writes the files that applied and leaves `.rej` files for the
/// rest; the Rust applier writes nothing unless every file applies.
#[test]
fn a_patch_that_fails_in_one_file_leaves_every_file_untouched() {
    let root = tempfile::tempdir().unwrap();
    let src = root.path();
    fs::write(src.join("a.txt"), "1\n2\n3\n").unwrap();
    fs::write(src.join("b.txt"), "x\ny\nz\n").unwrap();
    let p = planned(
        "--- a/a.txt\n+++ b/a.txt\n@@ -1,3 +1,3 @@\n 1\n-2\n+TWO\n 3\n\
         --- a/b.txt\n+++ b/b.txt\n@@ -1,3 +1,3 @@\n x\n-not here\n+Y\n z\n",
    );
    let err = apply::apply_one(apply::Applier::DEFAULT, src, &p).unwrap_err();
    assert!(matches!(&err, apply::ApplyError::Hunk { file, .. } if file == "b.txt"), "{err}");
    assert_eq!(fs::read_to_string(src.join("a.txt")).unwrap(), "1\n2\n3\n");
    assert_eq!(fs::read_to_string(src.join("b.txt")).unwrap(), "x\ny\nz\n");
}

/// Two sections for one file apply one after the other, with either applier.
#[test]
fn two_sections_for_one_file_apply_in_order() {
    let p = planned(
        "--- a/f.txt\n+++ b/f.txt\n@@ -1,3 +1,3 @@\n 1\n-2\n+TWO\n 3\n\
         --- a/f.txt\n+++ b/f.txt\n@@ -1,3 +1,3 @@\n 1\n-TWO\n+2b\n 3\n",
    );
    for how in [bsd(), EXACT] {
        let root = tempfile::tempdir().unwrap();
        fs::write(root.path().join("f.txt"), "1\n2\n3\n").unwrap();
        apply::apply_one(how, root.path(), &p).unwrap();
        assert_eq!(fs::read_to_string(root.path().join("f.txt")).unwrap(), "1\n2b\n3\n", "{how:?}");
    }
}

#[test]
fn fuzz_is_reported_and_can_be_refused() {
    let root = tempfile::tempdir().unwrap();
    let src = root.path();
    fs::write(src.join("f.txt"), "renamed\nb\nc\nd\ne\n").unwrap();
    let p = planned("--- a/f.txt\n+++ b/f.txt\n@@ -1,5 +1,5 @@\n a\n b\n-c\n+C\n d\n e\n");
    assert!(matches!(
        apply::apply_one(EXACT, src, &p),
        Err(apply::ApplyError::Hunk { source: tantalum_patchset::apply::HunkError::NoMatch { .. }, .. })
    ));
    let fuzzed = apply::apply_one(apply::Applier::DEFAULT, src, &p).unwrap();
    assert_eq!(fuzzed.len(), 1);
    assert_eq!((fuzzed[0].file.as_str(), fuzzed[0].placement.fuzz), ("f.txt", 1));
    assert_eq!(fs::read_to_string(src.join("f.txt")).unwrap(), "renamed\nb\nC\nd\ne\n");
}

#[test]
fn a_path_that_leaves_the_source_tree_is_refused() {
    let root = tempfile::tempdir().unwrap();
    let src = root.path().join("src");
    fs::create_dir_all(&src).unwrap();
    fs::write(root.path().join("outside.txt"), "a\n").unwrap();
    let p = planned("--- a/../outside.txt\n+++ b/../outside.txt\n@@ -1 +1 @@\n-a\n+b\n");
    for how in [bsd(), apply::Applier::DEFAULT] {
        assert!(matches!(apply::apply_one(how, &src, &p), Err(apply::ApplyError::UnsafePath { .. })));
    }
    assert_eq!(fs::read_to_string(root.path().join("outside.txt")).unwrap(), "a\n");
}

fn sha2_digest(s: &str) -> impl std::fmt::LowerHex {
    use sha2::{Digest, Sha256};
    Sha256::digest(s.as_bytes())
}
