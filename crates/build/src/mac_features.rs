//! Finds features upstream enables on macOS but not on Linux.
//!
//! Trivalent's patches were written for Linux, so these never got a look.
//! Each `BASE_FEATURE` default is evaluated with both platforms' flags, and
//! `macos/mac-only-features.toml` must hold a decision for every difference.
//! Only `BUILDFLAG(IS_…)` conditions are compared; field trials are off.

use std::collections::BTreeMap;

use serde::Deserialize;
use thiserror::Error;

/// The platform an `#if` chain is evaluated for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Platform {
    Mac,
    Linux,
}

const MAC_FLAGS: &[&str] = &["IS_MAC", "IS_APPLE", "IS_POSIX"];
const LINUX_FLAGS: &[&str] = &["IS_LINUX", "IS_POSIX"];
const DEFINED: &[&str] = &["ARCH_CPU_ARM64", "ARCH_CPU_64_BITS", "ARCH_CPU_ARM_FAMILY", "ARCH_CPU_LITTLE_ENDIAN"];

fn buildflag(name: &str, p: Platform) -> bool {
    if name.starts_with("IS_") || name.starts_with("USE_OZONE") {
        let set = match p {
            Platform::Mac => MAC_FLAGS,
            Platform::Linux => LINUX_FLAGS,
        };
        set.contains(&name)
    } else {
        true
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Tok {
    Not,
    And,
    Or,
    Open,
    Close,
    Value(bool),
}

fn word(s: &[u8], mut i: usize) -> (String, usize) {
    let start = i;
    while i < s.len() && (s[i].is_ascii_alphanumeric() || s[i] == b'_') {
        i += 1;
    }
    (String::from_utf8_lossy(&s[start..i]).into_owned(), i)
}

fn skip_ws(s: &[u8], mut i: usize) -> usize {
    while i < s.len() && s[i].is_ascii_whitespace() {
        i += 1;
    }
    i
}

/// `NAME)` after an opening parenthesis: the name, and where it ends.
fn call_arg(s: &[u8], i: usize) -> Result<(String, usize), String> {
    let i = skip_ws(s, i);
    if s.get(i) != Some(&b'(') {
        return Err("expected (".into());
    }
    let (name, j) = word(s, skip_ws(s, i + 1));
    let j = skip_ws(s, j);
    if name.is_empty() || s.get(j) != Some(&b')') {
        return Err("expected NAME)".into());
    }
    Ok((name, j + 1))
}

fn tokens(expr: &str, p: Platform) -> Result<Vec<Tok>, String> {
    let expr = expr.split("//").next().unwrap_or_default();
    let s = expr.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < s.len() {
        let c = s[i];
        match c {
            b' ' | b'\t' | b'\\' | b'\n' | b'\r' => i += 1,
            b'(' => {
                out.push(Tok::Open);
                i += 1;
            }
            b')' => {
                out.push(Tok::Close);
                i += 1;
            }
            b'!' if s.get(i + 1) != Some(&b'=') => {
                out.push(Tok::Not);
                i += 1;
            }
            b'&' if s.get(i + 1) == Some(&b'&') => {
                out.push(Tok::And);
                i += 2;
            }
            b'|' if s.get(i + 1) == Some(&b'|') => {
                out.push(Tok::Or);
                i += 2;
            }
            _ if c.is_ascii_digit() => {
                let (n, j) = word(s, i);
                out.push(Tok::Value(n != "0"));
                i = j;
            }
            _ if c.is_ascii_alphabetic() || c == b'_' => {
                let (w, j) = word(s, i);
                match w.as_str() {
                    "BUILDFLAG" | "PA_BUILDFLAG" => {
                        let (name, k) = call_arg(s, j)?;
                        out.push(Tok::Value(buildflag(&name, p)));
                        i = k;
                    }
                    "defined" => {
                        let k = skip_ws(s, j);
                        let (name, k) = if s.get(k) == Some(&b'(') { call_arg(s, k)? } else { word(s, k) };
                        out.push(Tok::Value(DEFINED.contains(&name.as_str())));
                        i = k;
                    }
                    _ => return Err(format!("cannot evaluate {w:?}")),
                }
            }
            _ => return Err(format!("cannot evaluate {:?}", char::from(c))),
        }
    }
    Ok(out)
}

struct Parser<'a> {
    t: &'a [Tok],
    at: usize,
}

impl Parser<'_> {
    fn or(&mut self) -> Result<bool, String> {
        let mut v = self.and()?;
        while self.t.get(self.at) == Some(&Tok::Or) {
            self.at += 1;
            v |= self.and()?;
        }
        Ok(v)
    }

    fn and(&mut self) -> Result<bool, String> {
        let mut v = self.unary()?;
        while self.t.get(self.at) == Some(&Tok::And) {
            self.at += 1;
            v &= self.unary()?;
        }
        Ok(v)
    }

    fn unary(&mut self) -> Result<bool, String> {
        let t = self.t.get(self.at).cloned();
        self.at += 1;
        match t {
            Some(Tok::Not) => Ok(!self.unary()?),
            Some(Tok::Value(v)) => Ok(v),
            Some(Tok::Open) => {
                let v = self.or()?;
                if self.t.get(self.at) != Some(&Tok::Close) {
                    return Err("unbalanced parenthesis".into());
                }
                self.at += 1;
                Ok(v)
            }
            _ => Err("expression ends too early".into()),
        }
    }
}

