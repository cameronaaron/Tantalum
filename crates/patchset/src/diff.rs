//! A strict parser for the unified diffs in `patches/`.
//!
//! Patch files may carry free text before the first diff (licence headers,
//! commit messages) and a `git format-patch` signature at the end. Inside a
//! hunk, every line must match the `@@ -a,b +c,d @@` header. A hunk whose body
//! disagrees with its header is an error here, where a unit test finds it in
//! milliseconds, not when `patch` fails hours into an RPM build.

use thiserror::Error;

/// One line of a hunk body.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Line {
    Context(String),
    Added(String),
    Removed(String),
    /// `\ No newline at end of file`: the line before it ends its file
    /// without a newline (on the old side, the new side, or both for context).
    NoNewline,
}

/// One `@@` hunk.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hunk {
    pub old_start: u32,
    pub old_len: u32,
    pub new_start: u32,
    pub new_len: u32,
    pub lines: Vec<Line>,
    /// Blank context lines that were missing at the end of the patch file
    /// and were filled in (see [`parse`]).
    pub padded: u32,
}

impl Hunk {
    /// The text of the hunk before the patch: context and removed lines.
    #[must_use]
    pub fn before(&self) -> Vec<&str> {
        self.lines
            .iter()
            .filter_map(|l| match l {
                Line::Context(s) | Line::Removed(s) => Some(s.as_str()),
                Line::Added(_) | Line::NoNewline => None,
            })
            .collect()
    }

    /// The text of the hunk after the patch: context and added lines.
    #[must_use]
    pub fn after(&self) -> Vec<&str> {
        self.lines
            .iter()
            .filter_map(|l| match l {
                Line::Context(s) | Line::Added(s) => Some(s.as_str()),
                Line::Removed(_) | Line::NoNewline => None,
            })
            .collect()
    }
}

/// Renders hunks back to unified-diff text.
fn render_hunk(h: &Hunk, out: &mut String) {
    use std::fmt::Write as _;
    let _ = writeln!(out, "@@ -{},{} +{},{} @@", h.old_start, h.old_len, h.new_start, h.new_len);
    for l in &h.lines {
        let (sigil, text) = match l {
            Line::Context(t) => (' ', t),
            Line::Added(t) => ('+', t),
            Line::Removed(t) => ('-', t),
            Line::NoNewline => {
                out.push_str("\\ No newline at end of file\n");
                continue;
            }
        };
        out.push(sigil);
        out.push_str(text);
        out.push('\n');
    }
}

/// Renders parsed file patches as a normalised unified diff: no free text,
/// every hunk exactly as long as its header says.
#[must_use]
pub fn render(files: &[FilePatch]) -> String {
    let mut out = String::new();
    for f in files {
        out.push_str("--- ");
        out.push_str(&f.old_path.as_ref().map_or_else(|| "/dev/null".to_owned(), |p| format!("a/{p}")));
        out.push_str("\n+++ ");
        out.push_str(&f.new_path.as_ref().map_or_else(|| "/dev/null".to_owned(), |p| format!("b/{p}")));
        out.push('\n');
        for h in &f.hunks {
            render_hunk(h, &mut out);
        }
    }
    out
}

/// All hunks for one file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FilePatch {
    /// Path before the patch, without the `a/` prefix; `None` for a new file.
    pub old_path: Option<String>,
    /// Path after the patch, without the `b/` prefix; `None` for a deletion.
    pub new_path: Option<String>,
    pub hunks: Vec<Hunk>,
}

impl FilePatch {
    /// The path this patch touches (the new path, or the old one for a deletion).
    #[must_use]
    pub fn path(&self) -> &str {
        self.new_path.as_deref().or(self.old_path.as_deref()).unwrap_or("")
    }
}

