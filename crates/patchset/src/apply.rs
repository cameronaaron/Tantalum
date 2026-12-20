//! Applies parsed hunks to text, refusing any placement that is not certain.
//!
//! GNU and BSD `patch` place a hunk at the match nearest its header line, and
//! with fuzz they drop context lines until something matches. Neither checks
//! uniqueness, so a repeated match silently takes the nearer copy.
//!
//! This applier keeps the same search and adds one rule: what is left of a
//! hunk must occur exactly once after the previous hunk. Fuzz is capped at the
//! caller's limit and every use is reported, so a stale patch shows up.

use thiserror::Error;

use crate::diff::{Hunk, Line};

/// How one hunk was placed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Placement {
    /// Index of the hunk in its file patch.
    pub hunk: usize,
    /// 1-based line in the input where the hunk's old text starts.
    pub line: usize,
    /// How far that is from where the header said, after earlier hunks.
    pub offset: i64,
    /// Context lines dropped from each end to find the match (0 = exact).
    pub fuzz: u8,
    /// For a hunk that needed fuzz: the same hunk with its context taken
    /// from the file and its header corrected, which applies with no fuzz
    /// and gives the same result. `None` for an exact hunk.
    pub exact: Option<Hunk>,
}

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum HunkError {
    #[error("hunk #{hunk} (@@ -{old_start}): its text is not in the file, even with fuzz {max_fuzz}")]
    NoMatch { hunk: usize, old_start: u32, max_fuzz: u8 },
    #[error("hunk #{hunk} (@@ -{old_start}): with fuzz {fuzz} its text occurs at lines {lines:?}; refusing to guess")]
    Ambiguous { hunk: usize, old_start: u32, fuzz: u8, lines: Vec<usize> },
}

/// Text split into lines, remembering whether the last one ends in `\n`.
struct Lines {
    lines: Vec<String>,
    final_newline: bool,
}

impl Lines {
    fn split(text: &str) -> Self {
        if text.is_empty() {
            return Self { lines: Vec::new(), final_newline: true };
        }
        let final_newline = text.ends_with('\n');
        let body = text.strip_suffix('\n').unwrap_or(text);
        Self { lines: body.split('\n').map(str::to_owned).collect(), final_newline }
    }

    fn join(&self) -> String {
        let mut out = self.lines.join("\n");
        if self.final_newline && !self.lines.is_empty() {
            out.push('\n');
        }
        out
    }
}

/// Context lines at the start and at the end of a hunk, before the first and
/// after the last change. Only these may be dropped as fuzz.
fn context_ends(h: &Hunk) -> (usize, usize) {
    let real: Vec<&Line> = h.lines.iter().filter(|l| !matches!(l, Line::NoNewline)).collect();
    let leading = real.iter().take_while(|l| matches!(l, Line::Context(_))).count();
    if leading == real.len() {
        return (leading, 0);
    }
    let trailing = real.iter().rev().take_while(|l| matches!(l, Line::Context(_))).count();
    (leading, trailing)
}

/// Whether the new side of the hunk ends without a newline at end of file.
fn new_side_lacks_final_newline(h: &Hunk) -> bool {
    let mut last_new_marked = false;
    let mut prev: Option<&Line> = None;
    for l in &h.lines {
        match l {
            Line::NoNewline => {
                if matches!(prev, Some(Line::Context(_) | Line::Added(_))) {
                    last_new_marked = true;
                }
            }
            Line::Context(_) | Line::Added(_) => last_new_marked = false,
            Line::Removed(_) => {}
        }
        prev = Some(l);
    }
    last_new_marked
}

fn positions(haystack: &[String], from: usize, needle: &[&str]) -> Vec<usize> {
    if needle.is_empty() || haystack.len() < needle.len() {
        return Vec::new();
    }
    (from..=haystack.len() - needle.len())
        .filter(|&i| haystack[i..i + needle.len()].iter().zip(needle).all(|(a, b)| a == b))
        .collect()
}

