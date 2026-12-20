//! macOS identifiers that the Linux patch series leaves as Chromium's.
//!
//! The Linux patches rename the product in `BRANDING` but keep
//! `MAC_BUNDLE_ID=org.chromium.Chromium`, and the Keychain item names in
//! `keychain_password_mac.mm` are unchanged. On macOS that matters:
//!
//! * The bundle ID names the managed-preferences domain Chromium reads policy
//!   from, so Chromium's policy would apply to Trivalent too, and
//!   LaunchServices would treat the two apps as one.
//! * The Keychain item "Chromium Safe Storage" holds the key that encrypts
//!   cookies and saved passwords, so Trivalent would share it with Chromium.
//!
//! Each edit must match exactly once. Otherwise upstream moved the code and
//! the build stops rather than ship Chromium's identifiers.

use std::fs;
use std::path::Path;

use crate::{Error, io_err};

/// The macOS bundle ID, from [`tantalum_patchset::product`].
pub const BUNDLE_ID: &str = tantalum_patchset::product::BUNDLE_ID;

/// One exact-match source edit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SourceEdit {
    /// Path relative to Chromium's `src/`.
    pub path: &'static str,
    pub find: &'static str,
    pub replace: &'static str,
    pub why: &'static str,
}

/// Every macOS branding edit, in application order.
pub const EDITS: &[SourceEdit] = &[
    SourceEdit {
        path: "chrome/app/theme/chromium/BRANDING",
        find: "COMPANY_FULLNAME=The Trivalent Authors\n",
        replace: "COMPANY_FULLNAME=The Tantalum Authors\n",
        why: "Tantalum's own company name, shown in the app's copyright and Info.plist",
    },
    SourceEdit {
        path: "chrome/app/theme/chromium/BRANDING",
        find: "COMPANY_SHORTNAME=The Trivalent Authors\n",
        replace: "COMPANY_SHORTNAME=The Tantalum Authors\n",
        why: "short form of the same",
    },
    SourceEdit {
        path: "chrome/app/theme/chromium/BRANDING",
        find: "PRODUCT_FULLNAME=Trivalent\n",
        replace: "PRODUCT_FULLNAME=Tantalum\n",
        why: "names the app, its framework and helpers",
    },
    SourceEdit {
        path: "chrome/app/theme/chromium/BRANDING",
        find: "PRODUCT_SHORTNAME=Trivalent\n",
        replace: "PRODUCT_SHORTNAME=Tantalum\n",
        why: "short form of the product name",
    },
    SourceEdit {
        path: "chrome/app/theme/chromium/BRANDING",
        find: "PRODUCT_INSTALLER_FULLNAME=Trivalent Installer\n",
        replace: "PRODUCT_INSTALLER_FULLNAME=Tantalum Installer\n",
        why: "installer name (unused on macOS, kept consistent)",
    },
    SourceEdit {
        path: "chrome/app/theme/chromium/BRANDING",
        find: "PRODUCT_INSTALLER_SHORTNAME=Trivalent Installer\n",
        replace: "PRODUCT_INSTALLER_SHORTNAME=Tantalum Installer\n",
        why: "installer name (unused on macOS, kept consistent)",
    },
    SourceEdit {
        path: "chrome/app/theme/chromium/BRANDING",
        find: "COPYRIGHT=Copyright @LASTCHANGE_YEAR@ The Trivalent Authors. All rights reserved.\n",
        replace: "COPYRIGHT=Copyright @LASTCHANGE_YEAR@ The Tantalum Authors. All rights reserved.\n",
        why: "the app's own copyright line; the About page keeps Trivalent's and Chromium's",
    },
    SourceEdit {
        path: "chrome/app/theme/chromium/BRANDING",
        find: "MAC_BUNDLE_ID=org.chromium.Chromium\n",
        replace: "MAC_BUNDLE_ID=io.github.cameronaaron.Tantalum\n",
        why: "separates Tantalum's policy domain, preferences and LaunchServices identity from Chromium's and Trivalent's",
    },
    SourceEdit {
        path: "components/os_crypt/common/keychain_password_mac.mm",
        find: "const char kDefaultServiceName[] = \"Chromium Safe Storage\";",
        replace: "const char kDefaultServiceName[] = \"Tantalum Safe Storage\";",
        why: "gives Tantalum its own Keychain item for the cookie/password encryption key",
    },
    SourceEdit {
        path: "components/os_crypt/common/keychain_password_mac.mm",
        find: "const char kDefaultAccountName[] = \"Chromium\";",
        replace: "const char kDefaultAccountName[] = \"Tantalum\";",
        why: "account name of the same Keychain item",
    },
];

/// Applies `edit` to `text`, requiring exactly one match.
///
/// # Errors
/// [`Error::EditMismatch`] unless `edit.find` occurs exactly once.
pub fn apply_to_text(edit: &SourceEdit, text: &str, path: &Path) -> Result<String, Error> {
    let found = text.matches(edit.find).count();
    if found != 1 {
        return Err(Error::EditMismatch { path: path.to_path_buf(), needle: edit.find.to_owned(), found });
    }
    Ok(text.replacen(edit.find, edit.replace, 1))
}

