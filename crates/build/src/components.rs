//! Which Chromium components may update on macOS, and why.
//!
//! `update-only-security-components.patch` lets every component load the copy
//! it has but only updates the ones on its allow list; `macos/components.toml`
//! records the reason for each. `tantalum-build components` fails when a new
//! Chromium adds a component with no decision. A missed component is never
//! updated, so a gap here can't leak anything.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::LazyLock;

use regex::Regex;
use serde::Deserialize;
use thiserror::Error;

/// The macOS patches that hold the allowlist: the security list and Widevine,
/// then on-device translation, which a later patch lets update while its
/// switch is on.
pub const PATCHES: [&str; 2] = [
    "macos/trivalent/update-only-security-components.patch",
    "macos/trivalent/use-on-device-translation-only-when-switched-on.patch",
];

/// The allowlist patches under `patches_dir`, joined in series order.
pub fn read_patches(patches_dir: &std::path::Path) -> Result<String, String> {
    let mut out = String::new();
    for rel in PATCHES {
        let path = patches_dir.join(rel);
        out.push_str(&std::fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))?);
    }
    Ok(out)
}
/// The reviewed decisions, relative to the repository.
pub const REVIEWED: &str = "macos/components.toml";

/// Paths not built for macOS, or not part of the browser.
static SKIP: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(_unittest|_browsertest|_test_util|test_|/test/|fake_|testing|chromeos|/ash/|^ash/|/android/|_android|^ios/|_win\.|/win/)",
    )
    .unwrap_or_else(|e| unreachable!("{e}"))
});

/// Whether a file found by `git grep` should be read.
#[must_use]
pub fn wanted(path: &str) -> bool {
    (path.ends_with(".cc") || path.ends_with(".h")) && !SKIP.is_match(path)
}

/// A component's ID from the SHA-256 of its signing key.
#[must_use]
pub fn id_from_hash(hash: &[u8; 32]) -> String {
    hash[..16].iter().flat_map(|b| [b >> 4, b & 15]).map(|n| char::from(b'a' + n)).collect()
}

/// Whether `id` looks like a component ID.
#[must_use]
pub fn valid_id(id: &str) -> bool {
    id.len() == 32 && id.bytes().all(|b| (b'a'..=b'p').contains(&b))
}

/// Whether `text` implements a component installer policy.
#[must_use]
pub fn is_installer(text: &str) -> bool {
    installer_bodies(text).next().is_some()
}

static GET_HASH: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"GetHash\(\s*std::vector<uint8_t>\s*\*\s*hash\s*\)\s*const\s*(override\s*)?\{")
        .unwrap_or_else(|e| unreachable!("{e}"))
});

/// The bodies of the `GetHash` definitions in `text`.
fn installer_bodies(text: &str) -> impl Iterator<Item = &str> {
    GET_HASH.find_iter(text).filter_map(|m| {
        let open = m.end() - 1;
        let mut depth = 0usize;
        for (i, c) in text[open..].char_indices() {
            match c {
                '{' => depth += 1,
                '}' => {
                    depth -= 1;
                    if depth == 0 {
                        return Some(&text[open..=open + i]);
                    }
                }
                _ => {}
            }
        }
        None
    })
}

static CONSTANT: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\bk[A-Z]\w*").unwrap_or_else(|e| unreachable!("{e}")));

/// The constants the `GetHash` definitions in `text` name.
#[must_use]
pub fn hash_constants(text: &str) -> BTreeSet<String> {
    installer_bodies(text).flat_map(|b| CONSTANT.find_iter(b).map(|m| m.as_str().to_owned())).collect()
}

static NUMBER: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\b(0[xX][0-9a-fA-F]+|\d+)\b").unwrap_or_else(|e| unreachable!("{e}")));

fn bytes(list: &str) -> Option<[u8; 32]> {
    let nums: Vec<u8> = NUMBER
        .find_iter(list)
        .map(|m| {
            let s = m.as_str();
            match s.strip_prefix("0x").or_else(|| s.strip_prefix("0X")) {
                Some(h) => u8::from_str_radix(h, 16).ok(),
                None => s.parse().ok(),
            }
        })
        .collect::<Option<_>>()?;
    nums.try_into().ok()
}

/// The 32-byte value `text` gives `constant`, if it defines it.
#[must_use]
pub fn literal(text: &str, constant: &str) -> Option<[u8; 32]> {
    let re = Regex::new(&format!(r"\b{}\s*(\[\s*\d*\s*\])?\s*=\s*\{{([^}}]*)\}}", regex::escape(constant))).ok()?;
    re.captures_iter(text).find_map(|c| bytes(&c[2]))
}

