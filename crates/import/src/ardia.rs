//! Reads an Ardia data folder (`~/Library/Application Support/com.ardia.browser`).
//!
//! Two layers matter:
//!
//! * `Chromium/` is a Chromium user-data folder. `Local State` lists its
//!   profiles and each profile folder has a `Bookmarks` JSON file.
//! * `session.json` is Ardia's own state: its profiles, tabs (with pinned
//!   tiles) and tab groups.
//!
//! Ardia's profile IDs in `session.json` are not linked to Chromium profile
//! folders anywhere in the data, so the two are matched by name. With one
//! profile on each side there is nothing to choose; otherwise the caller must
//! name the profile and [`Ardia::select`] refuses to guess.
//!
//! Ardia's `bookmarks-cache.json` mirrors the Chromium `Bookmarks` file (the
//! same URLs in a real folder), so only the Chromium file is read.
//!
//! Ardia changes its format between releases, so everything is read through
//! `serde_json::Value` with lenient accessors. A missing or mistyped field
//! drops that one entry, not the whole import.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

use serde_json::Value;

use crate::netscape::clean_url;
use crate::{Export, Node};

/// Folder holding Ardia's pinned tiles and pinned tabs.
pub const PINNED_FOLDER: &str = "Pinned";
/// Folder holding Ardia's open tabs, with a subfolder per tab group.
pub const OPEN_TABS_FOLDER: &str = "Open tabs";
/// Title given to a tab group without a name.
pub const UNNAMED_GROUP: &str = "Tab group";

/// Seconds between 1601-01-01 (Chromium's bookmark epoch) and 1970-01-01.
const WINDOWS_TO_UNIX_SECONDS: i64 = 11_644_473_600;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("{path}: {source}")]
    Read { path: PathBuf, source: std::io::Error },
    #[error("{path}: not valid JSON: {source}")]
    Json { path: PathBuf, source: serde_json::Error },
    #[error("{0} is not an Ardia data folder: it has neither Chromium/Local State nor session.json")]
    NotArdia(PathBuf),
    #[error("Ardia has {count} profiles; choose one with --profile: {names}")]
    Ambiguous { count: usize, names: String },
    #[error("Ardia has no profile named {0:?}")]
    NoSuchProfile(String),
    #[error("only Ardia's {found} has a profile named {name:?}; its {missing} would be left out")]
    HalfMatch { name: String, found: &'static str, missing: &'static str },
}

/// Ardia's data folder, relative to the home directory.
pub const DIR_IN_HOME: &str = "Library/Application Support/com.ardia.browser";

/// Ardia's default data folder for the current user.
pub fn default_dir() -> Option<PathBuf> {
    let home = std::env::var_os("HOME")?;
    Some(PathBuf::from(home).join(DIR_IN_HOME))
}

fn read_json(path: &Path) -> Result<Option<Value>, Error> {
    match fs::read(path) {
        Ok(bytes) => {
            serde_json::from_slice(&bytes).map(Some).map_err(|source| Error::Json { path: path.to_owned(), source })
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(source) => Err(Error::Read { path: path.to_owned(), source }),
    }
}

fn str_of<'a>(v: &'a Value, key: &str) -> Option<&'a str> {
    v.get(key)?.as_str()
}

/// A Chromium profile folder inside `Chromium/`.
#[derive(Debug, Clone)]
pub struct ChromiumProfile {
    pub dir: String,
    pub name: String,
}

/// A profile from `session.json`.
#[derive(Debug, Clone)]
pub struct SessionProfile {
    pub id: String,
    pub name: String,
    pub color: Option<String>,
}

/// An Ardia data folder, read but not yet turned into an export.
#[derive(Debug)]
pub struct Ardia {
    root: PathBuf,
    chromium: Vec<ChromiumProfile>,
    session: Option<Value>,
}

/// The profile pair an import reads from.
#[derive(Debug, Clone)]
pub struct Selection {
    pub chromium: Option<ChromiumProfile>,
    pub session: Option<SessionProfile>,
}

/// What an import found, in counts only.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Summary {
    pub bookmarks: usize,
    pub bookmark_folders: usize,
    pub pinned: usize,
    pub open_tabs: usize,
    pub groups: usize,
    /// Entries left out: blank, or not `http`/`https`.
    pub skipped: usize,
}

