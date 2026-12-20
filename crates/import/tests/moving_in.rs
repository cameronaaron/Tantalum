//! What Settings offers under "Move in from another browser", on synthetic
//! home folders: which browsers are found, the file made from each, and
//! where that file may be written.
#![forbid(unsafe_code)]
#![allow(clippy::unwrap_used, clippy::expect_used)] // test-only crate

mod common;

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;

use serde_json::{Value, json};
use tantalum_import::ardia::DIR_IN_HOME;
use tantalum_import::moving_in::{Counts, Offer, export, offers, write_private};

fn write(path: &Path, value: &Value) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, serde_json::to_vec(value).unwrap()).unwrap();
}

fn bookmarks(links: &[(&str, &str)]) -> Value {
    let children: Vec<Value> = links.iter().map(|(n, u)| json!({"type": "url", "name": n, "url": u})).collect();
    json!({"version": 1, "roots": {
        "bookmark_bar": {"type": "folder", "children": children},
        "other": {"type": "folder", "children": [
            {"type": "folder", "name": "Later", "children": [{"type": "url", "name": "L", "url": "https://later.example/"}]}
        ]},
        "synced": {"type": "folder", "children": []}
    }})
}

fn ardia(home: &Path, profiles: &[&str]) {
    let dir = home.join(DIR_IN_HOME);
    let cache: serde_json::Map<String, Value> = profiles
        .iter()
        .enumerate()
        .map(|(i, name)| (if i == 0 { "Default".to_owned() } else { format!("Profile {i}") }, json!({"name": name})))
        .collect();
    write(&dir.join("Chromium/Local State"), &json!({"profile": {"info_cache": cache}}));
    for (i, _) in profiles.iter().enumerate() {
        let folder = if i == 0 { "Default".to_owned() } else { format!("Profile {i}") };
        write(&dir.join("Chromium").join(folder).join("Bookmarks"), &bookmarks(&[("A", "https://a.example/")]));
    }
}

fn ids(offers: &[Offer]) -> Vec<&str> {
    offers.iter().map(|o| o.id.as_str()).collect()
}

#[test]
fn an_empty_home_offers_nothing() {
    let home = tempfile::tempdir().unwrap();
    assert!(offers(home.path()).is_empty());
}

#[test]
fn found_browsers_are_offered_with_ardia_first() {
    let home = tempfile::tempdir().unwrap();
    let chrome = home.path().join("Library/Application Support/Google/Chrome/Default/Bookmarks");
    write(&chrome, &bookmarks(&[("C", "https://c.example/")]));
    // A Brave folder with no Bookmarks file is not offered.
    fs::create_dir_all(home.path().join("Library/Application Support/BraveSoftware/Brave-Browser/Default")).unwrap();
    ardia(home.path(), &["Me"]);
    let found = offers(home.path());
    assert_eq!(ids(&found), ["ardia", "google-chrome"]);
    assert_eq!(found[1].label, "Google Chrome");
}

#[test]
fn several_ardia_profiles_are_offered_one_by_one() {
    let home = tempfile::tempdir().unwrap();
    ardia(home.path(), &["Work", "Home"]);
    let found = offers(home.path());
    assert_eq!(ids(&found), ["ardia:Home", "ardia:Work"]);
    assert_eq!(found[0].label, "Ardia (Home)");
    let (_, counts) = export(home.path(), "ardia:Work").unwrap();
    assert_eq!(counts.links, 2);
    // Without a profile name the choice is ambiguous, so it is refused.
    assert!(export(home.path(), "ardia").is_err());
}

#[test]
fn an_export_reads_back_through_chromiums_parser() {
    let home = tempfile::tempdir().unwrap();
    let chrome = home.path().join("Library/Application Support/Google/Chrome/Default/Bookmarks");
    write(&chrome, &bookmarks(&[("C", "https://c.example/"), ("D", "https://d.example/")]));
    let (html, counts) = export(home.path(), "google-chrome").unwrap();
    // The bar, Other bookmarks and Later each become a folder.
    assert_eq!(counts, Counts { links: 3, folders: 3 });
    let parsed = common::parse(&html);
    let urls: Vec<&str> = parsed.iter().filter(|b| !b.is_folder).map(|b| b.url.as_str()).collect();
    assert_eq!(urls, ["https://c.example/", "https://d.example/", "https://later.example/"]);
}

#[test]
fn an_unknown_browser_is_refused() {
    let home = tempfile::tempdir().unwrap();
    assert!(export(home.path(), "netscape-navigator").unwrap_err().contains("no browser"));
}

#[test]
fn the_file_is_new_and_private() {
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("b.html");
    write_private(&out, "<p>").unwrap();
    assert_eq!(fs::metadata(&out).unwrap().permissions().mode() & 0o777, 0o600);
    assert!(write_private(&out, "again").is_err(), "an existing file is never overwritten");
    assert_eq!(fs::read_to_string(&out).unwrap(), "<p>");
}
