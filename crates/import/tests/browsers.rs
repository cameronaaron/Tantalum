//! Bookmarks from other Chromium-family browsers read back exactly through a
//! port of Chromium's reader, whatever their titles hold. Before this
//! importer shared `netscape`'s writer, a title with a line break split its
//! entry across lines and a URL ending in `\` ran past its closing quote.
#![forbid(unsafe_code)]
#![allow(clippy::unwrap_used, clippy::expect_used)] // test-only crate

mod common;

use tantalum_import::browsers::{parse_chromium_bookmarks, to_bookmarks_html};

#[test]
fn hostile_bookmark_titles_and_urls_read_back_exactly() {
    let titles = ["line\nbreak", "</A><DT><A HREF=\"javascript:x\">y", "a > b", "ok"];
    let urls = ["https://a.example/", "https://b.example/x\\", "https://c.example/?a=1&b=\"2\"", "https://d.example/"];
    let children: Vec<serde_json::Value> =
        titles.iter().zip(urls).map(|(t, u)| serde_json::json!({"type": "url", "name": t, "url": u})).collect();
    let file = serde_json::json!({"roots": {"bookmark_bar": {"type": "folder", "children": children}}});
    let nodes = parse_chromium_bookmarks(&serde_json::to_vec(&file).unwrap()).unwrap();
    let entries = common::parse(&to_bookmarks_html("Google Chrome", &nodes));
    let got: Vec<(String, String, Vec<String>)> = entries.into_iter().map(|e| (e.title, e.url, e.path)).collect();
    let path = vec!["Imported from Google Chrome".to_owned(), "Bookmarks Bar".to_owned()];
    assert_eq!(
        got,
        vec![
            ("line break".to_owned(), urls[0].to_owned(), path.clone()),
            (titles[1].to_owned(), urls[1].replace('\\', "%5C"), path.clone()),
            (titles[2].to_owned(), urls[2].to_owned(), path.clone()),
            (titles[3].to_owned(), urls[3].to_owned(), path),
        ]
    );
}