/// Applies `hunks` to `text` in order.
///
/// # Errors
/// A hunk whose text is not found with at most `max_fuzz` context lines
/// dropped from each end, or is found in more than one place.
pub fn apply(text: &str, hunks: &[Hunk], max_fuzz: u8) -> Result<(String, Vec<Placement>), HunkError> {
    let mut file = Lines::split(text);
    let mut placements = Vec::with_capacity(hunks.len());
    // Lines before `from` in the current text are done; later hunks must
    // land after them, as in the patch.
    let mut from = 0usize;
    // New text length minus old, from the hunks applied so far.
    let mut delta: i64 = 0;

    for (index, h) in hunks.iter().enumerate() {
        let hunk = index + 1;
        let before = h.before();
        let after = h.after();
        let (leading, trailing) = context_ends(h);
        // Where the header puts the old text, 0-based, in the current file.
        let header_start = i64::from(h.old_start.saturating_sub(1)) + delta;

        let mut placed = None;
        for fuzz in 0..=max_fuzz {
            let top = leading.min(usize::from(fuzz));
            let bottom = trailing.min(usize::from(fuzz));
            if top + bottom > before.len() || (fuzz > 0 && top == 0 && bottom == 0) {
                continue;
            }
            let needle = &before[top..before.len() - bottom];
            let replacement = &after[top..after.len() - bottom];
            let start = if needle.is_empty() {
                // Pure insertion (old_len 0 means "after line old_start").
                let at = i64::from(h.old_start) + delta;
                if h.old_len != 0 || at < 0 || usize::try_from(at).is_ok_and(|a| a > file.lines.len()) {
                    continue;
                }
                usize::try_from(at).unwrap_or(0)
            } else {
                let found = positions(&file.lines, from, needle);
                match found.as_slice() {
                    [] => continue,
                    [one] => *one,
                    many => {
                        return Err(HunkError::Ambiguous {
                            hunk,
                            old_start: h.old_start,
                            fuzz,
                            lines: many.iter().map(|i| i + 1).collect(),
                        });
                    }
                }
            };
            placed = Some((
                start,
                needle.len(),
                replacement.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>(),
                fuzz,
                top,
                bottom,
            ));
            break;
        }
        let Some((start, old_n, new_lines, fuzz, top, bottom)) = placed else {
            return Err(HunkError::NoMatch { hunk, old_start: h.old_start, max_fuzz });
        };
        let exact =
            (fuzz > 0).then(|| exact_hunk(h, &file, Span { floor: from, start, len: old_n }, (top, bottom), delta));

        let reaches_end = start + old_n == file.lines.len();
        let new_n = new_lines.len();
        file.lines.splice(start..start + old_n, new_lines);
        if reaches_end && trailing_kept(h, fuzz) {
            file.final_newline = !new_side_lacks_final_newline(h);
        }
        let start_i = i64::try_from(start).unwrap_or(i64::MAX);
        let top_i = i64::try_from(top).unwrap_or(0);
        placements.push(Placement {
            hunk,
            line: start + 1 - top.min(start),
            offset: start_i - top_i - header_start,
            fuzz,
            exact,
        });
        from = start + new_n;
        delta += i64::try_from(new_n).unwrap_or(0) - i64::try_from(old_n).unwrap_or(0);
    }
    Ok((file.join(), placements))
}

/// Where a hunk's remaining text matched in the current file.
struct Span {
    /// First line a hunk may use (the end of the previous hunk).
    floor: usize,
    start: usize,
    len: usize,
}

/// Rebuilds a fuzzed hunk with the context the file really has. The dropped
/// `top` and `bottom` context lines are replaced by the file's own lines, and
/// the header is renumbered.
fn exact_hunk(h: &Hunk, file: &Lines, at: Span, (top, bottom): (usize, usize), delta: i64) -> Hunk {
    let end = at.start + at.len;
    let head_n = top.min(at.start - at.floor);
    let tail_n = bottom.min(file.lines.len() - end);
    let mut body: Vec<Line> = h.lines[top..].to_vec();
    if bottom > 0 {
        // A marker after the dropped lines described them, not the file.
        while matches!(body.last(), Some(Line::NoNewline)) {
            body.pop();
        }
        body.truncate(body.len() - bottom);
    }
    let mut lines: Vec<Line> = file.lines[at.start - head_n..at.start].iter().cloned().map(Line::Context).collect();
    lines.extend(body);
    lines.extend(file.lines[end..end + tail_n].iter().cloned().map(Line::Context));
    if bottom > 0 && end + tail_n == file.lines.len() && !file.final_newline {
        lines.push(Line::NoNewline);
    }
    let count = |f: fn(&Line) -> bool| u32::try_from(lines.iter().filter(|l| f(l)).count()).unwrap_or(u32::MAX);
    let old_len = count(|l| matches!(l, Line::Context(_) | Line::Removed(_)));
    let new_len = count(|l| matches!(l, Line::Context(_) | Line::Added(_)));
    let new_start = u32::try_from(at.start - head_n + 1).unwrap_or(u32::MAX);
    let old_start = u32::try_from(i64::from(new_start) - delta).unwrap_or(0);
    Hunk { old_start, old_len, new_start, new_len, lines, padded: 0 }
}

