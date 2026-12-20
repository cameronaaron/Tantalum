//! Extracts the Chromium feature flags (`BASE_FEATURE`) that the series adds
//! or whose default it changes.
//!
//! Each hunk is read twice, as the text before and after the patch. A feature
//! declared only after is introduced; one declared in both with a different
//! default has its default changed. Comparing whole texts, rather than only
//! `+` lines, also catches a default changed by deleting `#if` branches.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::diff::{FilePatch, Line};

/// A feature's default state.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum FeatureDefault {
    Enabled,
    Disabled,
    /// Differs by platform or build flag (`#if` inside the declaration).
    Conditional,
}

/// How the series affects a feature.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum FeatureKind {
    /// A new flag added by the series (a Trivalent or Vanadium knob).
    Introduced,
    /// An upstream flag whose default the series changes.
    DefaultChanged,
}

/// One `BASE_FEATURE` declaration found in a text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Declaration {
    /// The C++ identifier, such as `kShowPunycodeDomains`.
    pub ident: String,
    /// The runtime name used by `--enable-features`, such as `ShowPunycodeDomains`.
    pub name: String,
    pub default: FeatureDefault,
}

/// Finds every complete `BASE_FEATURE(...)` declaration in `text`.
///
/// `MAKE_STATIC_STORAGE_BASE_FEATURE` and `BASE_DECLARE_FEATURE` are not
/// declarations of this form and are skipped; so is a declaration whose
/// closing parenthesis is outside `text`.
#[must_use]
pub fn declarations(text: &str) -> Vec<Declaration> {
    const NEEDLE: &str = "BASE_FEATURE(";
    let mut out = Vec::new();
    let mut from = 0;
    while let Some(found) = text[from..].find(NEEDLE) {
        let at = from + found;
        from = at + NEEDLE.len();
        let preceded_by_ident = text[..at].chars().next_back().is_some_and(|c| c.is_ascii_alphanumeric() || c == '_');
        if preceded_by_ident {
            continue;
        }
        let Some(args) = balanced_args(&text[from..]) else { continue };
        if let Some(decl) = parse_args(args) {
            out.push(decl);
        }
    }
    out
}

/// Returns the text up to the parenthesis that closes the one just opened.
fn balanced_args(s: &str) -> Option<&str> {
    let mut depth = 1u32;
    for (i, c) in s.char_indices() {
        match c {
            '(' => depth += 1,
            ')' => {
                depth -= 1;
                if depth == 0 {
                    return Some(&s[..i]);
                }
            }
            _ => {}
        }
    }
    None
}

fn parse_args(args: &str) -> Option<Declaration> {
    // Drop `//` comments so a trailing comment does not end up in a token.
    let cleaned: String = args.lines().map(|l| l.split("//").next().unwrap_or("")).collect::<Vec<_>>().join("\n");
    let ident = cleaned.split(',').next()?.trim().to_owned();
    if !ident.starts_with('k') || !ident.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
        return None;
    }
    let name = match (cleaned.find('"'), cleaned.rfind('"')) {
        (Some(a), Some(b)) if b > a => cleaned[a + 1..b].to_owned(),
        _ => ident[1..].to_owned(),
    };
    // Identifier-like words of the state argument(s), with the feature's
    // own identifier and any quoted name left out.
    let unquoted: String = cleaned.split('"').step_by(2).collect::<Vec<_>>().join(" ");
    let rest = unquoted.split_once(',').map_or("", |(_, r)| r);
    let words: Vec<&str> =
        rest.split(|c: char| !(c.is_ascii_alphanumeric() || c == '_')).filter(|w| !w.is_empty()).collect();
    // `FEATURE_*_BY_DEFAULT` (also with a `_ALL_PLATFORMS` suffix), or the
    // file-local aliases some Chromium files declare for them: `ENABLED`,
    // `DISABLED` and `enable_if(condition)`, e.g. in omnibox_features.cc.
    let enabled = words.iter().any(|w| w.starts_with("FEATURE_ENABLED_BY_DEFAULT") || *w == "ENABLED");
    let disabled = words.iter().any(|w| w.starts_with("FEATURE_DISABLED_BY_DEFAULT") || *w == "DISABLED");
    let computed = words.iter().any(|w| *w == "enable_if" || *w == "disable_if");
    let has_preprocessor = cleaned.lines().any(|l| l.trim_start().starts_with('#'));
    let default = match (enabled, disabled) {
        _ if computed => FeatureDefault::Conditional,
        (true, false) if !has_preprocessor => FeatureDefault::Enabled,
        (false, true) if !has_preprocessor => FeatureDefault::Disabled,
        (false, false) => return None,
        _ => FeatureDefault::Conditional,
    };
    Some(Declaration { ident, name, default })
}

