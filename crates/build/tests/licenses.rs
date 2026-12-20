//! Holds the real workspace to the licence policy and builds the launcher's
//! notices from the real dependency graph.
#![forbid(unsafe_code)]
#![allow(clippy::unwrap_used, clippy::expect_used)] // test-only crate

use std::path::PathBuf;
use std::process::Command;

use tantalum_build::licenses;

fn metadata(platform: Option<&str>) -> String {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let mut cmd = Command::new(env!("CARGO"));
    cmd.args(["metadata", "--format-version", "1", "--locked"]).current_dir(root);
    if let Some(p) = platform {
        cmd.args(["--filter-platform", p]);
    }
    let out = cmd.output().unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8(out.stdout).unwrap()
}

#[test]
fn every_crate_the_workspace_can_link_meets_the_licence_policy() {
    // Every platform and dependency kind: a crate that only Windows or a
    // build script uses could still end up in a shipped binary later.
    let all = licenses::all_crates(&metadata(None)).unwrap();
    assert!(all.len() > 100, "only {} crates; is the metadata complete?", all.len());
    licenses::check_policy(&all).unwrap();
}

#[test]
fn the_launchers_notices_cover_what_it_links_and_only_that() {
    let json = metadata(Some("aarch64-apple-darwin"));
    let crates = licenses::linked_crates(&json, "tantalum-launcher").unwrap();
    let names: Vec<&str> = crates.iter().map(|c| c.name.as_str()).collect();
    for linked in ["libc", "rustix", "toml", "serde"] {
        assert!(names.contains(&linked), "{linked} missing from {names:?}");
    }
    for build_only in ["serde_derive", "syn", "proc-macro2", "tantalum-patchset"] {
        assert!(!names.contains(&build_only), "{build_only} listed in {names:?}");
    }
    let text = licenses::notices("tantalum-launcher", &crates).unwrap();
    for c in &crates {
        assert!(text.contains(&format!("\n{} {}  (", c.name, c.version)), "{} has no entry", c.name);
    }
}
