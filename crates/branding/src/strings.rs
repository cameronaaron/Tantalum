//! Port of the "String Branding" step in `build/trivalent.spec`'s `%prep`.
//!
//! The rules run in the same order as the sed script, see [`RULES`]. GNU sed's
//! `\C` is not an escape, so the third rule matches `Chrome Web Store` with no
//! word boundary in front; that is reproduced. The Linux step also rewrites
//! Python shebangs to Fedora's interpreter. The macOS build runs scripts
//! through depot_tools' `vpython3`, so it has no macOS counterpart.

use std::borrow::Cow;
use std::fs;
use std::path::Path;
use std::sync::LazyLock;

use regex::Regex;
use walkdir::WalkDir;

use crate::{Error, io_err};

/// Product name written in place of "Chrome" and "Chromium", and of
/// "Trivalent" (see [`RULES`]).
pub const PRODUCT_NAME: &str = tantalum_patchset::product::NAME;

/// Path fragments the spec excludes with `! -path "*fragment*"`.
pub const EXCLUDED_PATH_FRAGMENTS: &[&str] = &[
    "ash_strings",
    "android",
    "chromeos_strings",
    "ios/chrome",
    "tools/grit/",
    "device/fido/",
    "chromeos/",
    "remoting_strings",
];

struct Rule {
    pattern: Regex,
    replacement: &'static str,
}

#[allow(clippy::expect_used)]
fn rule(pattern: &str, replacement: &'static str) -> Rule {
    Rule { pattern: Regex::new(pattern).expect("static branding regex compiles"), replacement }
}

static RULES: LazyLock<Vec<Rule>> = LazyLock::new(|| {
    vec![
        rule(r"\bph>Chromium<ph\b", "REMOVE_PLACEHOLDER_CHROMIUM_PROJECT_TAG"),
        rule(r"\bGoogle Chrome\b", "REMOVE_PLACEHOLDER_GOOGLE_CHROME"),
        rule(r"Chrome Web Store\b", "REMOVE_PLACEHOLDER_CHROME_WEB_STORE"),
        rule(r"\bThe Chromium Authors\b", "REMOVE_PLACEHOLDER_THE_CHROMIUM_AUTHORS"),
        rule(r"\bChrom(?:e|ium)\b", PRODUCT_NAME),
        // Strings that Trivalent's patches add, and a tree branded before the
        // rename, name Trivalent where Chromium was. Both become the product
        // name. Strings only: the About page is TypeScript and keeps its credit.
        rule(r"\bTrivalent\b", PRODUCT_NAME),
        rule("REMOVE_PLACEHOLDER_GOOGLE_CHROME", "Google Chrome"),
        rule("REMOVE_PLACEHOLDER_CHROME_WEB_STORE", "Chrome Web Store"),
        rule("REMOVE_PLACEHOLDER_THE_CHROMIUM_AUTHORS", "The Chromium Authors"),
        rule("REMOVE_PLACEHOLDER_CHROMIUM_PROJECT_TAG", "ph>Chromium<ph"),
    ]
});

/// Applies the branding rules to one file's text. Returns the input borrowed
/// when nothing changed, including text whose third-party names only went
/// through the placeholder round trip, so callers write only files that differ.
#[must_use]
pub fn rebrand(text: &str) -> Cow<'_, str> {
    let mut out = Cow::Borrowed(text);
    for r in RULES.iter() {
        if let Cow::Owned(s) = r.pattern.replace_all(&out, r.replacement) {
            out = Cow::Owned(s);
        }
    }
    match out {
        Cow::Owned(s) if s == text => Cow::Borrowed(text),
        other => other,
    }
}

/// Whether the spec's `find` would select this path (relative to `src/`).
#[must_use]
pub fn is_target(relative_path: &str) -> bool {
    let lower = relative_path.to_ascii_lowercase();
    let wanted = [".grd", ".grdp", ".xtb"].iter().any(|ext| lower.ends_with(ext));
    wanted && !EXCLUDED_PATH_FRAGMENTS.iter().any(|f| relative_path.contains(f))
}