/// A feature the series introduces or changes, with where it happens.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FeatureChange {
    /// Runtime name, for `--enable-features` / `--disable-features`.
    pub name: String,
    pub ident: String,
    pub kind: FeatureKind,
    /// The default once the series is applied.
    pub default: FeatureDefault,
    /// The upstream default, for [`FeatureKind::DefaultChanged`].
    #[serde(skip_serializing_if = "Option::is_none")]
    pub upstream_default: Option<FeatureDefault>,
    /// The patch (relative to `patches/`) that made the change.
    pub patch: String,
    /// The comment above the feature's declaration, if the patch adds one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
}

/// Collects feature changes from one patch's parsed diff.
#[must_use]
pub fn changes_in(patch: &str, files: &[FilePatch]) -> Vec<FeatureChange> {
    let mut out = Vec::new();
    let descriptions = descriptions_in(files);
    for file in files {
        for hunk in &file.hunks {
            let before: BTreeMap<String, Declaration> =
                declarations(&hunk.before().join("\n")).into_iter().map(|d| (d.ident.clone(), d)).collect();
            for after in declarations(&hunk.after().join("\n")) {
                let (kind, upstream_default) = match before.get(&after.ident) {
                    None => (FeatureKind::Introduced, None),
                    Some(b) if b.default != after.default => (FeatureKind::DefaultChanged, Some(b.default)),
                    Some(_) => continue,
                };
                out.push(FeatureChange {
                    description: descriptions.get(&after.ident).cloned(),
                    name: after.name,
                    ident: after.ident,
                    kind,
                    default: after.default,
                    upstream_default,
                    patch: patch.to_owned(),
                });
            }
        }
    }
    out
}

