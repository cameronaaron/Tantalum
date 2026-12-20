//! `package` refuses to write over an app that is running: it finds the
//! processes whose executable lies inside the app, checked here against a
//! real process run from a throwaway bundle.

#![forbid(unsafe_code)]
#![allow(clippy::unwrap_used, clippy::expect_used)] // test-only crate

use std::fs;
use std::process::Command;

use tantalum_build::package::running_from;

#[test]
fn sees_a_process_running_from_inside_the_app_and_only_while_it_runs() {
    let dir = tempfile::tempdir().unwrap();
    let app = dir.path().join("Fake.app");
    let macos = app.join("Contents/MacOS");
    fs::create_dir_all(&macos).unwrap();
    fs::copy("/bin/sleep", macos.join("fake")).unwrap();
    let other = dir.path().join("Fake.app2/Contents/MacOS");
    fs::create_dir_all(&other).unwrap();
    fs::copy("/bin/sleep", other.join("fake")).unwrap();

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
