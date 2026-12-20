//! Enforces that no crate of ours contains `unsafe` code.
//!
//! The compiler enforces it through `[workspace.lints.rust] unsafe_code =
//! "forbid"`, but only for crates that opt in with `[lints] workspace = true`.
//! This test makes the opt-in mandatory, requires the crate-level attribute as
//! a second guard, and rejects any attempt to allow unsafe code.
#![forbid(unsafe_code)]
#![allow(clippy::unwrap_used, clippy::expect_used)] // test-only crate

use std::fs;
use std::path::{Path, PathBuf};

fn workspace_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn rust_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = fs::read_dir(dir) else { return };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            rust_files(&path, out);
        } else if path.extension().is_some_and(|e| e == "rs") {
            out.push(path);
        }
    }
}

fn crate_dirs() -> Vec<PathBuf> {
    let mut dirs: Vec<PathBuf> = fs::read_dir(workspace_root().join("crates"))
        .unwrap()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.join("Cargo.toml").is_file())
        .collect();
    dirs.sort();
    dirs
}

#[test]
fn the_workspace_forbids_unsafe_code() {
    let manifest = fs::read_to_string(workspace_root().join("Cargo.toml")).unwrap();
    let parsed: toml::Table = manifest.parse().unwrap();
    let level = parsed["workspace"]["lints"]["rust"]["unsafe_code"].as_str();
    assert_eq!(level, Some("forbid"));
}

#[test]
fn every_crate_inherits_the_workspace_lints() {
    let dirs = crate_dirs();
    // Every crate must be a workspace member, or its lints go unchecked here.
    let manifest: toml::Table = fs::read_to_string(workspace_root().join("Cargo.toml")).unwrap().parse().unwrap();
    let mut members: Vec<PathBuf> = manifest["workspace"]["members"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| workspace_root().join(m.as_str().unwrap()))
        .collect();
    members.sort();
    assert!(!dirs.is_empty());
    assert_eq!(dirs, members, "crates/ and [workspace] members must list the same crates");
    for dir in dirs {
        let text = fs::read_to_string(dir.join("Cargo.toml")).unwrap();
        let parsed: toml::Table = text.parse().unwrap();
        let inherits = parsed.get("lints").and_then(|l| l.get("workspace")).and_then(toml::Value::as_bool);
        assert_eq!(inherits, Some(true), "{} must set [lints] workspace = true", dir.display());
    }
}

#[test]
fn every_crate_root_carries_forbid_unsafe_code() {
    for dir in crate_dirs() {
        let mut roots = Vec::new();
        for candidate in ["src/lib.rs", "src/main.rs"] {
            let p = dir.join(candidate);
            if p.is_file() {
                roots.push(p);
            }
        }
        for sub in ["src/bin", "tests", "examples", "benches"] {
            let d = dir.join(sub);
            if let Ok(entries) = fs::read_dir(&d) {
                roots.extend(entries.flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|e| e == "rs")));
            }
        }
        assert!(!roots.is_empty(), "{} has no crate roots", dir.display());
        for root in roots {
            let text = fs::read_to_string(&root).unwrap();
            assert!(text.contains("#![forbid(unsafe_code)]"), "{} lacks #![forbid(unsafe_code)]", root.display());
        }
    }
}

/// Every place in `text` that uses or re-allows unsafe code, however it is
/// spaced: the word followed by a block, `fn`, `impl`, `extern` or `trait`,
/// the word used as an attribute wrapper (as in `no_mangle` attributes), or a
/// lint level that lowers `unsafe_code`.
fn unsafe_uses(text: &str) -> Vec<String> {
    let word = ["un", "safe"].concat();
    let is_ident = |c: char| c.is_alphanumeric() || c == '_';
    let mut found = Vec::new();
    for (at, _) in text.match_indices(word.as_str()) {
        let before = text[..at].chars().next_back();
        let rest = &text[at + word.len()..];
        if before.is_some_and(is_ident) || rest.chars().next().is_some_and(is_ident) {
            continue;
        }
        let next = rest.trim_start();
        let next_word: String = next.chars().take_while(|c| is_ident(*c)).collect();
        if next.starts_with('{')
            || next.starts_with('(')
            || ["fn", "impl", "extern", "trait"].contains(&next_word.as_str())
        {
            let line = text[..at].matches('\n').count() + 1;
            found.push(format!("line {line}: {}", rest.lines().next().unwrap_or("").trim()));
        }
    }
    let squeezed: String = text.chars().filter(|c| !c.is_whitespace()).collect();
    for level in ["allow", "warn", "expect"] {
        if squeezed.contains(&format!("{level}({word}_code")) {
            found.push(format!("{level}({word}_code)"));
        }
    }
    found
}

#[test]
fn the_unsafe_scan_catches_every_spelling() {
    let w = ["un", "safe"].concat();
    for bad in [
        format!("fn f() {{ {w}{{ g() }} }}"),
        format!("fn f() {{ {w}\n    {{ g() }} }}"),
        format!("{w}  fn g() {{}}"),
        format!("pub {w} extern \"C\" fn g();"),
        format!("{w} impl Send for X {{}}"),
        format!("{w} trait T {{}}"),
        format!("#[{w}(no_mangle)]"),
        format!("#![allow( {w}_code )]"),
        format!("#[expect({w}_code)]"),
    ] {
        assert!(!unsafe_uses(&bad).is_empty(), "missed: {bad}");
    }
    for fine in [
        format!("// an {w} flag is filtered out"),
        format!("#![forbid({w}_code)]"),
        format!("let {w}_ish = 1;"),
        format!("[\"{w}\", \" {{\"]"),
    ] {
        assert!(unsafe_uses(&fine).is_empty(), "false alarm: {fine}");
    }
}

#[test]
fn no_source_file_allows_or_uses_unsafe() {
    let mut files = Vec::new();
    rust_files(&workspace_root().join("crates"), &mut files);
    assert!(!files.is_empty());
    for file in files {
        let text = fs::read_to_string(&file).unwrap();
        let uses = unsafe_uses(&text);
        assert!(uses.is_empty(), "{} uses or allows unsafe code: {uses:?}", file.display());
    }
}
