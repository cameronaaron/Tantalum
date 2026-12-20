//! Every item added to the History menu is on its allowlist.
//!
//! `HistoryMenuBridge::ShouldMenuItemBeVisible` checks each History menu item
//! against a fixed list and crashes on any other. It runs when the menu is
//! rebuilt for a new profile, such as reopening from the Dock after the last
//! window closed, so a missing case passes every launch test and then crashes.
#![forbid(unsafe_code)]
#![allow(clippy::unwrap_used, clippy::expect_used)] // test-only crate

use std::collections::BTreeSet;
use std::fs;
use std::path::PathBuf;

const MENUS: &str = "chrome/browser/ui/cocoa/main_menu_builder.mm";
const BRIDGE: &str = "chrome/browser/ui/cocoa/history_menu_bridge.mm";

fn patches() -> Vec<String> {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../patches/macos/trivalent");
    let mut paths: Vec<PathBuf> = fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.extension().is_some_and(|e| e == "patch"))
        .collect();
    paths.sort();
    paths.iter().map(|p| fs::read_to_string(p).unwrap()).collect()
}

/// The hunks a patch makes to `file`, each as its lines without the `@@` line.
fn hunks<'a>(patch: &'a str, file: &str) -> Vec<Vec<&'a str>> {
    let mut out: Vec<Vec<&str>> = Vec::new();
    let mut inside = false;
    for line in patch.lines() {
        if let Some(rest) = line.strip_prefix("diff --git a/") {
            inside = rest.starts_with(&format!("{file} "));
        } else if inside && line.starts_with("@@") {
            out.push(Vec::new());
        } else if inside && let Some(hunk) = out.last_mut() {
            hunk.push(line);
        }
    }
    out
}

fn ident_after<'a>(text: &'a str, prefix: &str) -> Option<&'a str> {
    let start = text.find(prefix)? + prefix.len();
    let rest = &text[start..];
    let end = rest.find(|c: char| !(c.is_ascii_alphanumeric() || c == '_' || c == ':')).unwrap_or(rest.len());
    Some(&rest[..end])
}

/// Command ids and tags added in hunks that edit the History menu.
fn added_history_items(patches: &[String]) -> BTreeSet<String> {
    let mut ids = BTreeSet::new();
    for patch in patches {
        for hunk in hunks(patch, MENUS) {
            if !hunk.iter().any(|l| l.contains("IDS_HISTORY_") || l.contains("HistoryMenuBridge::")) {
                continue;
            }
            for line in hunk.iter().filter_map(|l| l.strip_prefix('+')) {
                for key in [".command_id(", ".tag("] {
                    if let Some(id) = ident_after(line, key) {
                        ids.insert(id.trim_start_matches("HistoryMenuBridge::").to_owned());
                    }
                }
            }
        }
    }
    ids
}

fn allowlisted(patches: &[String]) -> BTreeSet<String> {
    let mut cases = BTreeSet::new();
    for patch in patches {
        for hunk in hunks(patch, BRIDGE) {
            for line in hunk.iter().filter_map(|l| l.strip_prefix('+')) {
                if line.trim_start().starts_with("case ") {
                    cases.insert(ident_after(line, "case ").unwrap().trim_end_matches(':').to_owned());
                }
            }
        }
    }
    cases
}

#[test]
fn every_added_history_menu_item_is_allowlisted() {
    let all = patches();
    let added = added_history_items(&all);
    assert!(added.contains("IDC_TANTALUM_CLEAR_RECENTLY_CLOSED"), "found no History menu items: {added:?}");
    let cases = allowlisted(&all);
    let missing: Vec<_> = added.difference(&cases).collect();
    assert!(missing.is_empty(), "History menu items with no case in ShouldMenuItemBeVisible: {missing:?}");
}

#[test]
fn a_history_hunk_is_recognised_by_its_context() {
    let patch = "diff --git a/chrome/browser/ui/cocoa/main_menu_builder.mm b/chrome/browser/ui/cocoa/main_menu_builder.mm\n\
                 @@ -1,2 +1,3 @@\n\
                 \x20             Item(IDS_HISTORY_FORWARD_MAC)\n\
                 +                  .command_id(IDC_NEW_THING)\n\
                 @@ -9,2 +9,3 @@\n\
                 \x20             Item(IDS_TAB_MENU_MAC)\n\
                 +                  .command_id(IDC_ELSEWHERE)\n";
    let added = added_history_items(&[patch.to_owned()]);
    assert_eq!(added.into_iter().collect::<Vec<_>>(), ["IDC_NEW_THING"]);
}