/// Evaluates a preprocessor condition for `p`. A small parser over the
/// tokens above; it runs nothing.
///
/// # Errors
/// A condition this evaluator does not understand (comparisons, arithmetic,
/// macros other than `BUILDFLAG` and `defined`).
pub fn evaluate(expr: &str, p: Platform) -> Result<bool, String> {
    let t = tokens(expr, p)?;
    let mut e = Parser { t: &t, at: 0 };
    let v = e.or()?;
    if e.at != t.len() {
        return Err(format!("trailing tokens in {expr:?}"));
    }
    Ok(v)
}

/// The default a `BASE_FEATURE` body selects for `p`: `Some(true)` for
/// `FEATURE_ENABLED_BY_DEFAULT`, `Some(false)` for disabled, `None` if no
/// branch for `p` names either.
///
/// # Errors
/// An unbalanced `#if` chain or a condition [`evaluate`] cannot read.
pub fn default_for(body: &str, p: Platform) -> Result<Option<bool>, String> {
    // (parent active, a branch was taken, this branch active)
    let mut stack: Vec<(bool, bool)> = Vec::new();
    let mut active = true;
    let mut result = None;
    let joined = body.replace("\\\n", " ");
    for line in joined.lines() {
        let t = line.trim();
        if let Some(rest) = t.strip_prefix("#ifdef") {
            let c = DEFINED.contains(&rest.trim());
            stack.push((active, c));
            active = active && c;
        } else if let Some(rest) = t.strip_prefix("#ifndef") {
            let c = !DEFINED.contains(&rest.trim());
            stack.push((active, c));
            active = active && c;
        } else if let Some(rest) = t.strip_prefix("#if") {
            let c = evaluate(rest, p)?;
            stack.push((active, c));
            active = active && c;
        } else if let Some(rest) = t.strip_prefix("#elif") {
            let (parent, taken) = *stack.last().ok_or("#elif without #if")?;
            let c = !taken && evaluate(rest, p)?;
            if let Some(top) = stack.last_mut() {
                top.1 = taken || c;
            }
            active = parent && c;
        } else if t.starts_with("#else") {
            let (parent, taken) = *stack.last().ok_or("#else without #if")?;
            if let Some(top) = stack.last_mut() {
                top.1 = true;
            }
            active = parent && !taken;
        } else if t.starts_with("#endif") {
            let (parent, _) = stack.pop().ok_or("#endif without #if")?;
            active = parent;
        } else if active {
            if t.contains("FEATURE_ENABLED_BY_DEFAULT") {
                result = Some(true);
            } else if t.contains("FEATURE_DISABLED_BY_DEFAULT") {
                result = Some(false);
            }
        }
    }
    if stack.is_empty() { Ok(result) } else { Err("#if without #endif".into()) }
}

/// A feature whose default differs as this module looks for.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct Found {
    /// Without the `k`, as `--enable-features` spells it (`kGlic` → `Glic`).
    pub name: String,
    pub file: String,
}

/// What [`scan`] found in one file.
#[derive(Debug, Default)]
pub struct Scan {
    /// On by default for macOS, off for Linux.
    pub mac_only: Vec<Found>,
    /// Definitions with an `#if` that could not be evaluated.
    pub unreadable: Vec<(Found, String)>,
    /// Definitions with an `#if` that were evaluated.
    pub conditional: usize,
}