impl Ardia {
    /// Reads the profile lists of the Ardia folder at `root`.
    pub fn open(root: &Path) -> Result<Self, Error> {
        let local_state = read_json(&root.join("Chromium/Local State"))?;
        let session = read_json(&root.join("session.json"))?;
        if local_state.is_none() && session.is_none() {
            return Err(Error::NotArdia(root.to_owned()));
        }
        let mut chromium: Vec<ChromiumProfile> = local_state
            .as_ref()
            .and_then(|v| v.pointer("/profile/info_cache")?.as_object())
            .map(|cache| {
                cache
                    .iter()
                    .map(|(dir, info)| ChromiumProfile {
                        dir: dir.clone(),
                        name: str_of(info, "name").unwrap_or(dir).to_owned(),
                    })
                    .collect()
            })
            .unwrap_or_default();
        // Profile folders must be plain names inside Chromium/.
        chromium.retain(|p| !p.dir.is_empty() && p.dir != "." && p.dir != ".." && !p.dir.contains(['/', '\\']));
        Ok(Self { root: root.to_owned(), chromium, session })
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Every profile name either layer knows, sorted, without repeats.
    #[must_use]
    pub fn profile_names(&self) -> Vec<String> {
        let names: BTreeSet<String> = self
            .chromium
            .iter()
            .map(|p| p.name.clone())
            .chain(self.session_profiles().into_iter().map(|p| p.name))
            .collect();
        names.into_iter().collect()
    }

    fn session_profiles(&self) -> Vec<SessionProfile> {
        let Some(profiles) = self.session.as_ref().and_then(|s| s.get("profiles")?.as_object()) else {
            return Vec::new();
        };
        profiles
            .iter()
            .map(|(key, p)| SessionProfile {
                id: str_of(p, "id").unwrap_or(key).to_owned(),
                name: str_of(p, "name").unwrap_or(key).to_owned(),
                color: str_of(p, "color").map(str::to_owned),
            })
            .collect()
    }

    /// Picks the profile to import. With `name`, both layers are matched by
    /// that name; without it, each layer must have at most one profile.
    pub fn select(&self, name: Option<&str>) -> Result<Selection, Error> {
        let session = self.session_profiles();
        match name {
            Some(name) => {
                let chromium = self.chromium.iter().find(|p| p.name == name).cloned();
                let session = session.into_iter().find(|p| p.name == name);
                if chromium.is_none() && session.is_none() {
                    return Err(Error::NoSuchProfile(name.to_owned()));
                }
                // A side that has profiles must have this one, or half the
                // data would be dropped without a word.
                let has_session = self.session.as_ref().is_some_and(|s| s.get("profiles").is_some());
                if chromium.is_none() && !self.chromium.is_empty() {
                    return Err(Error::HalfMatch { name: name.to_owned(), found: "tab list", missing: "bookmarks" });
                }
                if session.is_none() && has_session && !self.session_profiles().is_empty() {
                    return Err(Error::HalfMatch { name: name.to_owned(), found: "bookmarks", missing: "tabs" });
                }
                Ok(Selection { chromium, session })
            }
            None => {
                if self.chromium.len() > 1 || session.len() > 1 {
                    let names: BTreeSet<&str> = self
                        .chromium
                        .iter()
                        .map(|p| p.name.as_str())
                        .chain(session.iter().map(|p| p.name.as_str()))
                        .collect();
                    return Err(Error::Ambiguous {
                        count: self.chromium.len().max(session.len()),
                        names: names.into_iter().collect::<Vec<_>>().join(", "),
                    });
                }
                Ok(Selection { chromium: self.chromium.first().cloned(), session: session.into_iter().next() })
            }
        }
    }

    /// Builds the bookmarks file contents for `selection`.
    pub fn export(&self, selection: &Selection) -> Result<(Export, Summary), Error> {
        let mut export = Export::default();
        let mut summary = Summary::default();

        if let Some(profile) = &selection.chromium {
            let path = self.root.join("Chromium").join(&profile.dir).join("Bookmarks");
            if let Some(bookmarks) = read_json(&path)? {
                let root = |key: &str| bookmarks.pointer(&format!("/roots/{key}")).cloned();
                if let Some(bar) = root("bookmark_bar") {
                    export.bar = children(&bar, &mut summary);
                }
                if let Some(other) = root("other") {
                    export.other.extend(children(&other, &mut summary));
                }
                if let Some(synced) = root("synced") {
                    let nodes = children(&synced, &mut summary);
                    if !nodes.is_empty() {
                        summary.bookmark_folders += 1;
                        export.other.push(Node::Folder {
                            title: "Mobile bookmarks".to_owned(),
                            added: None,
                            children: nodes,
                        });
                    }
                }
            }
        }

        if let (Some(session), Some(profile)) = (&self.session, &selection.session) {
            let (pinned, open) = tabs(session, &profile.id, &mut summary);
            if !pinned.is_empty() {
                export.other.insert(0, folder(PINNED_FOLDER, pinned));
            }
            if !open.is_empty() {
                let at = usize::from(
                    matches!(export.other.first(), Some(Node::Folder { title, .. }) if title == PINNED_FOLDER),
                );
                export.other.insert(at, folder(OPEN_TABS_FOLDER, open));
            }
        }
        Ok((export, summary))
    }
}

fn folder(title: &str, children: Vec<Node>) -> Node {
    Node::Folder { title: title.to_owned(), added: None, children }
}

/// Chromium stores `date_added` as a decimal string of microseconds since
/// 1601-01-01.
fn chromium_time(v: &Value) -> Option<i64> {
    let micros: i64 = match v.get("date_added")? {
        Value::String(s) => s.parse().ok()?,
        Value::Number(n) => n.as_i64()?,
        _ => return None,
    };
    let seconds = micros / 1_000_000 - WINDOWS_TO_UNIX_SECONDS;
    (seconds > 0).then_some(seconds)
}

/// Ardia stores times as milliseconds since the Unix epoch.
fn ardia_time(v: &Value, key: &str) -> Option<i64> {
    let ms = v.get(key)?.as_f64()?;
    let seconds = (ms / 1000.0) as i64;
    (seconds > 0).then_some(seconds)
}

fn children(node: &Value, summary: &mut Summary) -> Vec<Node> {
    let Some(list) = node.get("children").and_then(Value::as_array) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for child in list {
        let title = str_of(child, "name").unwrap_or_default().to_owned();
        match str_of(child, "type") {
            Some("url") => match str_of(child, "url").and_then(clean_url) {
                Some(url) => {
                    summary.bookmarks += 1;
                    out.push(Node::Link { title, url, added: chromium_time(child) });
                }
                None => summary.skipped += 1,
            },
            Some("folder") => {
                summary.bookmark_folders += 1;
                out.push(Node::Folder { title, added: chromium_time(child), children: children(child, summary) });
            }
            _ => {}
        }
    }
    out
}

struct Tab<'a> {
    value: &'a Value,
    pinned: bool,
}

