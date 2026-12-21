//! Every Tantalum browser command needs a browser action.
//!
//! Chromium 159 runs browser commands as actions. A command with no action id
//! is never enabled or run, so its menu item stays grey and its shortcut does
//! nothing. A stock command whose `case` Tantalum changes runs Chromium's own
//! action instead, unless that action is routed back to the switch. This
//! checks the macOS patch series for both.
#![forbid(unsafe_code)]
#![allow(clippy::unwrap_used, clippy::expect_used)] // test-only crate

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::PathBuf;

fn patches() -> Vec<(String, String)> {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../patches/macos/trivalent");
    let mut out: Vec<(String, String)> = fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.extension().is_some_and(|e| e == "patch"))
        .map(|p| (p.file_name().unwrap().to_string_lossy().into_owned(), fs::read_to_string(&p).unwrap()))
        .collect();
    out.sort();
    out
}

/// The lines a patch adds to `file`.
fn added_to<'a>(patch: &'a str, file: &str) -> Vec<&'a str> {
    let mut lines = Vec::new();
    let mut inside = false;
    for line in patch.lines() {
        if let Some(rest) = line.strip_prefix("diff --git a/") {
            inside = rest.starts_with(&format!("{file} "));
        } else if inside
            && !line.starts_with("+++")
            && let Some(added) = line.strip_prefix('+')
        {
            lines.push(added);
        }
    }
    lines
}

/// The lines the series adds to `file` that no later patch removes, in order.
fn net_added_to<'a>(all: &'a [(String, String)], file: &str) -> Vec<&'a str> {
    let mut lines: Vec<&str> = Vec::new();
    for (_, patch) in all {
        let mut inside = false;
        for line in patch.lines() {
            if let Some(rest) = line.strip_prefix("diff --git a/") {
                inside = rest.starts_with(&format!("{file} "));
            } else if !inside || line.starts_with("+++") || line.starts_with("---") {
            } else if let Some(added) = line.strip_prefix('+') {
                lines.push(added);
            } else if let Some(removed) = line.strip_prefix('-')
                && let Some(at) = lines.iter().rposition(|l| *l == removed)
            {
                lines.remove(at);
            }
        }
    }
    lines
}

fn ident_after<'a>(text: &'a str, prefix: &str) -> Option<&'a str> {
    let start = text.find(prefix)? + prefix.len();
    let rest = &text[start..];
    let end = rest.find(|c: char| !(c.is_ascii_alphanumeric() || c == '_')).unwrap_or(rest.len());
    Some(&rest[..end])
}

#[test]
fn every_tantalum_command_in_the_switch_has_an_action() {
    let all = patches();
    let mut cases = BTreeSet::new();
    let mut mapped = BTreeSet::new();
    let mut built = BTreeSet::new();
    for (_, text) in &all {
        for line in added_to(text, "chrome/browser/ui/browser_command_controller.cc") {
            if line.trim_start().starts_with("case IDC_TANTALUM_") {
                cases.insert(ident_after(line, "case ").unwrap().to_owned());
            }
        }
        for line in added_to(text, "chrome/browser/ui/actions/chrome_action_id.h") {
            if line.trim_start().starts_with("E(kAction")
                && let Some(idc) = ident_after(line, ", ")
            {
                mapped.insert(idc.to_owned());
            }
        }
        // An entry may wrap after its comma, so read the added text whole.
        let added = added_to(text, "chrome/browser/ui/browser_actions.cc").join("\n");
        for entry in added.split("{kActionTantalum").skip(1) {
            if let Some(idc) = entry.split_once(',').and_then(|(_, rest)| ident_after(rest.trim_start(), "")) {
                built.insert(idc.to_owned());
            }
        }
    }
    assert!(cases.len() >= 13, "only {} Tantalum commands found in the switch: {cases:?}", cases.len());
    let unmapped: Vec<_> = cases.difference(&mapped).collect();
    assert!(unmapped.is_empty(), "no action id (chrome_action_id.h) for {unmapped:?}");
    let unbuilt: Vec<_> = cases.difference(&built).collect();
    assert!(unbuilt.is_empty(), "no action built (browser_actions.cc) for {unbuilt:?}");
}

