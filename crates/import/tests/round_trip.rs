//! The bookmarks file reads back, through a port of Chromium's reader,
//! exactly as the importer meant it, however hostile the titles and URLs.
#![forbid(unsafe_code)]
#![allow(clippy::unwrap_used, clippy::expect_used)] // test-only crate

mod common;

use common::{Entry, parse};
use tantalum_import::netscape::{BAR_TITLE, clean_title, clean_url, render};
use tantalum_import::{Export, Node};

const HOSTILE_TITLES: &[&str] = &[
    "plain",
    "</A><DT><A HREF=\"javascript:alert(1)\">x",
    "a > b < c",
    "Tom & Jerry &amp; friends &lt;3",
    "quote \" and ' apostrophe",
    "line\nbreak\r\nand\ttab",
    "</H3><DL><p>",
    "</DL><p>",
    "<DT><H3 PERSONAL_TOOLBAR_FOLDER=\"true\">Bar</H3>",
    "back\\slash\\",
    "unicode ✓ — ünïcödé 日本語",
    "",
];

const HOSTILE_URLS: &[&str] = &[
    "https://a.example/",
    "https://a.example/?q=\"x\"&y=<z>",
    "https://a.example/path\\",
    "https://a.example/&amp;literal",
    "http://a.example/\"ADD_DATE=\"1",
    "https://a.example/#</A>",
];

fn link(title: &str, url: &str) -> Node {
    Node::Link { title: title.to_owned(), url: url.to_owned(), added: Some(1_700_000_000) }
}

fn links() -> Vec<(String, String)> {
    let mut out = Vec::new();
    for (i, t) in HOSTILE_TITLES.iter().enumerate() {
        out.push((t.to_string(), HOSTILE_URLS[i % HOSTILE_URLS.len()].to_owned()));
    }
    out
}

#[test]
fn hostile_titles_and_urls_read_back_exactly() {
    let pairs = links();
    let mut export = Export { bar: pairs.iter().map(|(t, u)| link(t, u)).collect(), other: Vec::new() };
    export.other.push(Node::Folder {
        title: "</H3><DT><A HREF=\"javascript:x\">folder".to_owned(),
        added: None,
        children: pairs.iter().map(|(t, u)| link(t, u)).collect(),
    });
    let html = render(&export);
    let entries = parse(&html);

    let mut expected = Vec::new();
    for (t, u) in &pairs {
        expected.push(Entry {
            is_folder: false,
            in_toolbar: true,
            path: vec![BAR_TITLE.to_owned()],
            title: clean_title(t),
            url: clean_url(u).expect("test URLs are http(s)"),
        });
    }
    for (t, u) in &pairs {
        expected.push(Entry {
            is_folder: false,
            in_toolbar: false,
            path: vec!["</H3><DT><A HREF=\"javascript:x\">folder".to_owned()],
            title: clean_title(t),
            url: clean_url(u).expect("test URLs are http(s)"),
        });
    }
    assert_eq!(entries, expected, "file:\n{html}");
    assert!(entries.iter().all(|e| !e.url.to_ascii_lowercase().starts_with("javascript")));
}

#[test]
fn only_http_and_https_reach_the_file() {
    let export = Export {
        bar: Vec::new(),
        other: ["javascript:alert(1)", "data:text/html,x", "file:///etc/passwd", "https://ok.example/"]
            .iter()
            .map(|u| link("t", u))
            .collect(),
    };
    let entries = parse(&render(&export));
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].url, "https://ok.example/");
}

#[test]
fn nested_and_empty_folders_keep_their_place() {
    let mut export = Export::default();
    export.other.push(Node::Folder {
        title: "outer".to_owned(),
        added: None,
        children: vec![
            Node::Folder { title: "empty".to_owned(), added: None, children: vec![] },
            Node::Folder {
                title: "inner".to_owned(),
                added: None,
                children: vec![link("deep", "https://deep.example/")],
            },
            link("shallow", "https://shallow.example/"),
        ],
    });
    let entries = parse(&render(&export));
    let summary: Vec<(bool, Vec<String>, String)> =
        entries.into_iter().map(|e| (e.is_folder, e.path, e.title)).collect();
    assert_eq!(
        summary,
        vec![
            (true, vec!["outer".to_owned()], "empty".to_owned()),
            (false, vec!["outer".to_owned(), "inner".to_owned()], "deep".to_owned()),
            (false, vec!["outer".to_owned()], "shallow".to_owned()),
        ]
    );
}
