//! Moving in from another browser: bookmarks from any Chromium-family browser
//! (Chrome, Arc, Brave, Edge, Vivaldi, Dia, Chromium), plus Arc's spaces,
//! pinned tabs and folders. [`crate::netscape`] writes them as a bookmarks HTML
//! file, which Tantalum imports.
//!
//! Chromium on macOS imports bookmarks only from Safari, Firefox and such a
//! file, so the conversion happens here. Passwords are not read here: each
//! browser exports a CSV that Tantalum's password manager imports.

use std::fs;
use std::path::{Path, PathBuf};

use serde_json::Value;

use crate::netscape::{clean_url, render};
use crate::{Export, Node};

/// A browser to import from, by the folder its profiles are in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Source {
    pub name: &'static str,
    /// Relative to the home directory.
    pub dir: &'static str,
    /// Arc keeps its sidebar (spaces, pinned tabs) beside its profiles.
    pub arc_sidebar: Option<&'static str>,
}

pub const SOURCES: &[Source] = &[
    Source {
        name: "Arc",
        dir: "Library/Application Support/Arc/User Data",
        arc_sidebar: Some("Library/Application Support/Arc/StorableSidebar.json"),
    },
    Source { name: "Google Chrome", dir: "Library/Application Support/Google/Chrome", arc_sidebar: None },
    Source { name: "Brave", dir: "Library/Application Support/BraveSoftware/Brave-Browser", arc_sidebar: None },
    Source { name: "Microsoft Edge", dir: "Library/Application Support/Microsoft Edge", arc_sidebar: None },
    Source { name: "Vivaldi", dir: "Library/Application Support/Vivaldi", arc_sidebar: None },
    Source { name: "Dia", dir: "Library/Application Support/Dia/User Data", arc_sidebar: None },
    Source { name: "Chromium", dir: "Library/Application Support/Chromium", arc_sidebar: None },
];

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum ImportError {
    #[error("{0}: {1}")]
    Io(PathBuf, String),
    #[error("{0} is not in the format expected: {1}")]
    Format(String, String),
}

/// The profile folders of a source that have bookmarks (`Default`,
/// `Profile 1`, ...), sorted.
#[must_use]
pub fn profiles(home: &Path, source: &Source) -> Vec<PathBuf> {
    let Ok(entries) = fs::read_dir(home.join(source.dir)) else { return Vec::new() };
    let mut v: Vec<PathBuf> = entries.flatten().map(|e| e.path()).filter(|p| p.join("Bookmarks").is_file()).collect();
    v.sort();
    v
}

fn chromium_node(v: &Value) -> Option<Node> {
    let title = v["name"].as_str().unwrap_or_default().to_owned();
    match v["type"].as_str()? {
        "url" => {
            let url = clean_url(v["url"].as_str()?)?;
            Some(Node::Link { title, url, added: None })
        }
        "folder" => Some(Node::Folder {
            title,
            added: None,
            children: v["children"]
                .as_array()
                .map(|c| c.iter().filter_map(chromium_node).collect())
                .unwrap_or_default(),
        }),
        _ => None,
    }
}

/// Parses a Chromium `Bookmarks` file into its root folders.
///
/// # Errors
/// [`ImportError::Format`] for a file that is not Chromium's bookmarks JSON.
pub fn parse_chromium_bookmarks(json: &[u8]) -> Result<Vec<Node>, ImportError> {
    let v: Value = serde_json::from_slice(json).map_err(|e| ImportError::Format("Bookmarks".into(), e.to_string()))?;
    let roots = v["roots"].as_object().ok_or_else(|| ImportError::Format("Bookmarks".into(), "no roots".into()))?;
    let mut out = Vec::new();
    for (key, label) in
        [("bookmark_bar", "Bookmarks Bar"), ("other", "Other Bookmarks"), ("synced", "Mobile Bookmarks")]
    {
        if let Some(Node::Folder { children, .. }) = roots.get(key).and_then(chromium_node)
            && !children.is_empty()
        {
            out.push(Node::Folder { title: label.into(), added: None, children });
        }
    }
    Ok(out)
}

/// Arc's sidebar lists alternate IDs and objects; keep the objects.
fn objects(v: &Value) -> Vec<&serde_json::Map<String, Value>> {
    v.as_array().map(|a| a.iter().filter_map(Value::as_object).collect()).unwrap_or_default()
}

