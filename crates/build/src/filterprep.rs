//! Prepares a filter list for Chromium's `ruleset_converter`.
//!
//! The converter treats every `!` line as a comment, so `!#include` and
//! `!#if` do nothing there. [`prepare`] inlines includes (one level, same
//! origin) and keeps an `!#if` block only when it holds for Chromium. The
//! output starts with a notice saying what was changed.

use sha2::{Digest, Sha256};
use std::fmt::Write as _;

/// Called with each active `!#include` path; returns the resolved text.
type OnInclude<'a> = &'a mut dyn FnMut(&str) -> Result<String, PrepError>;

/// Tokens that hold for Chromium's subresource filter.
pub const CHROMIUM_TOKENS: &[&str] = &["env_chromium"];

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum PrepError {
    #[error("line {0}: {1}")]
    Directive(usize, String),
    #[error("!#include {0}: {1}")]
    Include(String, String),
}

/// One included file, as fetched.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Included {
    pub url: String,
    pub sha256: String,
}

/// A prepared list and what went into it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Prepared {
    pub text: String,
    pub includes: Vec<Included>,
    /// Lines dropped because their `!#if` block does not hold for Chromium.
    pub dropped: usize,
}

/// Whether an `!#if` condition holds: tokens, `!`, `&&`, `||` and
/// parentheses. A small parser over that grammar; nothing is executed.
///
/// # Errors
/// When the condition is malformed.
pub fn condition_holds(expr: &str, truthy: &dyn Fn(&str) -> bool) -> Result<bool, String> {
    let tokens = lex(expr)?;
    let mut p = Parser { tokens: &tokens, at: 0, truthy };
    let v = p.or()?;
    if p.at != tokens.len() {
        return Err(format!("unexpected {:?} in {expr:?}", tokens[p.at]));
    }
    Ok(v)
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Tok {
    Name(String),
    Not,
    And,
    Or,
    Open,
    Close,
}

fn lex(expr: &str) -> Result<Vec<Tok>, String> {
    let mut out = Vec::new();
    let mut chars = expr.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            ' ' | '\t' => {}
            '!' => out.push(Tok::Not),
            '(' => out.push(Tok::Open),
            ')' => out.push(Tok::Close),
            '&' | '|' => {
                if chars.next() != Some(c) {
                    return Err(format!("single {c:?} in {expr:?}"));
                }
                out.push(if c == '&' { Tok::And } else { Tok::Or });
            }
            c if c.is_ascii_alphanumeric() || c == '_' => {
                let mut name = String::from(c);
                while let Some(&n) = chars.peek().filter(|n| n.is_ascii_alphanumeric() || **n == '_') {
                    name.push(n);
                    chars.next();
                }
                out.push(Tok::Name(name));
            }
            c => return Err(format!("unexpected {c:?} in {expr:?}")),
        }
    }
    if out.is_empty() {
        return Err("empty condition".into());
    }
    Ok(out)
}

struct Parser<'a> {
    tokens: &'a [Tok],
    at: usize,
    truthy: &'a dyn Fn(&str) -> bool,
}

impl Parser<'_> {
    fn eat(&mut self, t: &Tok) -> bool {
        let hit = self.tokens.get(self.at) == Some(t);
        self.at += usize::from(hit);
        hit
    }

    fn or(&mut self) -> Result<bool, String> {
        let mut v = self.and()?;
        while self.eat(&Tok::Or) {
            let r = self.and()?;
            v = v || r;
        }
        Ok(v)
    }

    fn and(&mut self) -> Result<bool, String> {
        let mut v = self.unary()?;
        while self.eat(&Tok::And) {
            let r = self.unary()?;
            v = v && r;
        }
        Ok(v)
    }

    fn unary(&mut self) -> Result<bool, String> {
        if self.eat(&Tok::Not) {
            return self.unary().map(|v| !v);
        }
        if self.eat(&Tok::Open) {
            let v = self.or()?;
            if !self.eat(&Tok::Close) {
                return Err("unclosed '('".into());
            }
            return Ok(v);
        }
        match self.tokens.get(self.at) {
            Some(Tok::Name(n)) => {
                self.at += 1;
                Ok((self.truthy)(n))
            }
            other => Err(format!("expected a token, found {other:?}")),
        }
    }
}

/// The URL `!#include path` names in the list at `base`, or why it is
/// refused: it must stay in the list's directory (no `..`, no scheme, no
/// absolute path, no query), as uBlock Origin requires.
///
/// # Errors
/// When `path` would leave the list's directory.
pub fn include_url(base: &str, path: &str) -> Result<String, String> {
    let ok_char = |c: char| c.is_ascii_alphanumeric() || "-_.%/".contains(c);
    if path.is_empty()
        || path.starts_with('/')
        || path.contains("//")
        || !path.chars().all(ok_char)
        || path.split('/').any(|seg| seg.is_empty() || seg == "." || seg == "..")
    {
        return Err(format!("{path:?} is not a file in the list's directory"));
    }
    let base = base.split(['?', '#']).next().unwrap_or(base);
    let rest = base.strip_prefix("https://").ok_or_else(|| format!("{base} is not an https URL"))?;
    let host_end = rest.find('/').ok_or_else(|| format!("{base} has no path"))?;
    let dir_end = rest.rfind('/').filter(|&i| i >= host_end).unwrap_or(host_end);
    Ok(format!("https://{}{path}", &rest[..=dir_end]))
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().fold(String::new(), |mut s, b| {
        let _ = write!(s, "{b:02x}");
        s
    })
}