#[derive(Debug, Error, PartialEq, Eq)]
pub enum DiffError {
    #[error("line {line}: malformed hunk header {header:?}")]
    BadHeader { line: usize, header: String },
    #[error("line {line}: unexpected {found:?} inside a hunk that still needs {old_left} old / {new_left} new lines")]
    BadHunkLine { line: usize, found: String, old_left: u32, new_left: u32 },
    #[error("hunk starting at line {line} ends early: still needs {old_left} old / {new_left} new lines")]
    Truncated { line: usize, old_left: u32, new_left: u32 },
    #[error("file header at line {line} has no hunks")]
    NoHunks { line: usize },
    #[error("the patch contains no file diffs")]
    Empty,
}

fn strip_prefix_path(raw: &str) -> Option<String> {
    // `--- a/foo/bar.cc\t2024-01-01 ...`: drop an optional timestamp after a tab.
    let raw = raw.split('\t').next().unwrap_or(raw).trim_end();
    if raw == "/dev/null" {
        return None;
    }
    let stripped = raw.strip_prefix("a/").or_else(|| raw.strip_prefix("b/")).unwrap_or(raw);
    Some(stripped.to_owned())
}

fn parse_range(s: &str) -> Option<(u32, u32)> {
    match s.split_once(',') {
        Some((start, len)) => Some((start.parse().ok()?, len.parse().ok()?)),
        None => Some((s.parse().ok()?, 1)),
    }
}

fn parse_hunk_header(line: &str) -> Option<(u32, u32, u32, u32)> {
    let rest = line.strip_prefix("@@ -")?;
    let (ranges, _) = rest.split_once(" @@")?;
    let (old, new) = ranges.split_once(" +")?;
    let (os, ol) = parse_range(old)?;
    let (ns, nl) = parse_range(new)?;
    Some((os, ol, ns, nl))
}

/// Parses every file diff in `text`.
///
/// # Errors
/// Returns the first structural problem found; see [`DiffError`].
pub fn parse(text: &str) -> Result<Vec<FilePatch>, DiffError> {
    let lines: Vec<&str> = text.lines().collect();
    let mut files = Vec::new();
    let mut i = 0;
    while i < lines.len() {
        let is_file_header = lines[i].starts_with("--- ") && lines.get(i + 1).is_some_and(|n| n.starts_with("+++ "));
        if !is_file_header {
            i += 1;
            continue;
        }
        let header_line = i + 1;
        let old_path = strip_prefix_path(&lines[i][4..]);
        let new_path = strip_prefix_path(&lines[i + 1][4..]);
        i += 2;
        let mut hunks = Vec::new();
        while i < lines.len() && lines[i].starts_with("@@") {
            let (hunk, next) = parse_hunk(&lines, i)?;
            hunks.push(hunk);
            i = next;
        }
        if hunks.is_empty() {
            return Err(DiffError::NoHunks { line: header_line });
        }
        files.push(FilePatch { old_path, new_path, hunks });
    }
    if files.is_empty() {
        return Err(DiffError::Empty);
    }
    Ok(files)
}