/// Applies every edit in [`EDITS`] under `src_root`. Idempotent: an edit whose
/// replacement is already present (and whose original is gone) counts as done.
///
/// # Errors
/// Fails on I/O errors or when an edit does not match exactly once.
pub fn apply_all(src_root: &Path) -> Result<Vec<&'static SourceEdit>, Error> {
    let mut applied = Vec::new();
    for edit in EDITS {
        let path = src_root.join(edit.path);
        let text = fs::read_to_string(&path).map_err(io_err(&path))?;
        if !text.contains(edit.find) && text.matches(edit.replace).count() == 1 {
            continue;
        }
        let new = apply_to_text(edit, &text, &path)?;
        fs::write(&path, new).map_err(io_err(&path))?;
        applied.push(edit);
    }
    Ok(applied)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tantalum_patchset::product;

    /// The upstream text as of Chromium main, December 2026.
    const KEYCHAIN_UPSTREAM: &str = r#"#if BUILDFLAG(GOOGLE_CHROME_BRANDING)
const char kDefaultServiceName[] = "Chrome Safe Storage";
const char kDefaultAccountName[] = "Chrome";
#else
const char kDefaultServiceName[] = "Chromium Safe Storage";
const char kDefaultAccountName[] = "Chromium";
#endif
"#;

    /// BRANDING after trivalent-code-references.patch (Chromium 159).
    const BRANDING_PATCHED: &str = "COMPANY_FULLNAME=The Trivalent Authors
COMPANY_SHORTNAME=The Trivalent Authors
PRODUCT_FULLNAME=Trivalent
PRODUCT_SHORTNAME=Trivalent
PRODUCT_INSTALLER_FULLNAME=Trivalent Installer
PRODUCT_INSTALLER_SHORTNAME=Trivalent Installer
COPYRIGHT=Copyright @LASTCHANGE_YEAR@ The Trivalent Authors. All rights reserved.
MAC_BUNDLE_ID=org.chromium.Chromium
MAC_CREATOR_CODE=Cr24
MAC_TEAM_ID=
";

    fn tree() -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        let b = dir.path().join("chrome/app/theme/chromium");
        fs::create_dir_all(&b).unwrap();
        fs::write(b.join("BRANDING"), BRANDING_PATCHED).unwrap();
        let k = dir.path().join("components/os_crypt/common");
        fs::create_dir_all(&k).unwrap();
        fs::write(k.join("keychain_password_mac.mm"), KEYCHAIN_UPSTREAM).unwrap();
        dir
    }

    #[test]
    fn every_chromium_identifier_is_replaced_and_google_branding_kept() {
        let dir = tree();
        assert_eq!(apply_all(dir.path()).unwrap().len(), EDITS.len());
        let branding = fs::read_to_string(dir.path().join("chrome/app/theme/chromium/BRANDING")).unwrap();
        assert!(branding.contains(&format!("MAC_BUNDLE_ID={BUNDLE_ID}\n")));
        assert!(branding.contains(&format!("PRODUCT_FULLNAME={}\n", product::NAME)));
        assert!(branding.contains(&format!("COMPANY_FULLNAME={}\n", product::AUTHORS)));
        assert!(!branding.contains("org.chromium") && !branding.contains("Trivalent"), "{branding}");
        let keychain =
            fs::read_to_string(dir.path().join("components/os_crypt/common/keychain_password_mac.mm")).unwrap();
        assert!(keychain.contains(&format!("\"{}\"", product::KEYCHAIN_SERVICE)));
        assert!(keychain.contains(&format!("kDefaultAccountName[] = \"{}\"", product::KEYCHAIN_ACCOUNT)));
        assert!(!keychain.contains("Chromium"));
        assert!(keychain.contains("\"Chrome Safe Storage\""), "the Google-branded branch is left alone");
    }

    #[test]
    fn applying_twice_is_a_no_op() {
        let dir = tree();
        apply_all(dir.path()).unwrap();
        assert!(apply_all(dir.path()).unwrap().is_empty());
    }

    #[test]
    fn an_upstream_change_stops_the_build() {
        let dir = tree();
        let k = dir.path().join("components/os_crypt/common/keychain_password_mac.mm");
        fs::write(&k, "constexpr char kServiceName[] = \"Chromium Safe Storage\";").unwrap();
        assert!(matches!(apply_all(dir.path()), Err(Error::EditMismatch { found: 0, .. })));
    }

    #[test]
    fn a_duplicated_needle_is_refused() {
        let edit = &EDITS[0];
        let text = format!("{}{}", edit.find, edit.find);
        assert!(matches!(apply_to_text(edit, &text, Path::new("x")), Err(Error::EditMismatch { found: 2, .. })));
    }

    /// The literals in [`EDITS`] spell the same names as `product`.
    #[test]
    fn the_edits_write_the_product_names() {
        let all: String = EDITS.iter().map(|e| e.replace).collect();
        for name in [BUNDLE_ID, product::AUTHORS, product::KEYCHAIN_SERVICE] {
            assert!(all.contains(name), "{name}");
        }
        for e in EDITS {
            assert!(!e.replace.contains("Trivalent") && !e.replace.contains("Chromium"), "{}", e.replace);
        }
    }
}
