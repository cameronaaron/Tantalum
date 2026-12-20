//! The product's names, identifiers and addresses, in one place.
//!
//! The macOS app is Tantalum, a modified Trivalent. The patch series, its
//! directory names and the Linux RPM keep Trivalent's names so that Trivalent's
//! changes keep merging. Everything the macOS app shows or registers with macOS
//! takes its name from here.
//!
//! Each constant is a literal, so it can be used in constant expressions. The
//! tests below check them against [`NAME`].

/// The product name, written in place of Chromium's in the app.
pub const NAME: &str = "Tantalum";

/// Who the app's own copyright and company fields name.
pub const AUTHORS: &str = "The Tantalum Authors";

/// The macOS bundle ID, used as the policy and preferences domain and as the
/// LaunchServices identity. It differs from Chromium's and Trivalent's, so
/// their policy and settings do not apply to Tantalum.
pub const BUNDLE_ID: &str = "io.github.cameronaaron.Tantalum";

/// Bundle ID of the settings app.
pub const CONTROL_BUNDLE_ID: &str = "io.github.cameronaaron.Tantalum.Control";

/// Name of the settings app.
pub const CONTROL_NAME: &str = "Tantalum Control";

/// Where the source code is published. The licence notice in the app
/// (`SOURCE.txt`) names the exact commit; this is the project's home.
pub const REPOSITORY: &str = "https://github.com/cameronaaron/Tantalum";

/// Where users report problems with Tantalum.
pub const ISSUES: &str = "https://github.com/cameronaaron/Tantalum/issues";

/// The project Tantalum is a modified version of, and where its source is.
pub const UPSTREAM_NAME: &str = "Trivalent";
pub const UPSTREAM_REPOSITORY: &str = "https://github.com/secureblue/Trivalent";

/// The app bundle's file name and its main executable (the launcher).
pub const APP_BUNDLE: &str = "Tantalum.app";
pub const MAIN_EXECUTABLE: &str = "Tantalum";
/// The real browser executable, which the launcher starts.
pub const BROWSER_EXECUTABLE: &str = "Tantalum Browser";
/// Chromium's framework inside the bundle, named from `PRODUCT_FULLNAME`.
pub const FRAMEWORK: &str = "Tantalum Framework";

/// The profile directory under `~/Library/Application Support`.
pub const PROFILE_DIR_NAME: &str = "Tantalum";

/// The Keychain item that holds the key for cookies and saved passwords.
pub const KEYCHAIN_SERVICE: &str = "Tantalum Safe Storage";
pub const KEYCHAIN_ACCOUNT: &str = "Tantalum";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_shown_name_is_the_product_name() {
        for (what, value) in [
            ("AUTHORS", AUTHORS),
            ("CONTROL_NAME", CONTROL_NAME),
            ("APP_BUNDLE", APP_BUNDLE),
            ("MAIN_EXECUTABLE", MAIN_EXECUTABLE),
            ("BROWSER_EXECUTABLE", BROWSER_EXECUTABLE),
            ("FRAMEWORK", FRAMEWORK),
            ("PROFILE_DIR_NAME", PROFILE_DIR_NAME),
            ("KEYCHAIN_SERVICE", KEYCHAIN_SERVICE),
            ("KEYCHAIN_ACCOUNT", KEYCHAIN_ACCOUNT),
        ] {
            assert!(value.contains(NAME), "{what} = {value:?}");
            assert!(!value.contains(UPSTREAM_NAME) && !value.contains("Chrom"), "{what} = {value:?}");
        }
        assert_eq!(APP_BUNDLE, format!("{NAME}.app"));
        assert_eq!(BROWSER_EXECUTABLE, format!("{MAIN_EXECUTABLE} Browser"));
        assert_eq!(FRAMEWORK, format!("{NAME} Framework"));
    }

    #[test]
    fn identifiers_are_ours_not_upstreams() {
        assert!(BUNDLE_ID.ends_with(&format!(".{NAME}")), "{BUNDLE_ID}");
        assert!(CONTROL_BUNDLE_ID.starts_with(&format!("{BUNDLE_ID}.")), "{CONTROL_BUNDLE_ID}");
        for id in [BUNDLE_ID, CONTROL_BUNDLE_ID] {
            assert!(!id.contains("secureblue") && !id.contains("chromium") && !id.contains("google"), "{id}");
        }
        assert!(ISSUES.starts_with(REPOSITORY));
        assert!(REPOSITORY.ends_with(&format!("/{NAME}")));
        assert_ne!(REPOSITORY, UPSTREAM_REPOSITORY);
    }
}