fn parse_hunk(lines: &[&str], start: usize) -> Result<(Hunk, usize), DiffError> {
    let header = lines[start];
    let (old_start, old_len, new_start, new_len) =
        parse_hunk_header(header).ok_or_else(|| DiffError::BadHeader { line: start + 1, header: header.to_owned() })?;
    let (mut old_left, mut new_left) = (old_len, new_len);
    let mut body = Vec::new();
    let mut i = start + 1;
    while old_left > 0 || new_left > 0 {
        let Some(&line) = lines.get(i) else {
            // Blank trailing context was lost to an editor. GNU patch fills it
            // in, so do the same and record it, so the output does not depend on
            // that leniency. BSD patch on macOS does not do this.
            if old_left == new_left {
                for _ in 0..old_left {
                    body.push(Line::Context(String::new()));
                }
                let padded = old_left;
                return Ok((Hunk { old_start, old_len, new_start, new_len, lines: body, padded }, i));
            }
            return Err(DiffError::Truncated { line: start + 1, old_left, new_left });
        };
        // A file header or `diff --git` line means this hunk was cut short.
        let next_is_plus_header = lines.get(i + 1).is_some_and(|n| n.starts_with("+++ "));
        if (line.starts_with("--- ") && next_is_plus_header) || line.starts_with("diff --git ") {
            return Err(DiffError::Truncated { line: start + 1, old_left, new_left });
        }
        let bad = || DiffError::BadHunkLine { line: i + 1, found: line.to_owned(), old_left, new_left };
        match line.as_bytes().first() {
            // An empty line is a context line whose single space was trimmed by an editor.
            None => {
                if old_left == 0 || new_left == 0 {
                    return Err(bad());
                }
                body.push(Line::Context(String::new()));
                old_left -= 1;
                new_left -= 1;
            }
            Some(b' ') => {
                if old_left == 0 || new_left == 0 {
                    return Err(bad());
                }
                body.push(Line::Context(line[1..].to_owned()));
                old_left -= 1;
                new_left -= 1;
            }
            Some(b'-') => {
                if old_left == 0 {
                    return Err(bad());
                }
                body.push(Line::Removed(line[1..].to_owned()));
                old_left -= 1;
            }
            Some(b'+') => {
                if new_left == 0 {
                    return Err(bad());
                }
                body.push(Line::Added(line[1..].to_owned()));
                new_left -= 1;
            }
            Some(b'\\') => body.push(Line::NoNewline),
            Some(_) => return Err(bad()),
        }
        i += 1;
    }
    // A trailing "\ No newline at end of file" belongs to this hunk.
    while lines.get(i).is_some_and(|l| l.starts_with('\\')) {
        body.push(Line::NoNewline);
        i += 1;
    }
    Ok((Hunk { old_start, old_len, new_start, new_len, lines: body, padded: 0 }, i))
}

