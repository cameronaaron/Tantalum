//! `tantalum-import`: bring a person's Ardia bookmarks, pinned tabs and open
//! tabs into Tantalum.
//!
//! The importer never writes into a browser profile. It reads Ardia's data
//! folder and writes one Netscape bookmarks file, which Tantalum imports
//! through Settings > Bookmarks HTML file. That is Chromium's tested importer:
//! it assigns IDs, merges into the bookmark model and needs no knowledge of the
//! profile's on-disk format, checksums or protected preferences.
//!
//! Titles and URLs come from web pages and are untrusted. [`netscape`] escapes
//! them so Chromium's line-based reader gets back exactly what was written, and
//! drops every URL that is not `http` or `https`.
#![forbid(unsafe_code)]

pub mod ardia;
pub mod browsers;
pub mod moving_in;
pub mod netscape;

/// One entry of the bookmark tree that is written out.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Node {
    Folder {
        title: String,
        /// Seconds since the Unix epoch, if known.
        added: Option<i64>,
        children: Vec<Node>,
    },
    Link {
        title: String,
        url: String,
        /// Seconds since the Unix epoch, if known.
        added: Option<i64>,
    },
}

impl Node {
    /// Links in this node and below it.
    pub fn link_count(&self) -> usize {
        match self {
            Node::Link { .. } => 1,
            Node::Folder { children, .. } => children.iter().map(Node::link_count).sum(),
        }
    }

    /// Folders below this node, not counting itself.
    pub fn folder_count(&self) -> usize {
        match self {
            Node::Link { .. } => 0,
            Node::Folder { children, .. } => children
                .iter()
                .map(|c| match c {
                    Node::Folder { .. } => 1 + c.folder_count(),
                    Node::Link { .. } => 0,
                })
                .sum(),
        }
    }
}

/// What goes into the bookmarks file.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Export {
    /// Goes to the bookmarks bar (Chromium's `PERSONAL_TOOLBAR_FOLDER`).
    pub bar: Vec<Node>,
    /// Goes to the top level of the file; Chromium files it under Other
    /// bookmarks, or an "Imported" folder if the profile already has some.
    pub other: Vec<Node>,
}