/// Looks through one source file's `BASE_FEATURE(...)` definitions.
/// The length of a `BASE_FEATURE(` definition's body in `text`, which starts
/// right after the parenthesis. It ends at the first `);` outside any `#if`,
/// or at the `#endif` that closes a chain whose branches each end in `);`.
fn definition_len(text: &str) -> Option<usize> {
    let mut depth = 0usize;
    let mut closed = false;
    let mut at = 0;
    for line in text.split_inclusive('\n') {
        let t = line.trim();
        if t.starts_with("#if") {
            depth += 1;
        } else if t.starts_with("#endif") {
            depth = depth.checked_sub(1)?;
            if depth == 0 && closed {
                return Some(at + line.len());
            }
        } else if let Some(i) = line.find(");") {
            if depth == 0 {
                return Some(at + i);
            }
            closed = true;
        }
        at += line.len();
    }
    None
}

pub fn scan(file: &str, text: &str, out: &mut Scan) {
    let mut rest = text;
    while let Some(at) = rest.find("BASE_FEATURE(") {
        let body_start = at + "BASE_FEATURE(".len();
        let Some(len) = definition_len(&rest[body_start..]) else { break };
        let body = &rest[body_start..body_start + len];
        rest = &rest[body_start + len..];
        if !body.contains("#if") {
            continue;
        }
        let ident = body.split(',').next().unwrap_or_default().split_whitespace().last().unwrap_or_default();
        let found = Found { name: ident.strip_prefix('k').unwrap_or(ident).to_owned(), file: file.to_owned() };
        out.conditional += 1;
        match (default_for(body, Platform::Mac), default_for(body, Platform::Linux)) {
            (Ok(Some(true)), Ok(Some(false))) => out.mac_only.push(found),
            (Err(e), _) | (_, Err(e)) => out.unreadable.push((found, e)),
            _ => {}
        }
    }
}

/// Whether `path` is one [`scan`] should read: C++ sources outside tests and
/// outside `third_party`, except Blink.
#[must_use]
pub fn wanted(path: &str) -> bool {
    let test = path.contains("/test/")
        || path.contains("/tests/")
        || path.starts_with("test/")
        || ["_test.cc", "_unittest.cc", "_browsertest.cc", "_interactive_uitest.cc"].iter().any(|s| path.ends_with(s));
    let third_party = path.starts_with("third_party/") && !path.starts_with("third_party/blink/");
    path.ends_with(".cc") && !test && !third_party
}

#[derive(Debug, Error)]
pub enum ReviewError {
    #[error("macos/mac-only-features.toml: {0}")]
    Parse(String),
    #[error("macos/mac-only-features.toml lists {0} twice")]
    Duplicate(String),
    #[error("macos/mac-only-features.toml: {0} has decision {1:?}; use \"off\" or \"keep\"")]
    Decision(String, String),
    #[error("macos/mac-only-features.toml: {0} needs a reason")]
    NoReason(String),
}

/// One reviewed feature in `macos/mac-only-features.toml`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Reviewed {
    pub name: String,
    /// "off": a macOS patch turns it off. "keep": left as upstream ships it.
    pub decision: String,
    pub reason: String,
}

#[derive(Debug, Deserialize)]
struct ReviewFile {
    #[serde(default)]
    feature: Vec<Reviewed>,
}

/// Parses and checks the reviewed list, keyed by feature name.
///
/// # Errors
/// Unparsable TOML, a duplicate, an unknown decision or a missing reason.
pub fn parse_reviewed(text: &str) -> Result<BTreeMap<String, Reviewed>, ReviewError> {
    let file: ReviewFile = toml::from_str(text).map_err(|e| ReviewError::Parse(e.to_string()))?;
    let mut out = BTreeMap::new();
    for r in file.feature {
        if r.decision != "off" && r.decision != "keep" {
            return Err(ReviewError::Decision(r.name, r.decision));
        }
        if r.reason.trim().len() < 20 {
            return Err(ReviewError::NoReason(r.name));
        }
        let name = r.name.clone();
        if out.insert(name.clone(), r).is_some() {
            return Err(ReviewError::Duplicate(name));
        }
    }
    Ok(out)
}