static HASH_LITERAL: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"\b(k\w*(?:SHA256|Sha256|Sha2Hash|PkHash|PublicKeyHash)\w*)\s*(\[\s*\d*\s*\])?\s*=\s*\{([^}]*)\}")
        .unwrap_or_else(|e| unreachable!("{e}"))
});

/// Every 32-byte key hash `text` defines, by constant name.
#[must_use]
pub fn hash_literals(text: &str) -> Vec<(String, [u8; 32])> {
    HASH_LITERAL.captures_iter(text).filter_map(|c| Some((c[1].to_owned(), bytes(&c[3])?))).collect()
}

/// A component found in a checkout.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Found {
    pub id: String,
    pub constant: String,
    pub file: String,
}

/// What a checkout holds.
#[derive(Debug, Default)]
pub struct Scan {
    pub found: Vec<Found>,
    /// Installer files with no fixed key.
    pub keyless: BTreeSet<String>,
}

impl Scan {
    /// The distinct IDs found.
    #[must_use]
    pub fn ids(&self) -> BTreeSet<&str> {
        self.found.iter().map(|f| f.id.as_str()).collect()
    }
}

/// Reads installer `file`; `lookup` finds a constant `file` names but does
/// not define, as (file, text) pairs to search.
pub fn scan(file: &str, text: &str, lookup: &mut dyn FnMut(&str) -> Vec<(String, String)>, out: &mut Scan) {
    if !is_installer(text) {
        return;
    }
    let mut found = Vec::new();
    for constant in hash_constants(text) {
        let hit = literal(text, &constant)
            .map(|h| (file.to_owned(), h))
            .or_else(|| lookup(&constant).into_iter().find_map(|(f, t)| literal(&t, &constant).map(|h| (f, h))));
        if let Some((f, h)) = hit {
            found.push(Found { id: id_from_hash(&h), constant, file: f });
        }
    }
    if found.is_empty() {
        found = hash_literals(text)
            .into_iter()
            .map(|(constant, h)| Found { id: id_from_hash(&h), constant, file: file.to_owned() })
            .collect();
    }
    if found.is_empty() {
        out.keyless.insert(file.to_owned());
    }
    for f in found {
        if !out.found.iter().any(|g| g.id == f.id) {
            out.found.push(f);
        }
    }
}

/// What the patch does with a component.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Decision {
    /// Security data: checked and updated.
    Allow,
    /// Never checked, downloaded or updated.
    Deny,
    /// Updated while `feature` is on; `default` says whether it starts on.
    Switch,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Component {
    pub id: String,
    pub name: String,
    pub decision: Decision,
    pub reason: String,
    pub feature: Option<String>,
    pub default: Option<SwitchDefault>,
}

/// Whether a switched component's feature starts on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum SwitchDefault {
    On,
    Off,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Keyless {
    pub file: String,
    pub reason: String,
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct ReviewFile {
    #[serde(default)]
    component: Vec<Component>,
    #[serde(default)]
    keyless: Vec<Keyless>,
}

/// `macos/components.toml`.
#[derive(Debug, Default)]
pub struct Reviewed {
    pub components: BTreeMap<String, Component>,
    pub keyless: BTreeMap<String, Keyless>,
}

#[derive(Debug, Error, PartialEq, Eq)]
pub enum ReviewError {
    #[error("{REVIEWED}: {0}")]
    Parse(String),
    #[error("{REVIEWED}: {0:?} is not a component ID (32 letters a-p)")]
    BadId(String),
    #[error("{REVIEWED}: {0} is listed twice")]
    Duplicate(String),
    #[error("{REVIEWED}: {0} needs a reason of a sentence or more")]
    NoReason(String),
    #[error("{REVIEWED}: {0}: a switch component names its feature and default, and only it does")]
    Feature(String),
}

/// Parses `macos/components.toml`.
///
/// # Errors
/// A malformed file, a bad or repeated ID, a missing reason, or a feature on
/// anything but a switch component.
pub fn parse_reviewed(text: &str) -> Result<Reviewed, ReviewError> {
    let file: ReviewFile = toml::from_str(text).map_err(|e| ReviewError::Parse(e.to_string()))?;
    let mut out = Reviewed::default();
    for c in file.component {
        if !valid_id(&c.id) {
            return Err(ReviewError::BadId(c.id));
        }
        if c.reason.trim().len() < 20 {
            return Err(ReviewError::NoReason(c.id));
        }
        let switch = c.decision == Decision::Switch;
        if switch != c.feature.is_some() || switch != c.default.is_some() {
            return Err(ReviewError::Feature(c.id));
        }
        let id = c.id.clone();
        if out.components.insert(id.clone(), c).is_some() {
            return Err(ReviewError::Duplicate(id));
        }
    }
    for k in file.keyless {
        if k.reason.trim().len() < 20 {
            return Err(ReviewError::NoReason(k.file));
        }
        let f = k.file.clone();
        if out.keyless.insert(f.clone(), k).is_some() {
            return Err(ReviewError::Duplicate(f));
        }
    }
    Ok(out)
}

/// The IDs the patch lets update.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Allowlist {
    /// `kSecurityComponents`.
    pub security: BTreeSet<String>,
    /// IDs named on their own, each behind a feature.
    pub switched: BTreeSet<String>,
}