/// The SHA-256 of `bytes`, in hex.
pub fn sha256(bytes: &[u8]) -> String {
    hex(&Sha256::digest(bytes))
}

/// Calendar date (UTC) of a Unix time, as `YYYY-MM-DD`.
pub fn utc_date(unix_secs: u64) -> String {
    // Howard Hinnant's civil_from_days.
    let z = i64::try_from(unix_secs / 86_400).unwrap_or(i64::MAX / 2) + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!("{y:04}-{m:02}-{d:02}")
}

/// One level of a list: its lines with `!#if` blocks resolved.
/// `on_include` gets each active `!#include` path; `None` means includes
/// are not allowed here (an included file), so they are refused.
fn resolve(
    text: &str,
    truthy: &dyn Fn(&str) -> bool,
    mut on_include: Option<OnInclude<'_>>,
    out: &mut String,
    dropped: &mut usize,
) -> Result<(), PrepError> {
    // Each open `!#if`: (whether the enclosing blocks are active, this
    // block's condition, whether `!#else` was seen).
    let mut stack: Vec<(bool, bool, bool)> = Vec::new();
    let active = |stack: &[(bool, bool, bool)]| stack.last().is_none_or(|&(outer, cond, els)| outer && (cond != els));
    for (n, line) in text.lines().enumerate() {
        let n = n + 1;
        let trimmed = line.trim();
        if let Some(cond) = trimmed.strip_prefix("!#if ") {
            let outer = active(&stack);
            let v = condition_holds(cond, truthy).map_err(|e| PrepError::Directive(n, e))?;
            stack.push((outer, v, false));
            continue;
        }
        if trimmed == "!#else" {
            match stack.last_mut() {
                Some(top) if !top.2 => top.2 = true,
                _ => return Err(PrepError::Directive(n, "!#else without !#if".into())),
            }
            continue;
        }
        if trimmed == "!#endif" {
            stack.pop().ok_or_else(|| PrepError::Directive(n, "!#endif without !#if".into()))?;
            continue;
        }
        if !active(&stack) {
            *dropped += 1;
            continue;
        }
        if let Some(path) = trimmed.strip_prefix("!#include ") {
            let Some(include) = on_include.as_deref_mut() else {
                return Err(PrepError::Directive(n, "an included file may not include another".into()));
            };
            let body = include(path.trim())?;
            out.push_str(&body);
            if !body.ends_with('\n') {
                out.push('\n');
            }
            continue;
        }
        out.push_str(line);
        out.push('\n');
    }
    if !stack.is_empty() {
        return Err(PrepError::Directive(text.lines().count(), "!#if without !#endif".into()));
    }
    Ok(())
}