/// The reviewed features marked "off" that no macOS-only patch turns off,
/// according to the feature catalog (`macos/features.toml`).
///
/// # Errors
/// A catalog that does not parse.
pub fn off_without_patch(reviewed: &BTreeMap<String, Reviewed>, catalog_toml: &str) -> Result<Vec<String>, String> {
    use tantalum_patchset::{Catalog, FeatureDefault};
    let catalog = Catalog::parse(catalog_toml).map_err(|e| e.to_string())?;
    Ok(reviewed
        .values()
        .filter(|r| r.decision == "off")
        .filter(|r| {
            !catalog
                .get(&r.name)
                .is_some_and(|f| f.default == FeatureDefault::Disabled && f.patch.starts_with("macos/"))
        })
        .map(|r| r.name.clone())
        .collect())
}

/// Found features nobody has reviewed, and reviewed ones no longer found.
#[must_use]
pub fn compare<'a>(found: &'a [Found], reviewed: &'a BTreeMap<String, Reviewed>) -> (Vec<&'a Found>, Vec<&'a str>) {
    let unreviewed = found.iter().filter(|f| !reviewed.contains_key(&f.name)).collect();
    let stale = reviewed.keys().map(String::as_str).filter(|n| !found.iter().any(|f| f.name == *n)).collect();
    (unreviewed, stale)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    #[test]
    fn conditions_are_evaluated_per_platform() {
        for (expr, mac, linux) in [
            ("BUILDFLAG(IS_MAC)", true, false),
            ("BUILDFLAG(IS_APPLE)", true, false),
            ("BUILDFLAG(IS_LINUX)", false, true),
            ("!BUILDFLAG(IS_LINUX)", true, false),
            ("BUILDFLAG(IS_POSIX)", true, true),
            ("BUILDFLAG(IS_WIN) || BUILDFLAG(IS_CHROMEOS)", false, false),
            ("!BUILDFLAG(IS_ANDROID) && !BUILDFLAG(IS_LINUX)", true, false),
            ("(BUILDFLAG(IS_MAC) || BUILDFLAG(IS_WIN)) && BUILDFLAG(ENABLE_EXTENSIONS)", true, false),
            ("BUILDFLAG(IS_MAC) && defined(ARCH_CPU_ARM64)", true, false),
            ("defined(OFFICIAL_BUILD)", false, false),
            ("defined ARCH_CPU_64_BITS // trailing comment", true, true),
            ("1", true, true),
        ] {
            assert_eq!(evaluate(expr, Platform::Mac), Ok(mac), "{expr} on Mac");
            assert_eq!(evaluate(expr, Platform::Linux), Ok(linux), "{expr} on Linux");
        }
        for bad in ["BUILDFLAG(IS_MAC", "SOME_MACRO", "X == 2", "(BUILDFLAG(IS_MAC)", "BUILDFLAG(IS_MAC) &&"] {
            assert!(evaluate(bad, Platform::Mac).is_err(), "{bad}");
        }
    }

    const SOURCE: &str = r"
BASE_FEATURE(kPlain, base::FEATURE_ENABLED_BY_DEFAULT);
BASE_FEATURE(kGlic,
#if BUILDFLAG(IS_MAC) || BUILDFLAG(IS_WIN) || BUILDFLAG(IS_CHROMEOS) || \
    BUILDFLAG(IS_ANDROID)
             base::FEATURE_ENABLED_BY_DEFAULT
#else
             base::FEATURE_DISABLED_BY_DEFAULT
#endif
);
BASE_FEATURE(kInverted,
#if BUILDFLAG(IS_MAC)
             base::FEATURE_DISABLED_BY_DEFAULT
#else
             base::FEATURE_ENABLED_BY_DEFAULT
#endif
);
BASE_FEATURE(kByElimination,
#if BUILDFLAG(IS_LINUX) || BUILDFLAG(IS_ANDROID)
             base::FEATURE_DISABLED_BY_DEFAULT
#elif BUILDFLAG(IS_IOS)
             base::FEATURE_DISABLED_BY_DEFAULT
#else
             base::FEATURE_ENABLED_BY_DEFAULT
#endif
);
BASE_FEATURE(kNested,
#if BUILDFLAG(IS_POSIX)
#if BUILDFLAG(IS_APPLE)
             base::FEATURE_ENABLED_BY_DEFAULT
#else
             base::FEATURE_DISABLED_BY_DEFAULT
#endif
#else
             base::FEATURE_DISABLED_BY_DEFAULT
#endif
);
BASE_FEATURE(kOnBoth,
#if BUILDFLAG(IS_MAC) || BUILDFLAG(IS_LINUX)
             base::FEATURE_ENABLED_BY_DEFAULT
#else
             base::FEATURE_DISABLED_BY_DEFAULT
#endif
);
BASE_FEATURE(kCloseInEachBranch,
#if BUILDFLAG(IS_MAC)
             base::FEATURE_ENABLED_BY_DEFAULT);
