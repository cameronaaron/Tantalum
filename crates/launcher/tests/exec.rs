//! Runs the real launcher binary in front of a fake browser and checks what
//! the browser actually receives: arguments, environment and stdin.
#![forbid(unsafe_code)]
#![allow(clippy::unwrap_used, clippy::expect_used)] // test-only crate

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::process::{Command, Stdio};

const FAKE_BROWSER: &str = r#"#!/bin/sh
for a in "$@"; do echo "ARG $a"; done
env | sed 's/^/ENV /'
if read -r line; then echo "STDIN $line"; else echo "STDIN closed"; fi
"#;

fn bundle() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    let macos = dir.path().join("Tantalum.app/Contents/MacOS");
    fs::create_dir_all(&macos).unwrap();
    fs::copy(env!("CARGO_BIN_EXE_tantalum-launcher"), macos.join("Tantalum")).unwrap();
    let browser = macos.join("Tantalum Browser");
    fs::write(&browser, FAKE_BROWSER).unwrap();
    fs::set_permissions(&browser, fs::Permissions::from_mode(0o755)).unwrap();
    dir
}

#[test]
fn the_browser_gets_filtered_args_a_clean_environment_and_no_stdin() {
    let dir = bundle();
    let home = tempfile::tempdir().unwrap();
    let settings = home.path().join("Library/Application Support/Tantalum");
    fs::create_dir_all(&settings).unwrap();
    fs::write(
        settings.join("launcher-settings.toml"),
        "[features]\nShowPunycodeDomains = true\nStrictOriginIsolation = false\n",
    )
    .unwrap();

    let out = Command::new(dir.path().join("Tantalum.app/Contents/MacOS/Tantalum"))
        .args(["--incognito", "--remote-debugging-port=9222", "https://example.org"])
        .env_clear()
        .env("HOME", home.path())
        .env("DYLD_FALLBACK_LIBRARY_PATH", "/tmp/evil")
        .env("SECRET_TOKEN", "do-not-leak")
        .env("PATH", "/tmp/evil-bin:/usr/bin:/bin")
        .stdin(Stdio::piped())
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "stdout:\n{stdout}\nstderr:\n{stderr}");

    assert!(stdout.contains("ARG --incognito\n"), "{stdout}");
    assert!(stdout.contains("ARG https://example.org\n"));
    assert!(!stdout.contains("remote-debugging-port"));
    assert!(stdout.contains("ARG --enable-features=ShowPunycodeDomains\n"));
    assert!(!stdout.contains("StrictOriginIsolation"));

    assert!(!stdout.contains("DYLD_"));
    assert!(!stdout.contains("SECRET_TOKEN"));
    assert!(stdout.contains("ENV PATH=/usr/bin:/bin\n"));
    assert!(stdout.contains("ENV CHROME_WRAPPER="));
    assert!(stdout.contains("STDIN closed"), "stdin must be /dev/null, not the caller's");

    assert!(stderr.contains("StrictOriginIsolation"), "rejected user setting is reported: {stderr}");
}

#[test]
fn a_missing_browser_is_a_clear_error() {
    let dir = bundle();
    fs::remove_file(dir.path().join("Tantalum.app/Contents/MacOS/Tantalum Browser")).unwrap();
    let out = Command::new(dir.path().join("Tantalum.app/Contents/MacOS/Tantalum")).env_clear().output().unwrap();
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("Tantalum Browser not found"));
}

/// Without HOME the updater writes nothing: no stamp or log relative to the
/// directory the launcher was started from.
#[test]
fn without_home_the_updater_writes_nothing_where_it_was_started() {
    let dir = bundle();
    let cwd = tempfile::tempdir().unwrap();
    let _ = Command::new(dir.path().join("Tantalum.app/Contents/MacOS/Tantalum"))
        .env_clear()
        .current_dir(cwd.path())
        .output()
        .unwrap();
    let left: Vec<_> = fs::read_dir(cwd.path()).unwrap().flatten().map(|e| e.file_name()).collect();
    assert!(left.is_empty(), "the launcher wrote {left:?} into its working directory");
}

/// A test copy (or any build under another bundle ID) never checks for or
/// installs updates, so it keeps running the code it was built from.
#[test]
fn a_test_copy_never_starts_an_update_check() {
    let dir = bundle();
    fs::write(
        dir.path().join("Tantalum.app/Contents/Info.plist"),
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
<key>CFBundleIdentifier</key><string>io.github.cameronaaron.Tantalum.test</string>
</dict></plist>
"#,
    )
    .unwrap();
    let home = tempfile::tempdir().unwrap();
    let out = Command::new(dir.path().join("Tantalum.app/Contents/MacOS/Tantalum"))
        .env_clear()
        .env("HOME", home.path())
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let stamp = home.path().join("Library/Application Support/Tantalum/update-last-check");
    assert!(!stamp.exists(), "a test copy started an update check");
}
