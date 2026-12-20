//! Builds a C++ test against a header exactly as a patch creates it, and
//! runs it, so the code the browser ships is the code tested.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

/// The repository root.
pub fn repo() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

/// The text a patch gives a file it creates.
pub fn created_file(patch: &str, path: &str) -> String {
    let start = patch.find(&format!("+++ b/{path}\n")).expect("the patch creates the file");
    let body = &patch[start..];
    let body = &body[body.find("\n@@").expect("a hunk") + 1..];
    let end = body.find("\ndiff --git").map_or(body.len(), |i| i + 1);
    body[..end].lines().skip(1).filter_map(|l| l.strip_prefix('+')).fold(String::new(), |mut s, l| {
        s.push_str(l);
        s.push('\n');
        s
    })
}

/// Extracts `header` from `patch` (both relative to the repository), builds
/// `test` (a C++ file under the repository) against it with warnings as
/// errors (and sanitizers on macOS), runs it, and fails with its output
/// unless it exits 0. Returns the
/// header text for the caller's own checks.
#[allow(dead_code)] // each test binary compiles this module; not all call it
pub fn build_and_run(patch: &str, header: &str, test: &str) -> String {
    build_and_run_series(&[patch], header, test)
}

/// [`build_and_run`] for a header that later patches change: `patches[0]`
/// creates it and each later patch's changes to it are applied in order,
/// with exact context, as the series applies them.
#[allow(dead_code)] // each test binary compiles this module; not all call it
pub fn build_and_run_series(patches: &[&str], header: &str, test: &str) -> String {
    let repo = repo();
    let (first, later) = patches.split_first().expect("at least one patch");
    let mut text = created_file(&fs::read_to_string(repo.join(first)).unwrap(), header);
    for patch in later {
        let files = tantalum_patchset::diff::parse(&fs::read_to_string(repo.join(patch)).unwrap()).unwrap();
        let file = files.iter().find(|f| f.path() == header).unwrap_or_else(|| panic!("{patch} changes {header}"));
        text = tantalum_patchset::apply::apply(&text, &file.hunks, 0).unwrap_or_else(|e| panic!("{patch}: {e}")).0;
    }
    let dir = tempfile::tempdir().unwrap();
    let include = dir.path().join("include");
    let dest = include.join(header);
    fs::create_dir_all(dest.parent().unwrap()).unwrap();
    fs::write(&dest, &text).unwrap();
    let exe = dir.path().join("test");
    let compiler = if Path::new("/usr/bin/clang++").exists() { "/usr/bin/clang++" } else { "c++" };
    let mut build = Command::new(compiler);
    build.args(["-std=c++20", "-Wall", "-Wextra", "-Werror"]);
    // The headers parse text anyone can paste in, so on macOS, whose
    // toolchain always ships the runtimes, the test also runs under
    // AddressSanitizer and UndefinedBehaviorSanitizer and stops at the first
    // report.
    if cfg!(target_os = "macos") {
        build.args(["-fsanitize=address,undefined", "-fno-sanitize-recover=all", "-g"]);
    }
    let built = build.arg("-I").arg(&include).arg(repo.join(test)).arg("-o").arg(&exe).output().unwrap();
    assert!(built.status.success(), "{}", String::from_utf8_lossy(&built.stderr));
    let ran = Command::new(&exe).output().unwrap();
    assert!(ran.status.success(), "{}", String::from_utf8_lossy(&ran.stderr));
    text
}