#else
             base::FEATURE_DISABLED_BY_DEFAULT);
#endif
BASE_FEATURE(kAfterIt, base::FEATURE_ENABLED_BY_DEFAULT);
BASE_FEATURE(kUnreadable,
#if SOME_VERSION > 3
             base::FEATURE_ENABLED_BY_DEFAULT
#else
             base::FEATURE_DISABLED_BY_DEFAULT
#endif
);
";

    #[test]
    fn only_features_on_for_mac_and_off_for_linux_are_found() {
        let mut s = Scan::default();
        scan("chrome/x.cc", SOURCE, &mut s);
        let names: Vec<&str> = s.mac_only.iter().map(|f| f.name.as_str()).collect();
        // kInverted is off on Mac: the substring sweep this replaced listed it.
        // kCloseInEachBranch ends each branch with `);`: the definition runs
        // to its #endif, and the scan carries on after it.
        assert_eq!(names, ["Glic", "ByElimination", "Nested", "CloseInEachBranch"]);
        assert_eq!(s.conditional, 7);
        assert_eq!(s.unreadable.len(), 1);
        assert_eq!(s.unreadable[0].0.name, "Unreadable");
    }

    #[test]
    fn unbalanced_chains_are_errors() {
        assert!(default_for("x,\n#if BUILDFLAG(IS_MAC)\n ENABLED", Platform::Mac).is_err());
        assert!(default_for("x,\n#endif\n", Platform::Mac).is_err());
        assert!(default_for("x,\n#else\n", Platform::Mac).is_err());
    }

    #[test]
    fn only_production_chromium_sources_are_read() {
        for yes in ["chrome/common/chrome_features.cc", "third_party/blink/common/features.cc", "net/base/features.cc"]
        {
            assert!(wanted(yes), "{yes}");
        }
        for no in [
            "chrome/browser/foo_unittest.cc",
            "chrome/test/base/x.cc",
            "third_party/angle/src/features.cc",
            "chrome/common/chrome_features.h",
            "content/browser/x_browsertest.cc",
        ] {
            assert!(!wanted(no), "{no}");
        }
    }

    /// Runs without a Chromium checkout, so CI holds the checked-in list to
    /// its rules: it parses, and each "off" feature is off by a macOS patch.
    #[test]
    fn the_checked_in_review_is_well_formed_and_backed_by_patches() {
        let reviewed = parse_reviewed(include_str!("../../../macos/mac-only-features.toml")).unwrap();
        assert!(reviewed.len() >= 30, "{} entries", reviewed.len());
        assert_eq!(off_without_patch(&reviewed, tantalum_patchset::EMBEDDED_CATALOG).unwrap(), Vec::<String>::new());
        let mut fake = reviewed.clone();
        fake.get_mut("SkiaGraphite").unwrap().decision = "off".into();
        assert_eq!(off_without_patch(&fake, tantalum_patchset::EMBEDDED_CATALOG).unwrap(), ["SkiaGraphite"]);
    }

    #[test]
    fn the_reviewed_list_is_compared_both_ways() {
        let reviewed = parse_reviewed(
            r#"
[[feature]]
name = "Glic"
decision = "off"
reason = "Gemini in Chrome, off on Linux upstream"

[[feature]]
name = "Gone"
decision = "keep"
reason = "was mac-only in an older Chromium"
"#,
        )
        .unwrap();
        let found =
            vec![Found { name: "Glic".into(), file: "a.cc".into() }, Found { name: "New".into(), file: "b.cc".into() }];
        let (unreviewed, stale) = compare(&found, &reviewed);
        assert_eq!(unreviewed.iter().map(|f| f.name.as_str()).collect::<Vec<_>>(), ["New"]);
        assert_eq!(stale, ["Gone"]);

        let one = |d: &str, r: &str| format!("[[feature]]\nname = \"X\"\ndecision = \"{d}\"\nreason = \"{r}\"\n");
        assert!(matches!(parse_reviewed(&one("maybe", "a long enough reason here")), Err(ReviewError::Decision(..))));
        assert!(matches!(parse_reviewed(&one("keep", "short")), Err(ReviewError::NoReason(_))));
        let twice = one("keep", "a long enough reason here").repeat(2);
        assert!(matches!(parse_reviewed(&twice), Err(ReviewError::Duplicate(_))));
    }
}
