//! Writes a Netscape bookmarks file in the layout of Chromium's exporter
//! (`bookmark_html_writer.cc`), escaped for the reader that imports it
//! (`content_bookmark_parser_utils.cc`).
//!
//! That reader works one line at a time. It takes a link's title as everything
//! between the last `>` before `</A>` and that `</A>`, and reads an attribute
//! up to the next `"` not preceded by `\`. Then it HTML-unescapes the usual
//! entities. So:
//!
//! * titles have control characters (line breaks included) turned into spaces,
//!   then `&`, `<`, `>`, `"` and `'` escaped;
//! * attribute values have `&`, `<`, `>` and `"` escaped, and `\` is
//!   percent-encoded so it can never sit before the closing quote;
//! * a URL is kept only if it is `http` or `https` with no control characters
//!   or whitespace ([`clean_url`]).

use std::fmt::Write as _;

use crate::{Export, Node};

const HEADER: &str = "<!DOCTYPE NETSCAPE-Bookmark-file-1>\r\n\
<!-- This is an automatically generated file.\r\n     It will be read and overwritten.\r\n     DO NOT EDIT! -->\r\n\
<META HTTP-EQUIV=\"Content-Type\" CONTENT=\"text/html; charset=UTF-8\">\r\n\
<TITLE>Bookmarks</TITLE>\r\n<H1>Bookmarks</H1>\r\n<DL><p>\r\n";

/// Title of the folder that carries the bookmarks bar.
pub const BAR_TITLE: &str = "Bookmarks bar";

/// Returns `url` if it may go into the file, or `None` if it must be
/// dropped: not `http`/`https`, empty after the scheme, or containing a
/// control character or whitespace.
pub fn clean_url(url: &str) -> Option<String> {
    let url = url.trim();
    let (scheme, rest) = url.split_once(':')?;
    if !(scheme.eq_ignore_ascii_case("http") || scheme.eq_ignore_ascii_case("https")) {
        return None;
    }
    let rest = rest.strip_prefix("//")?;
    if rest.is_empty() || url.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return None;
    }
    Some(url.replace('\\', "%5C"))
}

/// A title as it will read back after import: control characters become
/// spaces. Escaping is reversed by the reader, so this is the whole change.
pub fn clean_title(title: &str) -> String {
    title.chars().map(|c| if c.is_control() { ' ' } else { c }).collect()
}

fn escape_content(text: &str, out: &mut String) {
    for c in clean_title(text).chars() {
        match c {
            '&' => out.push_str("&amp;"),
            // Escaping `>` is what keeps a title from ending early in
            // Chromium's reader; `<` and the quotes match its own exporter.
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            c => out.push(c),
        }
    }
}

fn escape_attribute(text: &str, out: &mut String) {
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            c => out.push(c),
        }
    }
}

fn indent(out: &mut String, depth: usize) {
    for _ in 0..depth {
        out.push_str("    ");
    }
}

fn write_folder_open(out: &mut String, depth: usize, title: &str, added: Option<i64>, bar: bool) {
    indent(out, depth);
    let _ = write!(out, "<DT><H3 ADD_DATE=\"{}\" LAST_MODIFIED=\"0\"", added.unwrap_or(0).max(0));
    if bar {
        out.push_str(" PERSONAL_TOOLBAR_FOLDER=\"true\"");
    }
    out.push('>');
    escape_content(title, out);
    out.push_str("</H3>\r\n");
    indent(out, depth);
    out.push_str("<DL><p>\r\n");
}

fn write_folder_close(out: &mut String, depth: usize) {
    indent(out, depth);
    out.push_str("</DL><p>\r\n");
}

fn write_node(out: &mut String, depth: usize, node: &Node) {
    match node {
        Node::Link { title, url, added } => {
            // Callers build links through `clean_url`; check again so the
            // writer alone guarantees the file never carries another scheme.
            let Some(url) = clean_url(url) else { return };
            indent(out, depth);
            out.push_str("<DT><A HREF=\"");
            escape_attribute(&url, out);
            let _ = write!(out, "\" ADD_DATE=\"{}\">", added.unwrap_or(0).max(0));
            escape_content(title, out);
            out.push_str("</A>\r\n");
        }
        Node::Folder { title, added, children } => {
            write_folder_open(out, depth, title, *added, false);
            for child in children {
                write_node(out, depth + 1, child);
            }
            write_folder_close(out, depth);
        }
    }
}

/// The whole bookmarks file for `export`.
pub fn render(export: &Export) -> String {
    let mut out = String::from(HEADER);
    if !export.bar.is_empty() {
        write_folder_open(&mut out, 1, BAR_TITLE, None, true);
        for node in &export.bar {
            write_node(&mut out, 2, node);
        }
        write_folder_close(&mut out, 1);
    }
    for node in &export.other {
        write_node(&mut out, 1, node);
    }
    out.push_str("</DL><p>\r\n");
    out
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;

    #[test]
    fn only_http_and_https_survive() {
        assert_eq!(clean_url("https://a.example/x").as_deref(), Some("https://a.example/x"));
        assert_eq!(clean_url("HTTP://a.example").as_deref(), Some("HTTP://a.example"));
        for bad in [
            "javascript:alert(1)",
            "JavaScript://x%0aalert(1)",
            "data:text/html,<b>x</b>",
            "file:///etc/passwd",
            "about:blank",
            "chrome://settings",
            "ardia://newtab",
            "https:",
            "https://",
            "https://a.example/\nx",
            "https://a.example/ x",
            "https://a.example/\u{2028}x",
            "",
        ] {
            assert_eq!(clean_url(bad), None, "{bad:?} must be dropped");
        }
    }

    #[test]
    fn surrounding_whitespace_is_trimmed_not_kept() {
        assert_eq!(clean_url(" https://a.example/\u{2028}").as_deref(), Some("https://a.example/"));
    }

    #[test]
    fn a_backslash_cannot_reach_the_closing_quote() {
        assert_eq!(clean_url("https://a.example/x\\").as_deref(), Some("https://a.example/x%5C"));
    }
}