static QUOTED_ID: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#""([a-p]{32})""#).unwrap_or_else(|e| unreachable!("{e}")));
static SWITCHED_ID: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"(?m)^\+constexpr std::string_view k\w+Id = "([a-p]{32})";"#).unwrap_or_else(|e| unreachable!("{e}"))
});

/// Reads the allowlist from the patch's added lines.
#[must_use]
pub fn allowlist(patch: &str) -> Allowlist {
    let mut out = Allowlist::default();
    let mut inside = false;
    for line in patch.lines() {
        if line.starts_with("+constexpr auto kSecurityComponents") {
            inside = true;
        } else if inside && line.starts_with("+});") {
            inside = false;
        } else if inside && line.starts_with('+') {
            out.security.extend(QUOTED_ID.captures_iter(line).map(|c| c[1].to_owned()));
        }
    }
    out.switched.extend(SWITCHED_ID.captures_iter(patch).map(|c| c[1].to_owned()));
    out
}

/// Where the patch and the reviewed decisions disagree.
#[must_use]
pub fn check_patch(reviewed: &Reviewed, list: &Allowlist) -> Vec<String> {
    let want = |d: Decision| -> BTreeSet<String> {
        reviewed.components.values().filter(|c| c.decision == d).map(|c| c.id.clone()).collect()
    };
    let mut problems = Vec::new();
    for (decision, has) in [(Decision::Allow, &list.security), (Decision::Switch, &list.switched)] {
        let want = want(decision);
        for id in want.difference(has) {
            problems.push(format!("{id} is {decision:?} in {REVIEWED} but the patch does not let it update"));
        }
        for id in has.difference(&want) {
            let what = reviewed.components.get(id).map_or("not in", |_| "not marked so in");
            problems.push(format!("{id}: the patch lets it update ({decision:?}) but it is {what} {REVIEWED}"));
        }
    }
    problems
}

/// What a checkout has that the review does not, and the reverse.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Comparison {
    pub unreviewed: Vec<Found>,
    pub stale: Vec<String>,
    pub unreviewed_keyless: Vec<String>,
    pub stale_keyless: Vec<String>,
}

#[must_use]
pub fn compare(scan: &Scan, reviewed: &Reviewed) -> Comparison {
    let ids = scan.ids();
    Comparison {
        unreviewed: scan.found.iter().filter(|f| !reviewed.components.contains_key(&f.id)).cloned().collect(),
        stale: reviewed.components.keys().filter(|id| !ids.contains(id.as_str())).cloned().collect(),
        unreviewed_keyless: scan.keyless.iter().filter(|f| !reviewed.keyless.contains_key(*f)).cloned().collect(),
        stale_keyless: reviewed.keyless.keys().filter(|f| !scan.keyless.contains(*f)).cloned().collect(),
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]
    use super::*;

    /// Chromium 159's CRLSet key hash, and the ID Chrome is known by for it.
    const CRLSET: &str = "constexpr uint8_t kCrlSetPublicKeySHA256[32] = {
    0x75, 0xda, 0xf8, 0xcb, 0x77, 0x68, 0x40, 0x33, 0x65, 0x4c, 0x97,
    0xe5, 0xc5, 0x1b, 0xcd, 0x81, 0x7b, 0x1e, 0xeb, 0x11, 0x2c, 0xe1,
    0xa4, 0x33, 0x8c, 0xf5, 0x72, 0x5e, 0xed, 0xb8, 0x43, 0x97};

