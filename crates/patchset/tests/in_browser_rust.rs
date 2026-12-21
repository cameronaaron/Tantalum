//! Checks Tantalum's in-browser Rust crate as the patches create it: its
//! logic passes its own tests, and the cxx bridge is the only place unsafe
//! code is allowed.
#![forbid(unsafe_code)]
#![allow(clippy::unwrap_used, clippy::expect_used)] // test-only crate

mod common;

use std::fs;
use std::process::Command;

const PATCH: &str = "patches/macos/trivalent/zzzzzzzzzzzzzzzzzzzzz-move-gesture-reader-to-rust.patch";
const CRATE: &str = "chrome/browser/tantalum_rust/";

/// Every file under `patches/` that a patch creates, with its text.
fn created(suffix: &str) -> Vec<(String, String, String)> {
    let mut out = Vec::new();
    let mut stack = vec![common::repo().join("patches")];
    while let Some(dir) = stack.pop() {
        for entry in fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                stack.push(path);
            } else if path.extension().is_some_and(|e| e == "patch") {
                let text = fs::read_to_string(&path).unwrap();
                for line in text.lines() {
                    if let Some(file) = line.strip_prefix("+++ b/").filter(|f| f.ends_with(suffix)) {
                        let name = path.file_name().unwrap().to_string_lossy().into_owned();
                        out.push((name, file.to_owned(), common::created_file(&text, file)));
                    }
                }
            }
        }
    }
    out
}

#[test]
fn the_shipped_gesture_reader_passes_its_tests() {
    let patch = fs::read_to_string(common::repo().join(PATCH)).unwrap();
    let source = common::created_file(&patch, &format!("{CRATE}gestures.rs"));
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("gestures.rs");
    fs::write(&file, &source).unwrap();
    let exe = dir.path().join("gestures");
    // The browser builds its Rust as edition 2024 with warnings as errors.
    let built = Command::new("rustc")
        .args(["--edition=2024", "--test", "-D", "warnings"])
        .arg(&file)
        .arg("-o")
        .arg(&exe)
        .output()
        .unwrap();
    assert!(built.status.success(), "{}", String::from_utf8_lossy(&built.stderr));
    let ran = Command::new(&exe).output().unwrap();
    assert!(ran.status.success(), "{}", String::from_utf8_lossy(&ran.stdout));
}

#[test]
fn unsafe_code_is_allowed_only_on_the_cxx_bridge() {
    let files = created(".rs");
    assert!(files.iter().any(|(_, f, _)| f == &format!("{CRATE}bridge.rs")), "the bridge is found");
    // Spelled in pieces so workspace_policy.rs doesn't read this file as
    // lowering the lint itself.
    let lint = ["unsafe", "_code"].concat();
    let allow = format!("#[allow({lint})]");
    let mut allows = 0;
    for (patch, file, text) in &files {
        let code: Vec<&str> = text.lines().map(str::trim).filter(|l| !l.starts_with("//")).collect();
        assert!(
            !code.iter().any(|l| l.split(|c: char| !c.is_alphanumeric() && c != '_').any(|w| w == "unsafe")),
            "{patch} writes unsafe code in {file}; only cxx's generated glue may"
        );
        for (i, line) in code.iter().enumerate() {
            if line.contains(&format!("allow({lint})")) {
                allows += 1;
                assert!(
                    file.ends_with("/bridge.rs")
                        && *line == allow
                        && code.get(i + 1).is_some_and(|n| n.starts_with("#[cxx::bridge")),
                    "{patch}: {file} allows unsafe code somewhere other than on the cxx bridge"
                );
            }
        }
        if file.ends_with("/lib.rs") {
            assert!(code.contains(&format!("#![deny({lint})]").as_str()), "{file} must deny unsafe code");
        } else if !file.ends_with("/bridge.rs") {
            assert!(code.contains(&format!("#![forbid({lint})]").as_str()), "{file} must forbid unsafe code");
        }
    }
    assert_eq!(allows, 1, "exactly one module, the cxx bridge, allows unsafe code");
    let builds: Vec<_> = created("BUILD.gn")
        .into_iter()
        .filter(|(_, _, t)| t.contains("allow_unsafe = true"))
        .map(|(_, f, _)| f)
        .collect();
    assert_eq!(builds, [format!("{CRATE}BUILD.gn")], "only the in-browser crate may set allow_unsafe");
}