fn tab_link(tab: &Tab<'_>, summary: &mut Summary) -> Option<Node> {
    let v = tab.value;
    // A pinned tile reopens at its pinned address, not wherever it was
    // last navigated to.
    let url = if tab.pinned { str_of(v, "pinnedUrl").or_else(|| str_of(v, "url")) } else { str_of(v, "url") };
    let Some(url) = url.and_then(clean_url) else {
        summary.skipped += 1;
        return None;
    };
    let title = str_of(v, "customTitle")
        .filter(|t| !t.trim().is_empty())
        .or_else(|| str_of(v, "title"))
        .filter(|t| !t.trim().is_empty())
        .unwrap_or(&url)
        .to_owned();
    Some(Node::Link { title, url, added: ardia_time(v, "createdAt") })
}

/// Splits the profile's tabs into the pinned folder and the open-tabs
/// folder. Grouped tabs go into a subfolder per group, placed where the
/// group's first tab was; a pinned group goes under the pinned folder.
fn tabs(session: &Value, profile_id: &str, summary: &mut Summary) -> (Vec<Node>, Vec<Node>) {
    let in_profile = |v: &Value| str_of(v, "profileId") == Some(profile_id);
    let all: Vec<&Value> = session
        .get("tabs")
        .and_then(Value::as_array)
        .map(|t| t.iter().filter(|v| in_profile(v)).collect())
        .unwrap_or_default();
    let by_id: BTreeMap<&str, &Value> = all.iter().filter_map(|v| Some((str_of(v, "id")?, *v))).collect();

    // tab id -> index of its group
    let groups: Vec<&Value> = session
        .get("groups")
        .and_then(Value::as_array)
        .map(|g| g.iter().filter(|v| in_profile(v)).collect())
        .unwrap_or_default();
    let mut group_of: BTreeMap<&str, usize> = BTreeMap::new();
    for (i, g) in groups.iter().enumerate() {
        for id in g.get("tabIds").and_then(Value::as_array).into_iter().flatten() {
            if let Some(id) = id.as_str()
                && by_id.contains_key(id)
            {
                group_of.entry(id).or_insert(i);
            }
        }
    }

    let is_pinned = |v: &Value| v.get("pin").is_some_and(|p| !p.is_null());
    let mut pinned = Vec::new();
    let mut open = Vec::new();
    let mut placed_groups = BTreeSet::new();
    for v in &all {
        let id = str_of(v, "id").unwrap_or_default();
        if let Some(&g) = group_of.get(id) {
            if !placed_groups.insert(g) {
                continue;
            }
            let group = groups[g];
            let group_pinned = group.get("pinned").and_then(Value::as_bool).unwrap_or(false);
            let mut members = Vec::new();
            for tab_id in group.get("tabIds").and_then(Value::as_array).into_iter().flatten() {
                let Some(tab) = tab_id.as_str().and_then(|t| by_id.get(t)) else { continue };
                if group_of.get(str_of(tab, "id").unwrap_or_default()) != Some(&g) {
                    continue;
                }
                let tab = Tab { value: tab, pinned: group_pinned || is_pinned(tab) };
                if let Some(link) = tab_link(&tab, summary) {
                    // Counted by where it lands: the group's folder.
                    if group_pinned {
                        summary.pinned += 1;
                    } else {
                        summary.open_tabs += 1;
                    }
                    members.push(link);
                }
            }
            if members.is_empty() {
                continue;
            }
            summary.groups += 1;
            let title = str_of(group, "name").filter(|t| !t.trim().is_empty()).unwrap_or(UNNAMED_GROUP).to_owned();
            let node = Node::Folder { title, added: ardia_time(group, "createdAt"), children: members };
            if group_pinned {
                pinned.push(node)
            } else {
                open.push(node)
            }
            continue;
        }
        let tab = Tab { value: v, pinned: is_pinned(v) };
        if let Some(link) = tab_link(&tab, summary) {
            if tab.pinned {
                summary.pinned += 1;
                pinned.push(link);
            } else {
                summary.open_tabs += 1;
                open.push(link);
            }
        }
    }
    (pinned, open)
}