void CRLSetPolicy::GetHash(std::vector<uint8_t>* hash) const {
  hash->assign_range(kCrlSetPublicKeySHA256);
}
";

    fn repo() -> std::path::PathBuf {
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
    }

    #[test]
    fn the_id_of_a_key_hash_is_the_one_chrome_uses() {
        let mut s = Scan::default();
        scan("crl_set_component_installer.cc", CRLSET, &mut |_| Vec::new(), &mut s);
        assert_eq!(s.ids().into_iter().collect::<Vec<_>>(), ["hfnkpimlhhgieaddgfemjhofmfblmnib"]);
        assert!(valid_id("hfnkpimlhhgieaddgfemjhofmfblmnib"));
        assert!(!valid_id("hfnkpimlhhgieaddgfemjhofmfblmniz"));
    }

    #[test]
    fn a_constant_defined_elsewhere_is_looked_up() {
        let policy = "void P::GetHash(\n    std::vector<uint8_t>* hash) const {\n  hash->assign(std::begin(kOtherSHA256), std::end(kOtherSHA256));\n}\n";
        let header = CRLSET
            .replace("kCrlSetPublicKeySHA256", "kOtherSHA256")
            .replace("constexpr uint8_t", "inline constexpr std::array<uint8_t, 32>")
            .replace("[32]", "");
        let mut asked = Vec::new();
        let mut s = Scan::default();
        scan(
            "p.cc",
            policy,
            &mut |c| {
                asked.push(c.to_owned());
                vec![("p.h".into(), header.clone())]
            },
            &mut s,
        );
        assert_eq!(asked, ["kOtherSHA256"]);
        assert_eq!(
            s.found,
            [Found {
                id: "hfnkpimlhhgieaddgfemjhofmfblmnib".into(),
                constant: "kOtherSHA256".into(),
                file: "p.h".into()
            }]
        );
    }

    #[test]
    fn a_policy_with_no_fixed_key_is_reported_by_file_and_others_are_ignored() {
        let mut s = Scan::default();
        let keyless = "void P::GetHash(std::vector<uint8_t>* hash) const {\n  hash->assign(config_.hash.begin(), config_.hash.end());\n}\n";
        scan("component_extension_installer.cc", keyless, &mut |_| Vec::new(), &mut s);
        scan(
            "font_description.cc",
            "unsigned FontDescription::GetHash() const { return 1; }",
            &mut |_| Vec::new(),
            &mut s,
        );
        assert!(s.found.is_empty());
        assert_eq!(s.keyless.into_iter().collect::<Vec<_>>(), ["component_extension_installer.cc"]);
    }

    #[test]
    fn a_value_that_is_not_32_bytes_is_not_a_key() {
        assert_eq!(literal("constexpr uint8_t kShortSHA256[] = {1, 2, 3};", "kShortSHA256"), None);
        assert!(hash_literals("constexpr uint8_t kShortSHA256[] = {1, 2, 3};").is_empty());
    }

    #[test]
    fn test_and_other_platform_files_are_not_read() {
        assert!(wanted("chrome/browser/component_updater/crl_set_component_installer.cc"));
        for p in [
            "chrome/browser/component_updater/crl_set_component_installer_unittest.cc",
            "chrome/browser/component_updater/cros_component_installer_chromeos.cc",
            "chrome/browser/ash/foo.cc",
            "chrome/browser/component_updater/foo.py",
        ] {
            assert!(!wanted(p), "{p}");
        }
    }

    fn reviewed(text: &str) -> Reviewed {
        parse_reviewed(text).unwrap()
    }

    const TWO: &str = r#"
[[component]]
id = "hfnkpimlhhgieaddgfemjhofmfblmnib"
name = "CRLSet"
decision = "allow"
reason = "Revoked certificates, pushed faster than a release."