/// A hunk only decides the file's final newline if its last line was
/// matched, i.e. no trailing context was dropped as fuzz.
fn trailing_kept(h: &Hunk, fuzz: u8) -> bool {
    context_ends(h).1.min(usize::from(fuzz)) == 0
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;
    use crate::diff::parse;

    fn hunks(diff: &str) -> Vec<Hunk> {
        parse(diff).unwrap().remove(0).hunks
    }

    fn numbered(n: usize) -> String {
        (1..=n).map(|i| format!("line {i}\n")).collect()
    }

    const CHANGE_13: &str = "--- a/f\n+++ b/f\n@@ -10,7 +10,7 @@\n line 10\n line 11\n line 12\n-line 13\n+LINE 13\n line 14\n line 15\n line 16\n";

    #[test]
    fn an_exact_hunk_applies_where_its_header_says() {
        let (out, p) = apply(&numbered(20), &hunks(CHANGE_13), 0).unwrap();
        assert!(out.contains("line 12\nLINE 13\nline 14\n"));
        assert_eq!(p, vec![Placement { hunk: 1, line: 10, offset: 0, fuzz: 0, exact: None }]);
    }

    #[test]
    fn a_shifted_file_is_found_at_an_offset() {
        let text = format!("x\nx\nx\n{}", numbered(20));
        let (out, p) = apply(&text, &hunks(CHANGE_13), 0).unwrap();
        assert!(out.contains("LINE 13"));
        assert_eq!((p[0].line, p[0].offset, p[0].fuzz), (13, 3, 0));
    }

    #[test]
    fn stale_context_needs_fuzz_and_says_so() {
        let text = numbered(20).replace("line 10\n", "renamed upstream\n");
        assert!(matches!(apply(&text, &hunks(CHANGE_13), 0), Err(HunkError::NoMatch { .. })));
        let (out, p) = apply(&text, &hunks(CHANGE_13), 2).unwrap();
        assert!(out.contains("renamed upstream\nline 11\nline 12\nLINE 13\n"));
        assert_eq!((p[0].line, p[0].offset, p[0].fuzz), (10, 0, 1));
    }

    /// The refreshed hunk applies with no fuzz and gives the same text.
    fn assert_refresh_is_exact(text: &str, diff: &str) {
        let hs = hunks(diff);
        let (fuzzed_out, placed) = apply(text, &hs, 2).unwrap();
        assert!(placed.iter().any(|p| p.fuzz > 0), "test needs a fuzzed hunk");
        let refreshed: Vec<Hunk> =
            hs.iter().zip(&placed).map(|(h, p)| p.exact.clone().unwrap_or_else(|| h.clone())).collect();
        let (exact_out, again) = apply(text, &refreshed, 0).unwrap();
        assert_eq!(exact_out, fuzzed_out);
        for (before, after) in placed.iter().zip(&again) {
            assert_eq!(after.fuzz, 0);
            // A refreshed hunk's header is right too, not just its context.
            if before.exact.is_some() {
                assert_eq!(after.offset, 0, "{after:?}");
            }
        }
    }

    #[test]
    fn a_fuzzed_hunk_is_refreshed_to_exact_context() {
        let text = numbered(20).replace("line 10\n", "renamed upstream\n");
        let (_, p) = apply(&text, &hunks(CHANGE_13), 2).unwrap();
        let exact = p[0].exact.as_ref().unwrap();
        assert_eq!(exact.before()[0], "renamed upstream");
        assert_eq!((exact.old_start, exact.old_len, exact.new_start, exact.new_len), (10, 7, 10, 7));
        assert_refresh_is_exact(&text, CHANGE_13);
    }

    #[test]
    fn refreshing_handles_shifts_earlier_hunks_and_both_ends() {
        // Shifted by 3, first and last context line stale, after a hunk that adds two lines.
        let diff = "--- a/f\n+++ b/f\n@@ -2,1 +2,3 @@\n line 2\n+a\n+b\n\
                    @@ -10,7 +12,7 @@\n line 10\n line 11\n line 12\n-line 13\n+LINE 13\n line 14\n line 15\n line 16\n";
        let text = format!("x\nx\nx\n{}", numbered(20)).replace("line 10\n", "ten\n").replace("line 16\n", "sixteen\n");
        assert_refresh_is_exact(&text, diff);
    }

    #[test]
    fn refreshing_at_the_end_of_a_file_without_a_final_newline() {
        let diff = "--- a/f\n+++ b/f\n@@ -1,4 +1,4 @@\n a\n-b\n+B\n c\n d\n\\ No newline at end of file\n";
        assert_refresh_is_exact("a\nb\nc\nD", diff);
        assert_refresh_is_exact("a\nb\nc\nD\n", diff);
    }

    #[test]
    fn a_hunk_whose_text_occurs_twice_is_refused() {
        // The block line 10..16 appears twice; `patch` would take the nearer.
        let block: String = (10..=16).map(|i| format!("line {i}\n")).collect();
        let text = format!("{}{block}gap\n{block}", numbered(9));
        let err = apply(&text, &hunks(CHANGE_13), 0).unwrap_err();
        assert_eq!(err, HunkError::Ambiguous { hunk: 1, old_start: 10, fuzz: 0, lines: vec![10, 18] });
    }

    #[test]
    fn fuzz_that_makes_a_match_ambiguous_is_refused() {
        // Exact text is gone; dropping one context line at each end leaves
        // "line 11..15", which occurs twice.
        let block: String = (11..=15).map(|i| format!("line {i}\n")).collect();
        let text = format!("a\n{block}b\nc\n{block}d\n");
        let err = apply(&text, &hunks(CHANGE_13), 2).unwrap_err();
        assert!(matches!(err, HunkError::Ambiguous { fuzz: 1, .. }), "{err:?}");
    }

    #[test]
    fn a_later_hunk_cannot_land_before_an_earlier_one() {
        let diff = "--- a/f\n+++ b/f\n@@ -2,1 +2,1 @@\n-line 2\n+TWO\n@@ -1,1 +1,1 @@\n-line 1\n+ONE\n";
        assert!(matches!(apply(&numbered(5), &hunks(diff), 2), Err(HunkError::NoMatch { hunk: 2, .. })));
    }

    #[test]
    fn several_hunks_track_the_shift_from_earlier_ones() {
        let diff = "--- a/f\n+++ b/f\n@@ -2,1 +2,3 @@\n line 2\n+a\n+b\n@@ -8,1 +10,1 @@\n-line 8\n+EIGHT\n";
        let (out, p) = apply(&numbered(10), &hunks(diff), 0).unwrap();
        assert!(out.starts_with("line 1\nline 2\na\nb\nline 3\n"));
        assert!(out.contains("line 7\nEIGHT\nline 9\n"));
        assert_eq!(p.iter().map(|p| p.offset).collect::<Vec<_>>(), vec![0, 0]);
    }

    #[test]
    fn a_new_file_is_created_from_nothing() {
        let diff = "--- /dev/null\n+++ b/f\n@@ -0,0 +1,2 @@\n+one\n+two\n";
        assert_eq!(apply("", &hunks(diff), 0).unwrap().0, "one\ntwo\n");
    }

    #[test]
    fn missing_final_newlines_are_kept_and_changed_as_the_patch_says() {
        // Context without a newline stays without one.
        let keep = "--- a/f\n+++ b/f\n@@ -1,2 +1,3 @@\n a\n+x\n b\n\\ No newline at end of file\n";
        assert_eq!(apply("a\nb", &hunks(keep), 0).unwrap().0, "a\nx\nb");
        // A removed last line without one, replaced by lines that end in one.
        let add = "--- a/f\n+++ b/f\n@@ -1,2 +1,3 @@\n a\n-}\n\\ No newline at end of file\n+},\n+}\n";
        assert_eq!(apply("a\n}", &hunks(add), 0).unwrap().0, "a\n},\n}\n");
    }

    #[test]
    fn crlf_and_trailing_spaces_must_match_exactly() {
        let spaced = numbered(20).replace("line 13\n", "line 13 \n");
        assert!(apply(&spaced, &hunks(CHANGE_13), 2).is_err());
        let crlf = numbered(20).replace('\n', "\r\n");
        assert!(apply(&crlf, &hunks(CHANGE_13), 2).is_err());
    }
}
