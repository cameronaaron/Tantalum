//! `package` refuses to write over an app that is running: it finds the
//! processes whose executable lies inside the app, checked here against a
//! real process run from a throwaway folder.
//!
//! The folder is not named `.app` and the program is a symlink to
//! `/bin/sleep`, which `ps` shows by the path it was started by. A copy of
//! `/bin/sleep` inside a bundle made macOS show "Fake is damaged" on every
//! run, and a copy anywhere else is killed at launch.

#![forbid(unsafe_code)]
#![allow(clippy::unwrap_used, clippy::expect_used)] // test-only crate

use std::fs;
use std::process::Command;

use tantalum_build::package::running_from;

#[test]
fn sees_a_process_running_from_inside_the_app_and_only_while_it_runs() {
    let dir = tempfile::tempdir().unwrap();
    let app = dir.path().join("Under Test");
    let macos = app.join("bin");
    fs::create_dir_all(&macos).unwrap();
    std::os::unix::fs::symlink("/bin/sleep", macos.join("fake")).unwrap();
    let other = dir.path().join("Under Test2/bin");
    fs::create_dir_all(&other).unwrap();
    std::os::unix::fs::symlink("/bin/sleep", other.join("fake")).unwrap();

    assert!(running_from(&app).unwrap().is_empty(), "nothing runs from a new app");
    let mut next_door = Command::new(other.join("fake")).arg("30").spawn().unwrap();
    assert!(running_from(&app).unwrap().is_empty(), "a sibling whose name starts the same is another app");
    let mut child = Command::new(macos.join("fake")).arg("30").spawn().unwrap();
    let found = running_from(&app).unwrap();
    child.kill().unwrap();
    child.wait().unwrap();
    next_door.kill().unwrap();
    next_door.wait().unwrap();
    assert_eq!(found, vec![child.id()]);
    assert!(running_from(&app).unwrap().is_empty(), "gone once the process has exited");
}