/// Errors from [`parse_strict`].
#[derive(Debug, Error, PartialEq, Eq)]
pub enum StrictError {
    #[error(transparent)]
    Diff(#[from] DiffError),
    #[error("line {line}: {found:?} looks like a hunk line but follows a complete hunk; the hunk header undercounts")]
    StrayLine { line: usize, found: String },
}

/// Like [`parse`], and also rejects `+`/`-` lines that directly follow a
/// complete hunk, which means its header undercounts the body. A trailing
/// `-- ` signature (from `git format-patch`) is allowed.
///
/// # Errors
/// See [`StrictError`].
pub fn parse_strict(text: &str) -> Result<Vec<FilePatch>, StrictError> {
    let files = parse(text)?;
    let lines: Vec<&str> = text.lines().collect();
    for (idx, line) in lines.iter().enumerate() {
        if line.starts_with("@@") {
            // Re-walk this hunk to find where it ends.
            if let Ok((_, next)) = parse_hunk(&lines, idx)
                && let Some(after) = lines.get(next)
            {
                let looks_like_body = (after.starts_with('+') && !after.starts_with("+++ "))
                    || (after.starts_with('-') && !after.starts_with("--- ") && *after != "-- " && *after != "--");
                if looks_like_body {
                    return Err(StrictError::StrayLine { line: next + 1, found: (*after).to_owned() });
                }
            }
        }
    }
    Ok(files)
}

/// Errors from [`replace_hunk`].
#[derive(Debug, Error, PartialEq, Eq)]
pub enum ReplaceError {
    #[error("{file} has no hunk #{hunk} in this patch")]
    NotFound { file: String, hunk: usize },
    #[error("{0} has more than one section in this patch; refusing to guess which to change")]
    RepeatedFile(String),
    #[error("{file} hunk #{hunk}: its body is shorter than its header says")]
    Truncated { file: String, hunk: usize },
}

/// Replaces hunk number `hunk` (1-based) of `file` in a patch file's text,
/// keeping every other byte: the message, `diff --git` and `index` lines,
/// other hunks, and the text after `@@ … @@` on the replaced header.
///
/// # Errors
/// See [`ReplaceError`].
pub fn replace_hunk(text: &str, file: &str, hunk: usize, new: &Hunk) -> Result<String, ReplaceError> {
    let lines: Vec<&str> = text.split_inclusive('\n').collect();
    let header_file = |l: &str| -> Option<String> {
        let path = l.trim_end_matches(['\n', '\r']).split('\t').next()?.to_owned();
        path.strip_prefix("b/").or_else(|| path.strip_prefix("a/")).map(str::to_owned)
    };
    let mut current: Option<String> = None;
    let mut seen = 0usize;
    let mut sections = 0usize;
    let mut found = None;
    let mut i = 0;
    while i < lines.len() {
        let l = lines[i];
        if let Some(rest) = l.strip_prefix("+++ ") {
            current = header_file(rest).or_else(|| {
                // A deletion: the path is on the `---` line before.
                i.checked_sub(1).and_then(|j| lines[j].strip_prefix("--- ")).and_then(header_file)
            });
            if current.as_deref() == Some(file) {
                sections += 1;
                seen = 0;
            }
        } else if l.starts_with("@@ ") && current.as_deref() == Some(file) {
            seen += 1;
            if seen == hunk && found.is_none() {
                found = Some(i);
            }
        }
        i += 1;
    }
    if sections > 1 {
        return Err(ReplaceError::RepeatedFile(file.to_owned()));
    }
    let start = found.ok_or_else(|| ReplaceError::NotFound { file: file.to_owned(), hunk })?;
    let truncated = || ReplaceError::Truncated { file: file.to_owned(), hunk };

    // Measure the old hunk from its own header.
    let (old_left, new_left, rest) = hunk_header_counts(lines[start]).ok_or_else(truncated)?;
    let (mut old_left, mut new_left) = (old_left, new_left);
    let mut end = start + 1;
    while old_left > 0 || new_left > 0 {
        let l = lines.get(end).ok_or_else(truncated)?;
        match l.as_bytes().first() {
            // As in `parse`: an empty line is context whose space was trimmed.
            Some(b' ' | b'\n' | b'\r') => {
                (old_left, new_left) =
                    (old_left.checked_sub(1).ok_or_else(truncated)?, new_left.checked_sub(1).ok_or_else(truncated)?)
            }
            Some(b'-') => old_left = old_left.checked_sub(1).ok_or_else(truncated)?,
            Some(b'+') => new_left = new_left.checked_sub(1).ok_or_else(truncated)?,
            Some(b'\\') => {}
            _ => return Err(truncated()),
        }
        end += 1;
    }
    while lines.get(end).is_some_and(|l| l.starts_with('\\')) {
        end += 1;
    }

    let mut rendered = String::new();
    render_hunk(new, &mut rendered);
    let body = rendered.split_once('\n').map_or("", |(_, b)| b);
    let mut out: String = lines[..start].concat();
    out.push_str(&format!("@@ -{},{} +{},{} @@{rest}", new.old_start, new.old_len, new.new_start, new.new_len));
    out.push_str(body);
    out.push_str(&lines[end..].concat());
    Ok(out)
}

/// `@@ -a[,b] +c[,d] @@rest` → `(b, d, rest)`, where `rest` keeps its newline.
fn hunk_header_counts(line: &str) -> Option<(u32, u32, &str)> {
    let inner = line.strip_prefix("@@ -")?;
    let (ranges, rest) = inner.split_once(" @@")?;
    let (old, new) = ranges.split_once(" +")?;
    let len = |r: &str| r.split_once(',').map_or(Some(1), |(_, n)| n.parse().ok());
    Some((len(old)?, len(new)?, rest))
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = "\
Licence text that is not part of the diff.
---
diff --git a/url/url_features.cc b/url/url_features.cc
index 1..2 100644
--- a/url/url_features.cc
+++ b/url/url_features.cc
@@ -10,3 +10,5 @@ namespace url {
 BASE_FEATURE(kA, base::FEATURE_ENABLED_BY_DEFAULT);
+BASE_FEATURE(kShowPunycodeDomains, base::FEATURE_DISABLED_BY_DEFAULT);
+

-// old
+// new
--- /dev/null
+++ b/new/file.h
@@ -0,0 +1 @@
+#pragma once
\\ No newline at end of file
--
2.43.0
";

    #[test]
    fn parses_files_hunks_and_paths() {
        let files = parse(SAMPLE).unwrap();
        assert_eq!(files.len(), 2);
        assert_eq!(files[0].path(), "url/url_features.cc");
        assert_eq!(files[1].old_path, None);
        assert_eq!(files[1].path(), "new/file.h");
        let h = &files[0].hunks[0];
        assert_eq!((h.old_start, h.old_len, h.new_start, h.new_len), (10, 3, 10, 5));
        assert_eq!(h.before().len(), 3);
        assert_eq!(h.after().len(), 5);
        assert_eq!(h.after()[1], "BASE_FEATURE(kShowPunycodeDomains, base::FEATURE_DISABLED_BY_DEFAULT);");
    }

    #[test]
    fn a_hunk_short_by_context_at_end_of_file_is_padded() {
        // Shape of trivalent/branding/trivalent-data-dir.patch.
        let text = "--- a/x\n+++ b/x\n@@ -1,3 +1,3 @@\n a\n-b\n+c\n";
        let files = parse(text).unwrap();
        assert_eq!(files[0].hunks[0].padded, 1);
        assert_eq!(files[0].hunks[0].before(), vec!["a", "b", ""]);
    }

    #[test]
    fn a_hunk_short_by_added_or_removed_lines_is_rejected() {
        assert!(matches!(
            parse("--- a/x\n+++ b/x\n@@ -1,1 +1,3 @@\n a\n+b\n"),
            Err(DiffError::Truncated { old_left: 0, new_left: 1, .. })
        ));
    }

    #[test]
    fn a_hunk_short_in_the_middle_of_a_file_is_rejected() {
        let text = "--- a/x\n+++ b/x\n@@ -1,3 +1,3 @@\n a\n b\n--- a/y\n+++ b/y\n@@ -1 +1 @@\n-q\n+r\n";
        assert!(matches!(parse(text), Err(DiffError::Truncated { old_left: 1, new_left: 1, .. })));
        let git = "--- a/x\n+++ b/x\n@@ -1,3 +1,3 @@\n a\n b\ndiff --git a/y b/y\n";
        assert!(matches!(parse(git), Err(DiffError::Truncated { .. })));
    }

    #[test]
    fn no_newline_markers_survive_rendering() {
        let text = "--- a/x\n+++ b/x\n@@ -1 +1 @@\n-a\n\\ No newline at end of file\n+a\n";
        let files = parse(text).unwrap();
        assert_eq!(files[0].hunks[0].lines, vec![Line::Removed("a".into()), Line::NoNewline, Line::Added("a".into())]);
        let rendered = render(&files);
        assert!(rendered.ends_with("-a\n\\ No newline at end of file\n+a\n"), "{rendered}");
        assert_eq!(parse(&rendered).unwrap(), files);
    }

    #[test]
    fn render_round_trips_and_drops_free_text() {
        let files = parse(SAMPLE).unwrap();
        let rendered = render(&files);
        assert!(!rendered.contains("Licence"));
        assert_eq!(parse(&rendered).unwrap(), files);
    }

    #[test]
    fn a_hunk_longer_than_its_header_is_rejected() {
        // Two added lines where the header promises one: the second `+` line
        // would otherwise be silently treated as the start of free text.
        let text = "--- a/x\n+++ b/x\n@@ -1,1 +1,2 @@\n a\n+b\n+c\n";
        let files = parse(text).unwrap();
        // The parser stops at the header's count; the stray `+c` is outside any
        // hunk. That leftover is caught by `parse_strict`.
        assert_eq!(files[0].hunks[0].lines.len(), 2);
        assert!(matches!(parse_strict(text), Err(StrictError::StrayLine { .. })));
    }

    #[test]
    fn garbage_inside_a_hunk_is_rejected() {
        let text = "--- a/x\n+++ b/x\n@@ -1,2 +1,2 @@\n a\n?b\n";
        assert!(matches!(parse(text), Err(DiffError::BadHunkLine { .. })));
    }

    #[test]
    fn a_file_header_without_hunks_is_rejected() {
        assert!(matches!(parse("--- a/x\n+++ b/x\nnot a hunk\n"), Err(DiffError::NoHunks { .. })));
    }

    #[test]
    fn text_without_diffs_is_rejected() {
        assert_eq!(parse("just prose\n"), Err(DiffError::Empty));
    }
    const TWO_FILES: &str = "Copyright text\n---\ndiff --git a/a.cc b/a.cc\nindex 1..2 100644\n--- a/a.cc\n+++ b/a.cc\n@@ -1,3 +1,3 @@ int main() {\n x\n-y\n+Y\n z\n@@ -10,3 +10,3 @@ void f() {\n p\n-q\n+Q\n r\ndiff --git a/b.cc b/b.cc\n--- a/b.cc\n+++ b/b.cc\n@@ -1 +1 @@\n-k\n+K\n";

    #[test]
    fn replacing_a_hunk_keeps_every_other_byte() {
        let files = parse(TWO_FILES).unwrap();
        let mut new = files[0].hunks[1].clone();
        new.lines[0] = Line::Context("p2".into());
        (new.old_start, new.new_start) = (12, 12);
        let out = replace_hunk(TWO_FILES, "a.cc", 2, &new).unwrap();
        assert_eq!(out, TWO_FILES.replace("@@ -10,3 +10,3 @@ void f() {\n p\n", "@@ -12,3 +12,3 @@ void f() {\n p2\n"));
        assert_eq!(parse(&out).unwrap()[0].hunks[1], new);
        // A one-line header without counts is measured right.
        let mut k = files[1].hunks[0].clone();
        k.lines = vec![Line::Context("j".into()), Line::Removed("k".into()), Line::Added("K".into())];
        (k.old_len, k.new_len) = (2, 2);
        let out = replace_hunk(TWO_FILES, "b.cc", 1, &k).unwrap();
        assert!(out.ends_with("+++ b/b.cc\n@@ -1,2 +1,2 @@\n j\n-k\n+K\n"), "{out}");
    }

    #[test]
    fn a_hunk_with_trimmed_blank_context_lines_is_measured_right() {
        let text = "--- a/f\n+++ b/f\n@@ -1,3 +1,4 @@\n\n a\n+b\n\n--- a/g\n+++ b/g\n@@ -1 +1 @@\n-x\n+y\n";
        let mut h = parse(text).unwrap()[0].hunks[0].clone();
        h.old_start = 2;
        h.new_start = 2;
        let out = replace_hunk(text, "f", 1, &h).unwrap();
        assert_eq!(out, text.replace("@@ -1,3 +1,4 @@\n\n a\n+b\n\n", "@@ -2,3 +2,4 @@\n \n a\n+b\n \n"));
    }

    #[test]
    fn replacing_refuses_what_it_cannot_find_or_tell_apart() {
        let h = parse(TWO_FILES).unwrap()[0].hunks[0].clone();
        assert_eq!(
            replace_hunk(TWO_FILES, "a.cc", 3, &h),
            Err(ReplaceError::NotFound { file: "a.cc".into(), hunk: 3 })
        );
        let twice = format!("{TWO_FILES}--- a/a.cc\n+++ b/a.cc\n@@ -20 +20 @@\n-s\n+S\n");
        assert_eq!(replace_hunk(&twice, "a.cc", 1, &h), Err(ReplaceError::RepeatedFile("a.cc".into())));
    }
}