[[component]]
id = "oimompecagnajdejgnnjijobebaeigek"
name = "Widevine"
decision = "switch"
feature = "WidevineComponentUpdates"
default = "on"
reason = "Closed-source DRM module; not security data."
"#;

    #[test]
    fn the_patch_must_let_update_exactly_what_the_review_allows() {
        let r = reviewed(TWO);
        let patch = "+constexpr auto kSecurityComponents = base::MakeFixedFlatSet<std::string_view>({\n+    \"hfnkpimlhhgieaddgfemjhofmfblmnib\",  // CRLSet\n+});\n+constexpr std::string_view kWidevineCdmId = \"oimompecagnajdejgnnjijobebaeigek\";\n";
        assert_eq!(check_patch(&r, &allowlist(patch)), Vec::<String>::new());

        let extra = patch.replace("+});", "+    \"llkgjffcdpffmhiakmfcdcblohccpfmo\",\n+});");
        assert_eq!(check_patch(&r, &allowlist(&extra)).len(), 1);
        let missing = patch.replace("+    \"hfnkpimlhhgieaddgfemjhofmfblmnib\",  // CRLSet\n", "");
        assert_eq!(check_patch(&r, &allowlist(&missing)).len(), 1);
        let no_widevine = patch.lines().filter(|l| !l.contains("kWidevineCdmId")).collect::<Vec<_>>().join("\n");
        assert_eq!(check_patch(&r, &allowlist(&no_widevine)).len(), 1);
    }

    #[test]
    fn a_review_without_reasons_or_with_a_misplaced_feature_is_refused() {
        assert_eq!(
            parse_reviewed(&TWO.replace("Revoked certificates, pushed faster than a release.", "yes")).unwrap_err(),
            ReviewError::NoReason("hfnkpimlhhgieaddgfemjhofmfblmnib".into())
        );
        assert!(matches!(
            parse_reviewed(&TWO.replace("decision = \"switch\"", "decision = \"allow\"")),
            Err(ReviewError::Feature(_))
        ));
        assert!(matches!(
            parse_reviewed(&TWO.replace("hfnkpimlhhgieaddgfemjhofmfblmnib", "oimompecagnajdejgnnjijobebaeigek")),
            Err(ReviewError::Duplicate(_))
        ));
        assert!(matches!(
            parse_reviewed(&TWO.replace("hfnkpimlhhgieaddgfemjhofmfblmnib", "CRLSet")),
            Err(ReviewError::BadId(_))
        ));
    }

    #[test]
    fn components_a_new_chromium_adds_or_drops_are_reported() {
        let r = reviewed(TWO);
        let mut s = Scan::default();
        scan("crl_set_component_installer.cc", CRLSET, &mut |_| Vec::new(), &mut s);
        let fresh = CRLSET.replace("0x75, 0xda", "0x00, 0x00").replace("kCrlSet", "kNew");
        scan("new_component_installer.cc", &fresh, &mut |_| Vec::new(), &mut s);
        s.keyless.insert("lang_pack_installer.cc".into());
        let c = compare(&s, &r);
        assert_eq!(c.unreviewed.iter().map(|f| f.file.as_str()).collect::<Vec<_>>(), ["new_component_installer.cc"]);
        assert_eq!(c.stale, ["oimompecagnajdejgnnjijobebaeigek"]);
        assert_eq!(c.unreviewed_keyless, ["lang_pack_installer.cc"]);
    }

    /// The repository's patch and review agree, and the review allows only
    /// components whose reason is security.
    #[test]
    fn the_repository_patch_lets_update_exactly_the_reviewed_components() {
        let r = parse_reviewed(&std::fs::read_to_string(repo().join(REVIEWED)).unwrap()).unwrap();
        let patch = read_patches(&repo().join("patches")).unwrap();
        let list = allowlist(&patch);
        assert!(!list.security.is_empty(), "the patch's kSecurityComponents is empty or unreadable");
        assert_eq!(check_patch(&r, &list), Vec::<String>::new());
        let crlset = &r.components["hfnkpimlhhgieaddgfemjhofmfblmnib"];
        assert_eq!(crlset.decision, Decision::Allow, "CRLSet must keep updating");
        let filter = &r.components["gcmjkmgdlgnkkcocmoeiminaijmmjnii"];
        assert_eq!(filter.decision, Decision::Deny, "Google's ruleset would only replace Trivalent's");
        // The feature the patch adds is the one the review names, with the
        // default it records.
        for c in r.components.values().filter(|c| c.decision == Decision::Switch) {
            let f = c.feature.as_deref().unwrap();
            let default = match c.default.unwrap() {
                SwitchDefault::On => "ENABLED",
                SwitchDefault::Off => "DISABLED",
            };
            assert!(patch.contains(&format!("+BASE_FEATURE(k{f}, base::FEATURE_{default}_BY_DEFAULT);")), "{f}");
        }
        // Widevine downloads unless the user switches it off.
        let widevine = &r.components["oimompecagnajdejgnnjijobebaeigek"];
        assert_eq!((widevine.decision, widevine.default), (Decision::Switch, Some(SwitchDefault::On)));
        // TranslateKit is a switch, on by default; nothing downloads until a
        // page is first translated.
        let translate_kit = &r.components["lbimbicckdokpoicboneldipejkhjgdg"];
        assert_eq!((translate_kit.decision, translate_kit.default), (Decision::Switch, Some(SwitchDefault::On)));
    }
}
