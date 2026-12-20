//! The browser checks in macos/tests run the test copy, never the packaged
//! app. Running the packaged app would make macOS count its windowless process
//! as the running Tantalum, so the user's double-click opens nothing. Every
//! check that names an app goes through test_app.mjs, which refuses any bundle
//! ID without the suffix test_copy.sh gives the copy.
#![forbid(unsafe_code)]
#![allow(clippy::unwrap_used, clippy::expect_used)] // test-only crate

use std::fs;
use std::path::PathBuf;

fn tests_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../macos/tests")
}

fn read(name: &str) -> String {
    fs::read_to_string(tests_dir().join(name)).unwrap()
}

#[test]
fn every_browser_check_runs_the_test_copy() {
    let mut checked = 0;
    for entry in fs::read_dir(tests_dir()).unwrap() {
        let path = entry.unwrap().path();
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        if !name.ends_with(".mjs") || name == "test_app.mjs" {
            continue;
        }
        let text = fs::read_to_string(&path).unwrap();
        assert!(
            !text.contains("?? \"work/dist/"),
            "{name} defaults to the packaged app; use testApp() from test_app.mjs"
        );
        let names_app = text.lines().any(|l| l.trim_start().starts_with("const app ="));
        if !names_app {
            continue;
        }
        assert!(
            text.contains("const app = testApp(process.argv[2]);")
                && text.contains("import { testApp } from \"./test_app.mjs\";"),
            "{name} picks its app without test_app.mjs"
        );
        checked += 1;
    }
    // The browser checks that existed when this rule was written.
    assert!(checked >= 13, "only {checked} checks found; did the folder move?");
}

#[test]
fn the_guard_accepts_exactly_what_test_copy_makes() {
    let script = read("test_copy.sh");
    let guard = read("test_app.mjs");
    assert!(
        script.contains("Set :CFBundleIdentifier $id.test"),
        "test_copy.sh no longer gives the copy a .test bundle ID"
    );
    assert!(
        guard.contains("if (!id.endsWith(\".test\"))"),
        "test_app.mjs no longer refuses apps without the .test suffix"
    );
    let default = "work/test-dist/Tantalum Test.app";
    assert!(script.contains(&format!("dest=${{2:-{default}}}")));
    assert!(guard.contains(&format!("DEFAULT_TEST_APP = \"{default}\"")));
}