/// Prepares the list `text`, downloaded from `url`, for the converter.
/// `fetch` downloads an include's URL.
///
/// # Errors
/// A malformed directive, an include outside the list's directory, a failed
/// download, or an include in an included file.
pub fn prepare(
    text: &str,
    url: &str,
    unix_secs: u64,
    fetch: &mut dyn FnMut(&str) -> Result<Vec<u8>, String>,
) -> Result<Prepared, PrepError> {
    let truthy = |t: &str| CHROMIUM_TOKENS.contains(&t);
    let mut includes = Vec::new();
    let mut inner_total = 0;
    let mut outer_dropped = 0;
    let mut body = String::new();
    {
        let mut on_include = |path: &str| -> Result<String, PrepError> {
            let inc = include_url(url, path).map_err(|e| PrepError::Include(path.into(), e))?;
            let bytes = fetch(&inc).map_err(|e| PrepError::Include(path.into(), e))?;
            includes.push(Included { url: inc.clone(), sha256: sha256(&bytes) });
            let mut inner = String::new();
            let mut inner_dropped = 0;
            resolve(&String::from_utf8_lossy(&bytes), &truthy, None, &mut inner, &mut inner_dropped)
                .map_err(|e| PrepError::Include(path.into(), e.to_string()))?;
            inner_total += inner_dropped;
            Ok(inner)
        };
        resolve(text, &truthy, Some(&mut on_include), &mut body, &mut outer_dropped)?;
    }
    let dropped = outer_dropped + inner_total;
    let mut head = String::new();
    let _ = writeln!(head, "! Prepared for Tantalum's subresource filter on {}, from", utc_date(unix_secs));
    let _ = writeln!(head, "! {url} (SHA-256 {})", sha256(text.as_bytes()));
    for i in &includes {
        let _ = writeln!(head, "! with !#include {} (SHA-256 {}) inlined,", i.url, i.sha256);
    }
    let _ = writeln!(head, "! keeping only the !#if blocks that hold for Chromium ({dropped} lines dropped).");
    let _ = writeln!(head, "! The list's own header follows, unchanged.");
    Ok(Prepared { text: head + &body, includes, dropped })
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]
    use super::*;

    fn chromium(t: &str) -> bool {
        CHROMIUM_TOKENS.contains(&t)
    }

    #[test]
    fn conditions_hold_only_for_chromium() {
        assert!(condition_holds("env_chromium", &chromium).unwrap());
        assert!(condition_holds("!ext_ublock", &chromium).unwrap());
        assert!(!condition_holds("adguard", &chromium).unwrap());
        assert!(!condition_holds("env_firefox || env_safari", &chromium).unwrap());
        assert!(condition_holds("(adguard && adguard_app_ios) || !adguard", &chromium).unwrap());
        assert!(!condition_holds("env_chromium && !(env_mobile || !cap_html_filtering)", &chromium).unwrap());
        assert!(!condition_holds("unknown_token", &chromium).unwrap());
        assert!(condition_holds("!!env_chromium", &chromium).unwrap());
    }

    #[test]
    fn malformed_conditions_are_errors() {
        for bad in ["", "a &", "a & b", "(a", "a)", "a b", "a || ", "a.b"] {
            assert!(condition_holds(bad, &chromium).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn blocks_for_other_platforms_are_dropped_and_ours_kept() {
        let list = "! Title: t\nall.example\n!#if adguard\nadguard.example\n!#else\nnot-adguard.example\n!#endif\n\
                    !#if env_chromium\n!#if env_mobile\nmobile.example\n!#endif\nchromium.example\n!#endif\n";
        let p = prepare(list, "https://lists.example/f/list.txt", 0, &mut |_| unreachable!()).unwrap();
        let rules: Vec<&str> = p.text.lines().filter(|l| !l.starts_with('!')).collect();
        assert_eq!(rules, ["all.example", "not-adguard.example", "chromium.example"]);
        assert_eq!(p.dropped, 2);
        assert!(p.text.contains("! Title: t"), "the list's own header is kept");
    }

    #[test]
    fn includes_are_inlined_from_the_same_directory() {
        let list = "! Title: t\nmain.example\n!#include sub/a%20b.txt\n!#if adguard\n!#include skipped.txt\n!#endif\n";
        let mut asked = Vec::new();
        let p = prepare(list, "https://lists.example/f/list.txt?v=1", 0, &mut |u| {
            asked.push(u.to_owned());
            Ok(b"! inner\nincluded.example\n!#if env_firefox\nfirefox.example\n!#endif".to_vec())
        })
        .unwrap();
        assert_eq!(asked, ["https://lists.example/f/sub/a%20b.txt"], "skipped include not fetched");
        let rules: Vec<&str> = p.text.lines().filter(|l| !l.starts_with('!')).collect();
        assert_eq!(rules, ["main.example", "included.example"]);
        assert_eq!(p.includes.len(), 1);
        assert!(p.text.contains(&p.includes[0].sha256));
        assert_eq!(p.dropped, 2, "one line dropped in the list (the include), one in the include");
    }

    #[test]
    fn includes_may_not_leave_the_directory_or_nest() {
        for bad in ["../x.txt", "/x.txt", "https://evil.example/x.txt", "a//b.txt", "x.txt?y", "./x.txt", ""] {
            assert!(include_url("https://lists.example/f/list.txt", bad).is_err(), "{bad:?}");
        }
        assert_eq!(include_url("https://lists.example/list.txt", "a.txt").unwrap(), "https://lists.example/a.txt");
        assert!(include_url("http://lists.example/list.txt", "a.txt").is_err(), "only https lists");
        let nested = prepare("!#include a.txt\n", "https://lists.example/list.txt", 0, &mut |_| {
            Ok(b"!#include b.txt\n".to_vec())
        });
        assert!(matches!(nested, Err(PrepError::Include(..))), "{nested:?}");
    }

    #[test]
    fn unbalanced_directives_are_errors() {
        for bad in ["!#endif\n", "!#if a\nx\n", "!#else\n", "!#if a\n!#else\n!#else\n!#endif\n"] {
            assert!(prepare(bad, "https://l.example/x.txt", 0, &mut |_| unreachable!()).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn the_notice_names_source_digest_and_date() {
        let p = prepare("! Title: t\na.example\n", "https://l.example/x.txt", 1_797_638_400, &mut |_| unreachable!())
            .unwrap();
        let first = p.text.lines().next().unwrap();
        assert!(first.contains("2026-12-19"), "{first}");
        assert!(p.text.contains("https://l.example/x.txt"));
        assert!(p.text.contains(&sha256(b"! Title: t\na.example\n")));
    }

    #[test]
    fn dates_are_utc_calendar_dates() {
        assert_eq!(utc_date(0), "1970-01-01");
        assert_eq!(utc_date(951_782_400), "2000-02-29");
        assert_eq!(utc_date(1_797_638_399), "2026-12-18");
    }
}