/// Parses Arc's `StorableSidebar.json` into one folder per space, holding
/// that space's pinned tabs and folders.
///
/// # Errors
/// [`ImportError::Format`] when the file has no spaces or items.
pub fn parse_arc_sidebar(json: &[u8]) -> Result<Vec<Node>, ImportError> {
    let fmt = |m: &str| ImportError::Format("StorableSidebar.json".into(), m.into());
    let v: Value = serde_json::from_slice(json).map_err(|e| fmt(&e.to_string()))?;
    let containers = v["sidebar"]["containers"].as_array().ok_or_else(|| fmt("no sidebar.containers"))?;
    let container = containers
        .iter()
        .find(|c| c.get("spaces").is_some() && c.get("items").is_some())
        .ok_or_else(|| fmt("no container with spaces and items"))?;
    let items: std::collections::HashMap<&str, &serde_json::Map<String, Value>> =
        objects(&container["items"]).into_iter().filter_map(|i| Some((i.get("id")?.as_str()?, i))).collect();

    fn build(
        id: &str,
        items: &std::collections::HashMap<&str, &serde_json::Map<String, Value>>,
        depth: usize,
    ) -> Option<Node> {
        // Arc folders are shallow; the bound stops a cycle in a damaged file.
        if depth > 32 {
            return None;
        }
        let item = items.get(id)?;
        if let Some(tab) = item.get("data").and_then(|d| d.get("tab")) {
            let url = tab.get("savedURL")?.as_str()?;
            let title = item
                .get("title")
                .and_then(Value::as_str)
                .filter(|t| !t.is_empty())
                .or_else(|| tab.get("savedTitle").and_then(Value::as_str))
                .unwrap_or(url);
            return clean_url(url).map(|url| Node::Link { title: title.to_owned(), url, added: None });
        }
        let children: Vec<Node> = item
            .get("childrenIds")
            .and_then(Value::as_array)
            .map(|ids| ids.iter().filter_map(Value::as_str).filter_map(|c| build(c, items, depth + 1)).collect())
            .unwrap_or_default();
        let title = item.get("title").and_then(Value::as_str).unwrap_or("Folder").to_owned();
        Some(Node::Folder { title, added: None, children })
    }

    let mut out = Vec::new();
    for space in objects(&container["spaces"]) {
        let title = space.get("title").and_then(Value::as_str).unwrap_or("Space").to_owned();
        // containerIDs: ["pinned", "<id>", "unpinned", "<id>"].
        let ids: Vec<&str> = space
            .get("containerIDs")
            .and_then(Value::as_array)
            .map(|a| a.iter().filter_map(Value::as_str).collect())
            .unwrap_or_default();
        let Some(pinned) = ids.iter().position(|s| *s == "pinned").and_then(|i| ids.get(i + 1)) else { continue };
        let Some(Node::Folder { children, .. }) = build(pinned, &items, 0) else { continue };
        if !children.is_empty() {
            out.push(Node::Folder { title, added: None, children });
        }
    }
    if out.is_empty() && items.is_empty() {
        return Err(fmt("no items"));
    }
    Ok(out)
}

/// Writes `nodes` as a Netscape bookmarks file, under one folder named
/// for where they came from.
#[must_use]
pub fn to_bookmarks_html(from: &str, nodes: &[Node]) -> String {
    render(&Export {
        bar: Vec::new(),
        other: vec![Node::Folder { title: format!("Imported from {from}"), added: None, children: nodes.to_vec() }],
    })
}

