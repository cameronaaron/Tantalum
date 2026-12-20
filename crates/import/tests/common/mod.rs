//! A port of the parts of Chromium 159's bookmarks-file reader
//! (`components/user_data_importer/content/content_bookmark_parser_utils.cc`,
//! `ParseBookmarksUnsafe`) that decide what a written file imports as. Tests
//! read the importer's output with it, so a file that would import
//! differently from what was meant fails here.
//!
//! Kept to the reader's rules, quirks included: one line per entry, the
//! title ends at the first `</A>` and starts after the last `>` before it,
//! an attribute value ends at the first `"` not preceded by `\`.
#![allow(dead_code)]

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub is_folder: bool,
    pub in_toolbar: bool,
    pub path: Vec<String>,
    pub title: String,
    pub url: String,
}

fn strip_dt(line: &str) -> &str {
    if line.len() >= 4 && line[..4].eq_ignore_ascii_case("<DT>") {
        line[4..].trim_start_matches([' ', '\t', '\n', '\r', '\x0b', '\x0c'])
    } else {
        line
    }
}

fn get_attribute(list: &str, attribute: &str) -> Option<String> {
    let lookup = format!("{attribute}=\"");
    let begin = list.find(&lookup)? + lookup.len();
    let bytes = list.as_bytes();
    let mut end = begin;
    while end < bytes.len() {
        if bytes[end] == b'"' && (end == begin || bytes[end - 1] != b'\\') {
            break;
        }
        end += 1;
    }
    if end == bytes.len() {
        return None;
    }
    Some(list[begin..end].to_owned())
}

/// `base::UnescapeForHTML`: the five entities, in one pass.
pub fn unescape(text: &str) -> String {
    const ENTITIES: [(&str, char); 5] =
        [("&amp;", '&'), ("&lt;", '<'), ("&gt;", '>'), ("&quot;", '"'), ("&#39;", '\'')];
    let mut out = String::new();
    let mut rest = text;
    'outer: while let Some(i) = rest.find('&') {
        out.push_str(&rest[..i]);
        rest = &rest[i..];
        for (entity, c) in ENTITIES {
            if rest.starts_with(entity) {
                out.push(c);
                rest = &rest[entity.len()..];
                continue 'outer;
            }
        }
        out.push('&');
        rest = &rest[1..];
    }
    out.push_str(rest);
    out
}

/// (title, toolbar) for a folder line.
fn parse_folder(line: &str) -> Option<(String, bool)> {
    let line = strip_dt(line);
    if !line.starts_with("<H3") {
        return None;
    }
    let end = line.find("</H3>")?;
    let tag_end = line[..end].rfind('>')? + 1;
    if tag_end < 3 {
        return None;
    }
    let attributes = &line[3..tag_end - 1];
    let toolbar = get_attribute(attributes, "PERSONAL_TOOLBAR_FOLDER").is_some_and(|v| v.eq_ignore_ascii_case("true"));
    Some((unescape(&line[tag_end..end]), toolbar))
}

/// (title, url) for a link line.
fn parse_link(line: &str) -> Option<(String, String)> {
    let line = strip_dt(line);
    if !line.starts_with("<A") {
        return None;
    }
    let end = line.find("</A>")?;
    let tag_end = line[..end].rfind('>')? + 1;
    if tag_end < 2 {
        return None;
    }
    let attributes = &line[2..tag_end - 1];
    if get_attribute(attributes, "FEEDURL").is_some() {
        return None;
    }
    let url = get_attribute(attributes, "HREF")?;
    Some((unescape(&line[tag_end..end]), unescape(&url)))
}

/// Everything the file imports as, in order.
pub fn parse(html: &str) -> Vec<Entry> {
    let mut out = Vec::new();
    let mut last_folder = String::new();
    let mut last_folder_on_toolbar = false;
    let mut last_folder_is_empty = true;
    let mut has_subfolder = false;
    let mut has_last_folder = false;
    let mut path: Vec<String> = Vec::new();
    let mut toolbar_folder_index = 0usize;
    for raw in html.split('\n') {
        let mut line = raw.trim_matches([' ', '\t', '\n', '\r', '\x0b', '\x0c']);
        while line.len() >= 4 && line[..4].eq_ignore_ascii_case("<HR>") {
            line = line[4..].trim_matches(' ');
        }
        if let Some((title, toolbar)) = parse_folder(line) {
            last_folder = title;
            last_folder_on_toolbar = toolbar;
            has_last_folder = true;
            continue;
        }
        if let Some((title, url)) = parse_link(line) {
            last_folder_is_empty = false;
            let (in_toolbar, entry_path) = if toolbar_folder_index > 0 {
                (true, path[toolbar_folder_index - 1..].to_vec())
            } else {
                if !has_subfolder && has_last_folder {
                    path.push(std::mem::take(&mut last_folder));
                    has_last_folder = false;
                }
                (false, path.clone())
            };
            out.push(Entry { is_folder: false, in_toolbar, path: entry_path, title, url });
            continue;
        }
        if line.len() >= 4 && line[..4].eq_ignore_ascii_case("<DL>") {
            has_subfolder = true;
            if has_last_folder {
                path.push(std::mem::take(&mut last_folder));
                has_last_folder = false;
            }
            if last_folder_on_toolbar && toolbar_folder_index == 0 {
                toolbar_folder_index = path.len();
            }
            last_folder_is_empty = true;
        } else if line.len() >= 5 && line[..5].eq_ignore_ascii_case("</DL>") {
            let Some(folder_title) = path.pop() else { break };
            if last_folder_is_empty {
                if toolbar_folder_index > 0 {
                    if toolbar_folder_index <= path.len() {
                        out.push(Entry {
                            is_folder: true,
                            in_toolbar: true,
                            path: path[toolbar_folder_index - 1..].to_vec(),
                            title: folder_title,
                            url: String::new(),
                        });
                    }
                } else {
                    out.push(Entry {
                        is_folder: true,
                        in_toolbar: false,
                        path: path.clone(),
                        title: folder_title,
                        url: String::new(),
                    });
                }
                last_folder_is_empty = false;
            }
            if toolbar_folder_index > path.len() {
                toolbar_folder_index = 0;
            }
        }
    }
    out
}