/// Maps an identifier to the `//` comment block the patch adds directly above
/// its `BASE_DECLARE_FEATURE` or `BASE_FEATURE` line.
///
/// Context-only comments are ignored: a hunk can start mid-comment, and
/// attributing that fragment to the next feature would describe the wrong thing.
fn descriptions_in(files: &[FilePatch]) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    for file in files {
        for hunk in &file.hunks {
            // The after-image, remembering which lines the patch added.
            let after: Vec<(&str, bool)> = hunk
                .lines
                .iter()
                .filter_map(|l| match l {
                    Line::Context(s) => Some((s.as_str(), false)),
                    Line::Added(s) => Some((s.as_str(), true)),
                    Line::Removed(_) | Line::NoNewline => None,
                })
                .collect();
            for (i, (line, _)) in after.iter().enumerate() {
                let trimmed = line.trim_start();
                let ident = ["BASE_DECLARE_FEATURE(", "BASE_FEATURE("].iter().find_map(|p| {
                    trimmed.strip_prefix(p).map(|rest| rest.split([',', ')']).next().unwrap_or("").trim().to_owned())
                });
                let Some(ident) = ident.filter(|s| !s.is_empty()) else { continue };
                let mut comment = Vec::new();
                for (prev, added) in after[..i].iter().rev() {
                    let Some(text) = prev.trim_start().strip_prefix("//") else { break };
                    if !added {
                        break;
                    }
                    comment.push(text.trim().to_owned());
                }
                if !comment.is_empty() {
                    comment.reverse();
                    out.entry(ident).or_insert_with(|| comment.join(" "));
                }
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::diff::parse;

    #[test]
    fn two_argument_form_derives_the_name_from_the_identifier() {
        let d = declarations("BASE_FEATURE(kShowPunycodeDomains, base::FEATURE_DISABLED_BY_DEFAULT);");
        assert_eq!(
            d,
            vec![Declaration {
                ident: "kShowPunycodeDomains".into(),
                name: "ShowPunycodeDomains".into(),
                default: FeatureDefault::Disabled,
            }]
        );
    }

    #[test]
    fn three_argument_form_uses_the_string_name() {
        let d = declarations(
            "BASE_FEATURE(kCctAutoTranslate,\n  \"CCTAutoTranslate\",\n  base::FEATURE_ENABLED_BY_DEFAULT);",
        );
        assert_eq!(d[0].name, "CCTAutoTranslate");
        assert_eq!(d[0].default, FeatureDefault::Enabled);
    }

    #[test]
    fn file_local_short_forms_are_recognised() {
        // As declared at the top of components/omnibox/common/omnibox_features.cc.
        let d = declarations("BASE_FEATURE(kAim3pEntrypoint, ENABLED);\nBASE_FEATURE(kOther, DISABLED);");
        assert_eq!(d.len(), 2);
        assert_eq!((d[0].ident.as_str(), d[0].default), ("kAim3pEntrypoint", FeatureDefault::Enabled));
        assert_eq!((d[1].ident.as_str(), d[1].default), ("kOther", FeatureDefault::Disabled));
        let d = declarations("BASE_FEATURE(kStarterPackExpansion, enable_if(!IS_IOS));");
        assert_eq!(d[0].default, FeatureDefault::Conditional);
        // The words must stand alone, and a quoted name never decides the default.
        assert!(declarations("BASE_FEATURE(kX, SOMETHING_ENABLED);").is_empty());
        let d = declarations("BASE_FEATURE(kY, \"DISABLED\", base::FEATURE_ENABLED_BY_DEFAULT);");
        assert_eq!(d[0].default, FeatureDefault::Enabled);
    }

    #[test]
    fn preprocessor_branches_make_a_default_conditional() {
        let text = "BASE_FEATURE(kGpuPersistentCache,\n#if BUILDFLAG(IS_WIN)\n base::FEATURE_DISABLED_BY_DEFAULT);\n#else\n base::FEATURE_ENABLED_BY_DEFAULT);\n#endif";
        // The first `)` closes the macro inside the #if branch; what matters is
        // that a declaration containing `#if` is never reported as plain.
        let d = declarations(text);
        assert!(d.iter().all(|d| d.default != FeatureDefault::Enabled));
    }

    #[test]
    fn similarly_named_macros_are_not_declarations() {
        let text =
            "MAKE_STATIC_STORAGE_BASE_FEATURE(kDoh, base::FEATURE_ENABLED_BY_DEFAULT)\nBASE_DECLARE_FEATURE(kX);";
        assert!(declarations(text).is_empty());
    }

    #[test]
    fn a_trailing_comment_does_not_change_the_result() {
        let d = declarations("BASE_FEATURE(kBrowsingTopics, base::FEATURE_DISABLED_BY_DEFAULT); // Guard for now.");
        assert_eq!(d[0].ident, "kBrowsingTopics");
    }

    #[test]
    fn a_default_flip_and_a_new_flag_are_told_apart() {
        let patch = "\
--- a/f.cc
+++ b/f.cc
@@ -1,2 +1,5 @@
-BASE_FEATURE(kOld, base::FEATURE_ENABLED_BY_DEFAULT);
+BASE_FEATURE(kOld, base::FEATURE_DISABLED_BY_DEFAULT);
 BASE_FEATURE(kSame, base::FEATURE_ENABLED_BY_DEFAULT);
+// Shows IDNs as punycode.
+BASE_FEATURE(kNew, base::FEATURE_DISABLED_BY_DEFAULT);
+
";
        let changes = changes_in("p.patch", &parse(patch).unwrap());
        assert_eq!(changes.len(), 2);
        assert_eq!(changes[0].name, "Old");
        assert_eq!(changes[0].kind, FeatureKind::DefaultChanged);
        assert_eq!(changes[0].upstream_default, Some(FeatureDefault::Enabled));
        assert_eq!(changes[1].name, "New");
        assert_eq!(changes[1].kind, FeatureKind::Introduced);
        assert_eq!(changes[1].description.as_deref(), Some("Shows IDNs as punycode."));
    }

    #[test]
    fn upstream_context_comments_are_not_descriptions() {
        let patch = "\
--- a/f.cc
+++ b/f.cc
@@ -1,2 +1,2 @@
 // upstream comment fragment
-BASE_FEATURE(kX, base::FEATURE_ENABLED_BY_DEFAULT);
+BASE_FEATURE(kX, base::FEATURE_DISABLED_BY_DEFAULT);
";
        let changes = changes_in("p.patch", &parse(patch).unwrap());
        assert_eq!(changes[0].description, None);
    }

    #[test]
    fn a_default_changed_by_deleting_preprocessor_branches_is_found() {
        // Shape of trivalent/linux/configure-gpu-features.patch: the
        // BASE_FEATURE( line itself is context.
        let patch = "\
--- a/g.cc
+++ b/g.cc
@@ -1,7 +1,3 @@
 BASE_FEATURE(kGpuPersistentCache,
-#if BUILDFLAG(IS_WIN)
              base::FEATURE_DISABLED_BY_DEFAULT);
-#else
-             base::FEATURE_ENABLED_BY_DEFAULT);
-#endif
 BASE_FEATURE(kOther, base::FEATURE_DISABLED_BY_DEFAULT);
";
        let changes = changes_in("g.patch", &parse(patch).unwrap());
        assert_eq!(changes.len(), 1, "{changes:?}");
        assert_eq!(changes[0].name, "GpuPersistentCache");
        assert_eq!(changes[0].default, FeatureDefault::Disabled);
        assert_eq!(changes[0].kind, FeatureKind::DefaultChanged);
    }
}