/// Everything importable from `source`: each profile's bookmarks, and
/// Arc's spaces.
///
/// # Errors
/// [`ImportError`] for an unreadable or malformed file.
pub fn collect(home: &Path, source: &Source) -> Result<Vec<Node>, ImportError> {
    let read = |p: &Path| fs::read(p).map_err(|e| ImportError::Io(p.to_path_buf(), e.to_string()));
    let mut out = Vec::new();
    let profiles = profiles(home, source);
    let several = profiles.len() > 1;
    for profile in profiles {
        let nodes = parse_chromium_bookmarks(&read(&profile.join("Bookmarks"))?)?;
        if several {
            let name = profile.file_name().map_or_else(String::new, |n| n.to_string_lossy().into_owned());
            out.push(Node::Folder { title: name, added: None, children: nodes });
        } else {
            out.extend(nodes);
        }
    }
    if let Some(sidebar) = source.arc_sidebar.map(|p| home.join(p))
        && sidebar.is_file()
    {
        let spaces = parse_arc_sidebar(&read(&sidebar)?)?;
        if !spaces.is_empty() {
            out.push(Node::Folder { title: "Spaces".into(), added: None, children: spaces });
        }
    }
    Ok(out)
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;

    const CHROME: &str = r#"{"roots":{
        "bookmark_bar":{"type":"folder","name":"Bookmarks bar","children":[
            {"type":"url","name":"Docs","url":"https://docs.example/"},
            {"type":"folder","name":"Work","children":[
                {"type":"url","name":"Tracker <&>","url":"https://example.com/?a=1&b=2"},
                {"type":"url","name":"Bookmarklet","url":"javascript:alert(1)"}]}]},
        "other":{"type":"folder","name":"Other","children":[]},
        "synced":{"type":"folder","name":"Mobile","children":[
            {"type":"url","name":"Phone","url":"https://m.example/"}]}},
        "version":1}"#;

    #[test]
    fn chromium_bookmarks_keep_their_folders_and_drop_scripts() {
        let nodes = parse_chromium_bookmarks(CHROME.as_bytes()).unwrap();
        let titles: Vec<_> = nodes
            .iter()
            .map(|n| match n {
                Node::Folder { title, .. } => title.as_str(),
                Node::Link { .. } => "link",
            })
            .collect();
        assert_eq!(titles, ["Bookmarks Bar", "Mobile Bookmarks"], "empty folders are left out");
        let html = to_bookmarks_html("Google Chrome", &nodes);
        assert!(html.starts_with("<!DOCTYPE NETSCAPE-Bookmark-file-1>"));
        assert!(html.contains(">Imported from Google Chrome</H3>"));
        assert!(html.contains("<A HREF=\"https://example.com/?a=1&amp;b=2\" ADD_DATE=\"0\">Tracker &lt;&amp;&gt;</A>"));
        assert!(!html.contains("javascript:"), "{html}");
        assert_eq!(html.matches("<DL><p>").count(), html.matches("</DL><p>").count());
    }

    #[test]
    fn arc_spaces_become_folders_of_their_pinned_tabs() {
        let sidebar = r#"{"sidebar":{"containers":[{"global":{}},{
            "spaces":["s1",{"id":"s1","title":"Work","containerIDs":["pinned","p1","unpinned","u1"]},
                      {"id":"s2","title":"Empty","containerIDs":["pinned","p2"]}],
            "items":["p1",{"id":"p1","childrenIds":["t1","f1"],"data":{"itemContainer":{}}},
                     {"id":"t1","title":null,"data":{"tab":{"savedURL":"https://mail.example/","savedTitle":"Mail"}}},
                     {"id":"f1","title":"Docs","childrenIds":["t2","t3"],"data":{"list":{}}},
                     {"id":"t2","title":"Spec","data":{"tab":{"savedURL":"https://spec.example/","savedTitle":"x"}}},
                     {"id":"t3","title":"Evil","data":{"tab":{"savedURL":"data:text/html,hi"}}},
                     {"id":"p2","childrenIds":[]},
                     {"id":"u1","childrenIds":["t9"]},
                     {"id":"t9","data":{"tab":{"savedURL":"https://unpinned.example/"}}}]}]}}"#;
        let spaces = parse_arc_sidebar(sidebar.as_bytes()).unwrap();
        assert_eq!(
            spaces,
            [Node::Folder {
                title: "Work".into(),
                added: None,
                children: vec![
                    Node::Link { title: "Mail".into(), url: "https://mail.example/".into(), added: None },
                    Node::Folder {
                        title: "Docs".into(),
                        added: None,
                        children: vec![Node::Link {
                            title: "Spec".into(),
                            url: "https://spec.example/".into(),
                            added: None,
                        }],
                    },
                ],
            }],
            "pinned only; unpinned tabs, empty spaces and data: links stay out"
        );
    }

    #[test]
    fn a_cycle_in_a_damaged_sidebar_ends() {
        let sidebar = r#"{"sidebar":{"containers":[{
            "spaces":[{"id":"s","title":"Loop","containerIDs":["pinned","a"]}],
            "items":[{"id":"a","childrenIds":["b"]},{"id":"b","title":"B","childrenIds":["a"]}]}]}}"#;
        assert!(parse_arc_sidebar(sidebar.as_bytes()).is_ok());
    }

    #[test]
    fn profiles_and_sidebar_are_collected_from_home() {
        let home = tempfile::tempdir().unwrap();
        let arc = SOURCES[0];
        for p in ["Default", "Profile 1"] {
            let dir = home.path().join(arc.dir).join(p);
            fs::create_dir_all(&dir).unwrap();
            fs::write(dir.join("Bookmarks"), CHROME).unwrap();
        }
        fs::create_dir_all(home.path().join(arc.dir).join("System Profile")).unwrap();
        assert_eq!(profiles(home.path(), &arc).len(), 2, "only folders with a Bookmarks file");
        let nodes = collect(home.path(), &arc).unwrap();
        assert!(matches!(&nodes[0], Node::Folder { title, .. } if title == "Default"));
        assert!(matches!(&nodes[1], Node::Folder { title, .. } if title == "Profile 1"));
        assert!(collect(home.path(), &SOURCES[1]).unwrap().is_empty(), "a browser that is not installed");
    }

    #[test]
    fn malformed_files_are_errors_not_empty_imports() {
        assert!(parse_chromium_bookmarks(b"{}").is_err());
        assert!(parse_arc_sidebar(b"[]").is_err());
    }
}