#[test]
fn stock_commands_tantalum_changes_run_its_switch() {
    // The stock commands whose `case` a macOS patch changes: Ctrl-Tab walks
    // back through recent tabs, and Show as Tab moves a little window's page.
    const CHANGED: [&str; 3] = ["IDC_CYCLE_TO_NEXT_TAB", "IDC_CYCLE_TO_PREV_TAB", "IDC_SHOW_AS_TAB"];
    let all = patches();
    let routed: String = all
        .iter()
        .flat_map(|(_, t)| added_to(t, "chrome/browser/ui/browser_actions.cc"))
        .collect::<Vec<_>>()
        .join("\n");
    for idc in CHANGED {
        assert!(
            routed.contains(&format!("->RunCommandFromAction({idc});")),
            "{idc}'s action still runs Chromium's code, not Tantalum's case"
        );
    }
}

#[test]
fn every_menu_command_tantalum_adds_is_in_the_command_bar() {
    // The command bar offers a fixed list (kTantalumCommands), so a command
    // added to a Mac menu but not to that list can't be found by name.
    let menu_pattern = command_ids_after(".command_id(");
    let table_pattern = command_ids_after("{");
    let all = patches();
    let mut menu = BTreeSet::new();
    let mut table = BTreeSet::new();
    // Commands added per entry of a list run from `FIRST + i` while `id <= LAST`.
    let mut first = None;
    let mut last = None;
    let mut values = BTreeMap::new();
    for (_, text) in &all {
        for line in added_to(text, "chrome/browser/ui/cocoa/main_menu_builder.mm") {
            menu.extend(menu_pattern(line));
        }
        for line in added_to(text, "chrome/browser/autocomplete/chrome_autocomplete_provider_client.cc") {
            table.extend(table_pattern(line));
            if line.contains("+ static_cast<int>(i)") {
                first = first_command_id(line);
            }
            if let Some(at) = line.find("id <= ") {
                last = first_command_id(&line[at..]);
            }
        }
        for line in added_to(text, "chrome/app/chrome_command_ids.h") {
            let mut words = line.split_whitespace();
            if let (Some("#define"), Some(name), Some(value)) = (words.next(), words.next(), words.next())
                && let Ok(value) = value.parse::<u32>()
            {
                values.insert(name.to_string(), value);
            }
        }
    }
    if let (Some(first), Some(last)) = (first, last) {
        let (low, high) = (values[&first], values[&last]);
        table.extend(values.iter().filter(|(_, v)| (low..=high).contains(*v)).map(|(n, _)| n.clone()));
    }
    assert!(menu.len() >= 20, "only {} menu commands found: {menu:?}", menu.len());
    let missing: Vec<_> = menu.difference(&table).collect();
    assert!(missing.is_empty(), "in a Mac menu but not in kTantalumCommands: {missing:?}");
}

/// The first `IDC_…` name in `line`.
fn first_command_id(line: &str) -> Option<String> {
    let at = line.find("IDC_")?;
    let id: String = line[at..].chars().take_while(|c| c.is_ascii_alphanumeric() || *c == '_').collect();
    Some(id)
}

/// The `IDC_…` names that follow `prefix` in a line.
fn command_ids_after(prefix: &'static str) -> impl Fn(&str) -> Vec<String> {
    move |line: &str| {
        let mut out = Vec::new();
        let mut rest = line;
        while let Some(at) = rest.find(prefix) {
            rest = &rest[at + prefix.len()..];
            if let Some(id) = ident_after(rest, "").filter(|id| id.starts_with("IDC_")) {
                out.push(id.to_owned());
            }
        }
        out
    }
}

#[test]
fn the_command_bar_runs_every_command_it_offers() {
    // Container commands come from the profile's list, not kTantalumCommands,
    // so a runner that only checks the table offers them and then ignores them.
    // A later patch can rewrite the loop, so follow the series to the end.
    let all = patches();
    let lines = net_added_to(&all, "chrome/browser/autocomplete/chrome_autocomplete_provider_client.cc");
    let at = lines
        .iter()
        .position(|l| l.contains("offered = offered ||"))
        .expect("ExecuteTantalumCommand's offered check is added by a patch");
    assert!(
        at > 0 && lines[at - 1].contains("GetTantalumCommands()"),
        "ExecuteTantalumCommand doesn't check what GetTantalumCommands offers: {:?}",
        lines.get(at.saturating_sub(1))
    );
}
