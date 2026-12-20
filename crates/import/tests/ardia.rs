//! Reading synthetic Ardia folders: profile choice, pinned tiles, tab groups,
//! odd or missing fields, and where the command line refuses to write.
#![forbid(unsafe_code)]
#![allow(clippy::unwrap_used, clippy::expect_used)] // test-only crate

mod common;

use std::fs;
use std::path::Path;
use std::process::Command;

use serde_json::{Value, json};
use tantalum_import::ardia::{Ardia, Error, OPEN_TABS_FOLDER, PINNED_FOLDER};
use tantalum_import::netscape::render;

fn write(path: &Path, value: &Value) {
    fs::create_dir_all(path.parent().expect("has a parent")).expect("mkdir");
    fs::write(path, serde_json::to_vec(value).expect("json")).expect("write");
}

/// 2026-01-01 in Chromium's microseconds since 1601.
const CHROMIUM_2026: &str = "13409596800000000";

fn tab(id: &str, profile: &str, url: &str, extra: Value) -> Value {
    let mut t = json!({
        "id": id, "windowId": "w1", "profileId": profile, "url": url, "title": format!("title {id}"),
        "favicon": null, "pin": null, "customTitle": null, "pinnedUrl": null, "createdAt": 1_767_225_600_000u64,
    });
    if let (Some(t), Some(extra)) = (t.as_object_mut(), extra.as_object()) {
        for (k, v) in extra {
            t.insert(k.clone(), v.clone());
        }
    }
    t
}

fn one_profile(dir: &Path) {
    write(&dir.join("Chromium/Local State"), &json!({"profile": {"info_cache": {"Default": {"name": "Me"}}}}));
    write(
        &dir.join("Chromium/Default/Bookmarks"),
        &json!({"version": 1, "roots": {
            "bookmark_bar": {"type": "folder", "children": [
                {"type": "url", "name": "Bar link", "url": "https://bar.example/", "date_added": CHROMIUM_2026},
                {"type": "folder", "name": "Work", "children": [
                    {"type": "url", "name": "Docs", "url": "https://docs.example/"},
                    {"type": "url", "name": "Bad", "url": "javascript:alert(1)"}
                ]}
            ]},
            "other": {"type": "folder", "children": [
                {"type": "url", "name": "Other", "url": "https://other.example/"}
            ]},
            "synced": {"type": "folder", "children": []}
        }}),
    );
    write(
        &dir.join("session.json"),
        &json!({
            "profiles": {"p1": {"id": "p1", "name": "Me", "color": "neutral"}},
            "tabs": [
                tab("t1", "p1", "https://now.example/", json!({"pin": {"as": "tile"}, "pinnedUrl": "https://home.example/"})),
                tab("t2", "p1", "https://a.example/", json!({"customTitle": "Renamed"})),
                tab("t3", "p1", "https://g1.example/", json!({})),
                tab("t4", "p1", "about:blank", json!({})),
                tab("t5", "p1", "https://g2.example/", json!({"title": null})),
                tab("t6", "p2", "https://elsewhere.example/", json!({})),
                {"id": "t7", "profileId": "p1"},
                tab("t8", "p1", "https://b.example/", json!({"title": 42}))
            ],
            "groups": [
                {"id": "g", "profileId": "p1", "name": "Research", "pinned": false, "tabIds": ["t3", "missing", "t5"]}
            ]
        }),
    );
}

#[test]
fn one_profile_imports_everything_in_place() {
    let dir = tempfile::tempdir().expect("tempdir");
    one_profile(dir.path());
    let ardia = Ardia::open(dir.path()).expect("open");
    let selection = ardia.select(None).expect("one profile needs no name");
    let (export, summary) = ardia.export(&selection).expect("export");

    assert_eq!(summary.bookmarks, 3);
    assert_eq!(summary.bookmark_folders, 1);
    assert_eq!(summary.pinned, 1);
    assert_eq!(summary.open_tabs, 4, "t2, t3, t5, t8; t6 is another profile's");
    assert_eq!(summary.groups, 1);
    assert_eq!(summary.skipped, 3, "javascript:, about:, and t7 without a URL");

    let entries = common::parse(&render(&export));
    let find = |title: &str| entries.iter().find(|e| e.title == title).cloned();
    let pinned = find("title t1").expect("pinned tile");
    assert_eq!(pinned.url, "https://home.example/", "a pinned tile keeps its pinned address");
    assert_eq!(pinned.path, vec![PINNED_FOLDER]);
    assert_eq!(find("Renamed").expect("custom title wins").path, vec![OPEN_TABS_FOLDER]);
    assert_eq!(find("title t3").expect("grouped").path, vec![OPEN_TABS_FOLDER, "Research"]);
    let untitled = entries.iter().find(|e| e.url == "https://g2.example/").expect("null title");
    assert_eq!(untitled.title, "https://g2.example/", "a tab without a title is named by its URL");
    assert!(find("Bar link").expect("bar").in_toolbar);
    assert_eq!(find("Docs").expect("bar folder").path, vec!["Bookmarks bar", "Work"]);
    assert!(!entries.iter().any(|e| e.url.contains("elsewhere")));
    assert_eq!(entries.iter().filter(|e| !e.is_folder).count(), 3 + 1 + 4);
}