/// Rebrands every target file under `src_root`. Returns how many changed.
///
/// # Errors
/// Fails on the first unreadable or unwritable file.
pub fn rebrand_tree(src_root: &Path) -> Result<usize, Error> {
    let mut changed = 0;
    let walker = WalkDir::new(src_root).into_iter().filter_entry(|e| e.file_name() != ".git");
    for entry in walker {
        let entry = entry.map_err(|e| Error::Walk { path: src_root.to_path_buf(), message: e.to_string() })?;
        if !entry.file_type().is_file() {
            continue;
        }
        let rel = entry.path().strip_prefix(src_root).unwrap_or(entry.path());
        let Some(rel) = rel.to_str() else { continue };
        if !is_target(rel) {
            continue;
        }
        let text = fs::read_to_string(entry.path()).map_err(io_err(entry.path()))?;
        if let Cow::Owned(new) = rebrand(&text) {
            changed += usize::from(crate::write_if_changed(entry.path(), new.as_bytes())?);
        }
    }
    Ok(changed)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn product_names_become_the_product_name() {
        assert_eq!(rebrand("Welcome to Chromium. Chrome is fast."), "Welcome to Tantalum. Tantalum is fast.");
        assert_eq!(PRODUCT_NAME, "Tantalum");
    }

    /// Strings that Trivalent's patches add, and a tree branded before the
    /// rename, end up exactly as a fresh Chromium tree branded now.
    #[test]
    fn trivalent_becomes_the_product_name_too() {
        assert_eq!(rebrand("Trivalent settings"), "Tantalum settings");
        let fresh = "About Chromium. Get Chrome extensions from the Chrome Web Store. The Chromium Authors.";
        let old_brand = "About Trivalent. Get Trivalent extensions from the Chrome Web Store. The Chromium Authors.";
        assert_eq!(rebrand(fresh), rebrand(old_brand));
        assert_eq!(rebrand("TrivalentX xTrivalent"), "TrivalentX xTrivalent");
    }

    #[test]
    fn third_party_names_survive() {
        let text = "Get it from the Chrome Web Store. Google Chrome users. Copyright The Chromium Authors.";
        assert_eq!(rebrand(text), text);
    }

    #[test]
    fn the_grit_placeholder_tag_survives() {
        let text = "<message>Made by the <ph name=\"X\">ph>Chromium<ph</ph> project</message>";
        assert_eq!(rebrand(text), text);
    }

    #[test]
    fn substrings_of_longer_words_are_untouched() {
        assert_eq!(rebrand("Chromebook ChromeOS chromium"), "Chromebook ChromeOS chromium");
    }

    #[test]
    fn web_store_needs_no_leading_word_boundary_as_in_gnu_sed() {
        // `\C` in the spec's sed expression is a literal C.
        assert_eq!(rebrand("xChrome Web Store"), "xChrome Web Store");
    }

    #[test]
    fn unchanged_text_is_not_reallocated() {
        assert!(matches!(rebrand("nothing to see"), Cow::Borrowed(_)));
    }

    #[test]
    fn target_selection_matches_the_spec() {
        assert!(is_target("chrome/app/generated_resources.grd"));
        assert!(is_target("chrome/app/resources/generated_resources_fr.xtb"));
        assert!(is_target("components/x.GRDP"));
        assert!(!is_target("ash/ash_strings.grd"));
        assert!(!is_target("chrome/android/java/strings/android_chrome_strings.grd"));
        assert!(!is_target("tools/grit/grit/testdata/x.grd"));
        assert!(!is_target("chrome/app/generated_resources.cc"));
    }

    #[test]
    fn rebrand_tree_rewrites_only_targets() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        fs::create_dir_all(root.join("chrome/app")).unwrap();
        fs::create_dir_all(root.join("ash")).unwrap();
        fs::write(root.join("chrome/app/a.grd"), "Chromium").unwrap();
        fs::write(root.join("chrome/app/b.cc"), "Chromium").unwrap();
        fs::write(root.join("ash/ash_strings.grd"), "Chromium").unwrap();
        fs::write(root.join("chrome/app/c.grd"), "nothing").unwrap();
        assert_eq!(rebrand_tree(root).unwrap(), 1);
        assert_eq!(fs::read_to_string(root.join("chrome/app/a.grd")).unwrap(), PRODUCT_NAME);
        assert_eq!(fs::read_to_string(root.join("chrome/app/b.cc")).unwrap(), "Chromium");
        assert_eq!(fs::read_to_string(root.join("ash/ash_strings.grd")).unwrap(), "Chromium");
    }

    /// `patch --reset` makes `brand` run again over a branded tree. A file
    /// rewritten with the same bytes still gets a new mtime, so a second run
    /// must write nothing, even in files whose third-party names round-trip.
    #[test]
    fn a_second_run_writes_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        fs::create_dir_all(root.join("chrome/app")).unwrap();
        let third_party = "Copyright The Chromium Authors. Get it in the Chrome Web Store, not Google Chrome.";
        fs::write(root.join("chrome/app/a.grd"), format!("{third_party} Chromium")).unwrap();
        fs::write(root.join("chrome/app/b.grd"), third_party).unwrap();
        assert_eq!(rebrand_tree(root).unwrap(), 1, "b.grd only round-trips");
        let old = std::time::SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_000_000);
        for f in ["a.grd", "b.grd"] {
            fs::File::options().write(true).open(root.join("chrome/app").join(f)).unwrap().set_modified(old).unwrap();
        }
        assert_eq!(rebrand_tree(root).unwrap(), 0);
        for f in ["a.grd", "b.grd"] {
            assert_eq!(
                fs::metadata(root.join("chrome/app").join(f)).unwrap().modified().unwrap(),
                old,
                "{f} was rewritten"
            );
        }
        assert_eq!(fs::read_to_string(root.join("chrome/app/b.grd")).unwrap(), third_party);
    }
}
