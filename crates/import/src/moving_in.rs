//! What Tantalum's Settings page offers under "Move in from another
//! browser": the browsers found on this Mac, and a private bookmarks file
//! made from one of them for Tantalum's own importer to read.
//!
//! Offers carry names only; nothing a profile holds (titles, addresses)
//! leaves this module except in the file written for the importer.

use std::fs::OpenOptions;
use std::io::Write as _;
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;

use crate::ardia::{self, Ardia};
use crate::browsers::{self, SOURCES};
use crate::netscape;

/// One browser, or one Ardia profile, to move in from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Offer {
    /// What the Settings page sends back to pick it: `ardia`,
    /// `ardia:<profile name>`, or a browser's slug such as `google-chrome`.
    pub id: String,
    /// What the page shows.
    pub label: String,
}

/// What a finished export held, in counts only.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Counts {
    pub links: usize,
    pub folders: usize,
}

fn slug(name: &str) -> String {
    name.to_ascii_lowercase().replace(' ', "-")
}

/// The browsers under `home` that have something to import, Ardia first.
#[must_use]
pub fn offers(home: &Path) -> Vec<Offer> {
    let mut out = Vec::new();
    if let Ok(a) = Ardia::open(&home.join(ardia::DIR_IN_HOME)) {
        let names = a.profile_names();
        if names.len() <= 1 {
            out.push(Offer { id: "ardia".into(), label: "Ardia".into() });
        } else {
            out.extend(names.into_iter().map(|n| Offer { id: format!("ardia:{n}"), label: format!("Ardia ({n})") }));
        }
    }
    for source in SOURCES {
        let has_sidebar = source.arc_sidebar.is_some_and(|p| home.join(p).is_file());
        if has_sidebar || !browsers::profiles(home, source).is_empty() {
            out.push(Offer { id: slug(source.name), label: source.name.into() });
        }
    }
    out
}

/// The bookmarks file for offer `id`, and what it holds.
///
/// # Errors
/// An unknown id, or the browser's files could not be read.
pub fn export(home: &Path, id: &str) -> Result<(String, Counts), String> {
    let (html, nodes) = if id == "ardia" || id.starts_with("ardia:") {
        let a = Ardia::open(&home.join(ardia::DIR_IN_HOME)).map_err(|e| e.to_string())?;
        let selection = a.select(id.strip_prefix("ardia:")).map_err(|e| e.to_string())?;
        let (export, _) = a.export(&selection).map_err(|e| e.to_string())?;
        let nodes: Vec<_> = export.bar.iter().chain(&export.other).cloned().collect();
        (netscape::render(&export), nodes)
    } else {
        let source = SOURCES.iter().find(|s| slug(s.name) == id).ok_or_else(|| format!("no browser called {id:?}"))?;
        let nodes = browsers::collect(home, source).map_err(|e| e.to_string())?;
        (browsers::to_bookmarks_html(source.name, &nodes), nodes)
    };
    let counts = Counts {
        links: nodes.iter().map(crate::Node::link_count).sum(),
        folders: nodes.iter().map(|n| usize::from(matches!(n, crate::Node::Folder { .. })) + n.folder_count()).sum(),
    };
    Ok((html, counts))
}

/// Writes `html` to a new file only this user can read.
///
/// # Errors
/// The file already exists, or could not be written.
pub fn write_private(out: &Path, html: &str) -> Result<(), String> {
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(out)
        .map_err(|e| format!("{}: {e}", out.display()))?;
    file.write_all(html.as_bytes()).and_then(|()| file.sync_all()).map_err(|e| format!("{}: {e}", out.display()))
}