#[test]
fn several_profiles_need_a_name() {
    let dir = tempfile::tempdir().expect("tempdir");
    one_profile(dir.path());
    write(
        &dir.path().join("Chromium/Local State"),
        &json!({"profile": {"info_cache": {"Default": {"name": "Me"}, "Profile 1": {"name": "Work"}}}}),
    );
    let ardia = Ardia::open(dir.path()).expect("open");
    assert!(matches!(ardia.select(None), Err(Error::Ambiguous { .. })));
    assert!(matches!(ardia.select(Some("Nobody")), Err(Error::NoSuchProfile(_))));
    let me = ardia.select(Some("Me")).expect("named");
    assert_eq!(me.chromium.expect("chromium side").dir, "Default");
    assert_eq!(me.session.expect("session side").id, "p1");
}

#[test]
fn a_name_found_on_one_side_only_is_refused() {
    let dir = tempfile::tempdir().expect("tempdir");
    one_profile(dir.path());
    write(
        &dir.path().join("Chromium/Local State"),
        &json!({"profile": {"info_cache": {"Default": {"name": "Me"}, "Profile 1": {"name": "Work"}}}}),
    );
    let ardia = Ardia::open(dir.path()).expect("open");
    assert!(
        matches!(ardia.select(Some("Work")), Err(Error::HalfMatch { missing: "tabs", .. })),
        "Work has bookmarks but no tabs"
    );

    let mut session: Value =
        serde_json::from_slice(&fs::read(dir.path().join("session.json")).expect("read")).expect("json");
    session["profiles"]["p9"] = json!({"id": "p9", "name": "Solo"});
    write(&dir.path().join("session.json"), &session);
    let ardia = Ardia::open(dir.path()).expect("open");
    assert!(
        matches!(ardia.select(Some("Solo")), Err(Error::HalfMatch { missing: "bookmarks", .. })),
        "Solo has tabs but no bookmarks"
    );
}

#[test]
fn a_profile_folder_name_cannot_leave_the_chromium_folder() {
    let dir = tempfile::tempdir().expect("tempdir");
    write(
        &dir.path().join("Chromium/Local State"),
        &json!({"profile": {"info_cache": {"../../elsewhere": {"name": "x"}}}}),
    );
    let ardia = Ardia::open(dir.path()).expect("open");
    assert!(ardia.select(None).expect("no profiles left").chromium.is_none());
}

#[test]
fn a_folder_that_is_not_ardia_is_refused() {
    let dir = tempfile::tempdir().expect("tempdir");
    assert!(matches!(Ardia::open(dir.path()), Err(Error::NotArdia(_))));
}

fn import(args: &[&str]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_tantalum-import")).args(args).output().expect("run")
}

#[test]
fn a_dry_run_writes_nothing_and_prints_no_titles_or_urls() {
    let dir = tempfile::tempdir().expect("tempdir");
    one_profile(dir.path());
    let before: Vec<_> = walk(dir.path());
    let out = import(&["--from", dir.path().to_str().expect("utf-8")]);
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(stdout.contains("Nothing written"));
    for private in ["example", "Renamed", "Research", "title t"] {
        assert!(!stdout.contains(private), "dry run printed {private:?}:\n{stdout}");
    }
    assert_eq!(walk(dir.path()), before);
}

#[test]
fn the_file_is_new_private_and_outside_ardia() {
    let dir = tempfile::tempdir().expect("tempdir");
    let ardia = dir.path().join("ardia");
    one_profile(&ardia);
    let from = ardia.to_str().expect("utf-8");

    let inside = ardia.join("Chromium/x.html");
    let out = import(&["--from", from, "--out", inside.to_str().expect("utf-8")]);
    assert!(!out.status.success(), "wrote inside Ardia's folder");
    assert!(!inside.exists());

    // Through a link that points into Ardia's folder.
    let link = dir.path().join("link");
    std::os::unix::fs::symlink(&ardia, &link).expect("symlink");
    let via_link = link.join("x.html");
    let out = import(&["--from", from, "--out", via_link.to_str().expect("utf-8")]);
    assert!(!out.status.success(), "wrote inside Ardia's folder through a link");

    let target = dir.path().join("bookmarks.html");
    let out = import(&["--from", from, "--out", target.to_str().expect("utf-8")]);
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    use std::os::unix::fs::PermissionsExt;
    let mode = fs::metadata(&target).expect("written").permissions().mode() & 0o777;
    assert_eq!(mode, 0o600);
    assert_eq!(common::parse(&fs::read_to_string(&target).expect("read")).iter().filter(|e| !e.is_folder).count(), 8);

    let again = import(&["--from", from, "--out", target.to_str().expect("utf-8")]);
    assert!(!again.status.success(), "overwrote an existing file");
}

fn walk(dir: &Path) -> Vec<(String, Vec<u8>)> {
    let mut out = Vec::new();
    let mut stack = vec![dir.to_owned()];
    while let Some(d) = stack.pop() {
        for entry in fs::read_dir(&d).expect("read_dir") {
            let path = entry.expect("entry").path();
            if path.is_dir() {
                stack.push(path);
            } else {
                out.push((path.display().to_string(), fs::read(&path).expect("read")));
            }
        }
    }
    out.sort();
    out
}
