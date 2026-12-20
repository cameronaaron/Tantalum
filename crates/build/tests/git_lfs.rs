//! `git_lfs_off` against real git: a dependency with files marked for LFS,
//! checked out where `git lfs install` configured the filter globally but
//! the server serves no LFS objects (chromium.googlesource.com answers 405).
#![forbid(unsafe_code)]
#![allow(clippy::unwrap_used, clippy::expect_used)] // test-only crate

use std::path::Path;
use std::process::Command;

use tantalum_build::git_lfs_off;

const POINTER: &str = "version https://git-lfs.github.com/spec/v1\noid sha256:dd11\nsize 3\n";

fn git(dir: &Path, global: &Path, extra: &[(String, String)], args: &[&str]) -> std::process::Output {
    Command::new("git")
        .current_dir(dir)
        .env("GIT_CONFIG_GLOBAL", global)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env_remove("GIT_CONFIG_COUNT")
        .envs(extra.iter().map(|(k, v)| (k, v)))
        .args(args)
        .output()
        .unwrap()
}

/// As `git lfs install` writes it today (a long-running `process`).
#[test]
fn an_lfs_dependency_checks_out_as_pointer_files_with_lfs_off() {
    check(true);
}

/// As older git-lfs versions wrote it (`smudge` and `clean` only).
#[test]
fn an_lfs_dependency_checks_out_with_an_older_lfs_config() {
    check(false);
}

fn check(with_process: bool) {
    let tmp = tempfile::tempdir().unwrap();
    let (up, down) = (tmp.path().join("up"), tmp.path().join("down"));
    std::fs::create_dir(&up).unwrap();
    // The upstream commit is made with no LFS filter defined, so the
    // pointer file is stored as it is.
    let plain = tmp.path().join("plain.gitconfig");
    std::fs::write(&plain, "[user]\n\tname = t\n\temail = t@example.invalid\n").unwrap();
    std::fs::write(up.join(".gitattributes"), "*.so filter=lfs diff=lfs merge=lfs -text\n").unwrap();
    std::fs::write(up.join("lib.so"), POINTER).unwrap();
    for args in [&["init", "-q"][..], &["add", "."], &["commit", "-qm", "x"]] {
        assert!(git(&up, &plain, &[], args).status.success());
    }
    // The machine's global config, as `git lfs install` writes it, with a
    // filter that cannot fetch (as against googlesource) and leaves a mark
    // each time it runs.
    let ran = tmp.path().join("filter-ran");
    let filter = tmp.path().join("fake-git-lfs");
    std::fs::write(&filter, format!("#!/bin/sh\ntouch '{}'\nexit 1\n", ran.display())).unwrap();
    std::fs::set_permissions(&filter, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    let lfs = tmp.path().join("lfs.gitconfig");
    let f = filter.display();
    std::fs::write(
        &lfs,
        format!(
            "[filter \"lfs\"]\n{}\tsmudge = {f}\n\tclean = {f}\n\trequired = true\n",
            if with_process { format!("\tprocess = {f}\n") } else { String::new() }
        ),
    )
    .unwrap();
    let clone = |extra: &[(String, String)]| {
        let _ = std::fs::remove_dir_all(&down);
        git(tmp.path(), &lfs, extra, &["clone", "-q", up.to_str().unwrap(), down.to_str().unwrap()])
    };

    assert!(!clone(&[]).status.success(), "the instrument: the configured filter must fail the checkout");
    assert!(ran.exists(), "the instrument: the filter leaves its mark");
    std::fs::remove_file(&ran).unwrap();
    let out = clone(&git_lfs_off(None).unwrap());
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    assert_eq!(std::fs::read_to_string(down.join("lib.so")).unwrap(), POINTER);
    let status = git(&down, &lfs, &git_lfs_off(None).unwrap(), &["status", "--porcelain"]);
    assert!(status.status.success() && status.stdout.is_empty(), "{status:?}");
    // Not merely tolerated: git-lfs never runs, so nothing asks a server
    // that answers 405 for every file.
    assert!(!ran.exists(), "the LFS filter ran");
}
