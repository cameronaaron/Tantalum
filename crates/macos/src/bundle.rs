//! Turns the `Tantalum.app` that `ninja` builds into the shipped bundle.
//!
//! The launcher goes in front, macOS identifiers are fixed, and every
//! executable is signed inside-out with the hardened runtime.

use std::fs;
use std::path::{Path, PathBuf};

use plist::Value;
use thiserror::Error;

use crate::entitlements::Profile;

/// Name the build gives the app's main executable (`PRODUCT_FULLNAME`).
pub const MAIN_EXECUTABLE: &str = tantalum_patchset::product::MAIN_EXECUTABLE;
/// Where the real Chromium executable goes once the launcher takes its place.
/// Must match `BROWSER_EXECUTABLE` in the launcher.
pub const BROWSER_EXECUTABLE: &str = tantalum_patchset::product::BROWSER_EXECUTABLE;
/// Profile directory name under `~/Library/Application Support`.
pub const PRODUCT_DIR_NAME: &str = tantalum_patchset::product::PROFILE_DIR_NAME;

#[derive(Debug, Error)]
pub enum BundleError {
    #[error("{path}: {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("{path}: {message}")]
    Plist { path: PathBuf, message: String },
    #[error("{0}: unexpected Info.plist value: {1}")]
    Unexpected(PathBuf, String),
    #[error("helper {0} is not a known kind; review its entitlements and add it to `helper_profile`")]
    UnknownHelper(String),
    #[error(
        "{0}: {1}; macOS would show Chromium's icon, is patches/macos/trivalent/use-own-icon-not-chromium-catalog.patch applied?"
    )]
    ForeignIcon(PathBuf, String),
    #[error("{0}: {1}; the app must carry Tantalum's names and IDs, not Chromium's or Trivalent's")]
    ForeignIdentity(PathBuf, String),
    #[error(
        "{0} was built before the current {1}; run `cargo build --release -p tantalum-launcher -p tantalum-build` and package again"
    )]
    StaleLauncher(PathBuf, String),
}

fn io(path: &Path) -> impl FnOnce(std::io::Error) -> BundleError + '_ {
    move |source| BundleError::Io { path: path.to_path_buf(), source }
}

/// Adds `CrProductDirName` and checks `CFBundleExecutable` and the bundle ID.
///
/// Chromium names the profile directory from `CrProductDirName`. Without it a
/// Chromium-branded build shares `~/Library/Application Support/Chromium` with
/// an installed Chromium.
///
/// # Errors
/// Fails if the plist cannot be read or written, or its executable or bundle
/// ID is not what the branding step produces.
pub fn edit_info_plist(path: &Path, bundle_id: &str) -> Result<(), BundleError> {
    let mut value =
        Value::from_file(path).map_err(|e| BundleError::Plist { path: path.to_path_buf(), message: e.to_string() })?;
    let dict = value
        .as_dictionary_mut()
        .ok_or_else(|| BundleError::Unexpected(path.to_path_buf(), "top level is not a dictionary".into()))?;
    let exe = dict.get("CFBundleExecutable").and_then(Value::as_string).unwrap_or("");
    if exe != MAIN_EXECUTABLE {
        return Err(BundleError::Unexpected(path.to_path_buf(), format!("CFBundleExecutable is {exe:?}")));
    }
    let id = dict.get("CFBundleIdentifier").and_then(Value::as_string).unwrap_or("");
    if id != bundle_id {
        return Err(BundleError::Unexpected(
            path.to_path_buf(),
            format!("CFBundleIdentifier is {id:?}, expected {bundle_id:?}; did the brand step run before the build?"),
        ));
    }
    dict.insert("CrProductDirName".into(), Value::String(PRODUCT_DIR_NAME.into()));
    value.to_file_xml(path).map_err(|e| BundleError::Plist { path: path.to_path_buf(), message: e.to_string() })
}

/// Moves the built main executable aside and installs the launcher in its
/// place. Idempotent.
///
/// # Errors
/// I/O errors.
pub fn install_launcher(app: &Path, launcher: &Path) -> Result<(), BundleError> {
    let macos = app.join("Contents/MacOS");
    let main = macos.join(MAIN_EXECUTABLE);
    let browser = macos.join(BROWSER_EXECUTABLE);
    if !browser.exists() {
        fs::rename(&main, &browser).map_err(io(&main))?;
    }
    fs::copy(launcher, &main).map_err(io(&main))?;
    Ok(())
}

/// Repository files the launcher embeds with `include_str!`, directly or
/// through `tantalum-patchset`. [`check_launcher_embeds`] checks all of them.
pub const LAUNCHER_EMBEDS: [&str; 4] =
    ["macos/settings.toml", "macos/update-public-key.txt", "macos/features.toml", "macos/patches.toml"];

/// Checks that the launcher binary embeds each file in [`LAUNCHER_EMBEDS`]
/// byte for byte. A launcher left over from an earlier `cargo build` would
/// otherwise ship old labels or an old key without a word.
///
/// # Errors
/// [`BundleError::StaleLauncher`] naming the first file it lacks, or an
/// I/O error.
pub fn check_launcher_embeds(launcher: &Path, embeds: &[(&str, &[u8])]) -> Result<(), BundleError> {
    let binary = fs::read(launcher).map_err(io(launcher))?;
    for (name, bytes) in embeds {
        if !contains(&binary, bytes) {
            return Err(BundleError::StaleLauncher(launcher.to_path_buf(), (*name).to_string()));
        }
    }
    Ok(())
}

fn contains(haystack: &[u8], needle: &[u8]) -> bool {
    let Some(&first) = needle.first() else { return true };
    haystack
        .iter()
        .enumerate()
        .filter(|&(_, &b)| b == first)
        .any(|(i, _)| haystack.get(i..i + needle.len()) == Some(needle))
}

/// Every `.app` bundle in `app`, itself included, without following links
/// (a framework's `Versions/Current` would list its helpers twice).
fn app_bundles(app: &Path) -> Result<Vec<PathBuf>, BundleError> {
    let mut out = vec![app.to_path_buf()];
    let mut stack = vec![app.to_path_buf()];
    while let Some(dir) = stack.pop() {
        for child in sorted_children(&dir)? {
            let meta = fs::symlink_metadata(&child).map_err(io(&child))?;
            if !meta.is_dir() {
                continue;
            }
            if child.extension().is_some_and(|e| e == "app") {
                out.push(child.clone());
            }
            stack.push(child);
        }
    }
    Ok(out)
}

/// Checks that the bundle shows the brand's icon (`app.icns`), not Chromium's.
/// No bundle may carry Chromium's `Assets.car` or name an entry in it with
/// `CFBundleIconName`, which macOS prefers over `CFBundleIconFile`.
///
/// # Errors
/// [`BundleError::ForeignIcon`] naming the first offending bundle, or an
/// I/O or plist error.
pub fn check_icon(app: &Path) -> Result<(), BundleError> {
    let icns = app.join("Contents/Resources/app.icns");
    if !icns.is_file() {
        return Err(BundleError::ForeignIcon(icns, "missing".into()));
    }
    for bundle in app_bundles(app)? {
        let car = bundle.join("Contents/Resources/Assets.car");
        if car.exists() {
            return Err(BundleError::ForeignIcon(car, "asset catalog present".into()));
        }
        let plist = bundle.join("Contents/Info.plist");
        if !plist.exists() {
            continue;
        }
        let value =
            Value::from_file(&plist).map_err(|e| BundleError::Plist { path: plist.clone(), message: e.to_string() })?;
        if value.as_dictionary().is_some_and(|d| d.contains_key("CFBundleIconName")) {
            return Err(BundleError::ForeignIcon(plist, "sets CFBundleIconName".into()));
        }
    }
    Ok(())
}

/// Words that must not name the app or any part of it.
const FOREIGN_NAMES: &[&str] = &["Trivalent", "trivalent", "Chromium", "secureblue", "org.chromium"];

/// Checks that every file, directory, bundle name, display name, executable,
/// product directory and bundle ID in the app is Tantalum's, with no Chromium
/// or Trivalent names left. A rename that misses a place fails here instead
/// of shipping a half-renamed app.
///
/// # Errors
/// [`BundleError::ForeignIdentity`] naming the first offender, or an I/O or
/// plist error.
pub fn check_identity(app: &Path) -> Result<(), BundleError> {
    let foreign = |text: &str| FOREIGN_NAMES.iter().find(|n| text.contains(**n)).copied();
    let mut stack = vec![app.to_path_buf()];
    while let Some(dir) = stack.pop() {
        if let Some(name) = dir.file_name().and_then(|n| n.to_str())
            && let Some(bad) = foreign(name)
        {
            return Err(BundleError::ForeignIdentity(dir.clone(), format!("its name contains {bad:?}")));
        }
        if !fs::symlink_metadata(&dir).map_err(io(&dir))?.is_dir() {
            continue;
        }
        // Licences and third-party notices name the projects they credit.
        if dir.ends_with("Resources/Licenses") {
            continue;
        }
        stack.extend(sorted_children(&dir)?);
    }
    for bundle in app_bundles(app)? {
        let plist = bundle.join("Contents/Info.plist");
        if !plist.exists() {
            continue;
        }
        let value =
            Value::from_file(&plist).map_err(|e| BundleError::Plist { path: plist.clone(), message: e.to_string() })?;
        let Some(dict) = value.as_dictionary() else { continue };
        for key in ["CFBundleName", "CFBundleDisplayName", "CFBundleExecutable", "CrProductDirName"] {
            if let Some(v) = dict.get(key).and_then(Value::as_string)
                && let Some(bad) = foreign(v)
            {
                return Err(BundleError::ForeignIdentity(plist, format!("{key} {v:?} contains {bad:?}")));
            }
        }
        if let Some(id) = dict.get("CFBundleIdentifier").and_then(Value::as_string)
            && id != tantalum_patchset::product::BUNDLE_ID
            && !id.starts_with(&format!("{}.", tantalum_patchset::product::BUNDLE_ID))
        {
            return Err(BundleError::ForeignIdentity(
                plist,
                format!("CFBundleIdentifier {id:?} is not under {}", tantalum_patchset::product::BUNDLE_ID),
            ));
        }
    }
    Ok(())
}

/// The signing profile for a helper app, by bundle name. Chromium 159 also
/// builds an "Aperitif" twin of each helper; upstream signs each twin with the
/// profile of the helper it mirrors.
///
/// # Errors
/// [`BundleError::UnknownHelper`] for a helper kind not reviewed here, so a
/// new kind cannot ship with a guessed profile.
pub fn helper_profile(helper_app_name: &str) -> Result<Profile, BundleError> {
    let kind = helper_app_name
        .strip_suffix(".app")
        .and_then(|n| n.split_once(" Helper"))
        .map(|(_, rest)| rest.trim())
        .ok_or_else(|| BundleError::UnknownHelper(helper_app_name.into()))?;
    let kind = match kind.strip_prefix("(Aperitif") {
        Some(")") => "",
        Some(rest) => rest.strip_prefix(' ').map_or(kind, |r| r),
        None => kind.strip_prefix('(').unwrap_or(kind),
    };
    match kind {
        "Renderer)" => Ok(Profile::Renderer),
        "GPU)" => Ok(Profile::Gpu),
        "" | "Alerts)" => Ok(Profile::Helper),
        _ => Err(BundleError::UnknownHelper(helper_app_name.into())),
    }
}

/// One `codesign` invocation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SignStep {
    pub path: PathBuf,
    pub profile: Profile,
}

fn is_macho_candidate(path: &Path) -> bool {
    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
    name.ends_with(".dylib") || name.ends_with(".so")
}

fn sorted_children(dir: &Path) -> Result<Vec<PathBuf>, BundleError> {
    let mut v: Vec<PathBuf> = match fs::read_dir(dir) {
        Ok(rd) => rd.flatten().map(|e| e.path()).collect(),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Vec::new(),
        Err(e) => return Err(BundleError::Io { path: dir.to_path_buf(), source: e }),
    };
    v.sort();
    Ok(v)
}

/// Plans signing inside-out: framework libraries and helper tools, helper
/// apps, the framework, the browser executable, then the app itself.
///
/// # Errors
/// I/O errors, or a helper of unknown kind.
pub fn sign_plan(app: &Path) -> Result<Vec<SignStep>, BundleError> {
    let mut steps = Vec::new();
    let frameworks = app.join("Contents/Frameworks");
    for fw in sorted_children(&frameworks)?.into_iter().filter(|p| p.extension().is_some_and(|e| e == "framework")) {
        let version_root = fw.join("Versions/Current");
        let root = if version_root.exists() { version_root } else { fw.clone() };
        for lib in sorted_children(&root.join("Libraries"))? {
            if is_macho_candidate(&lib) {
                steps.push(SignStep { path: lib, profile: Profile::Library });
            }
        }
        let helpers = sorted_children(&root.join("Helpers"))?;
        for tool in helpers.iter().filter(|p| p.is_file()) {
            steps.push(SignStep { path: tool.clone(), profile: Profile::Helper });
        }
        for helper in helpers.iter().filter(|p| p.extension().is_some_and(|e| e == "app")) {
            let name = helper.file_name().and_then(|n| n.to_str()).unwrap_or("");
            steps.push(SignStep { path: helper.clone(), profile: helper_profile(name)? });
        }
        steps.push(SignStep { path: fw, profile: Profile::Library });
    }
    steps.push(SignStep { path: app.join("Contents/MacOS").join(BROWSER_EXECUTABLE), profile: Profile::Browser });
    steps.push(SignStep { path: app.to_path_buf(), profile: Profile::Browser });
    Ok(steps)
}

/// Arguments for `codesign` for one step. `entitlements` is the path the
/// caller wrote the profile's plist to, if it has one.
#[must_use]
pub fn codesign_args(step: &SignStep, identity: &str, entitlements: Option<&Path>) -> Vec<std::ffi::OsString> {
    let mut a: Vec<std::ffi::OsString> =
        vec!["--force".into(), "--options".into(), "runtime".into(), "--sign".into(), identity.into()];
    // Ad-hoc signatures cannot carry a secure timestamp.
    a.push(if identity == "-" { "--timestamp=none".into() } else { "--timestamp".into() });
    if let Some(e) = entitlements {
        a.push("--entitlements".into());
        a.push(e.as_os_str().to_owned());
    }
    a.push(step.path.as_os_str().to_owned());
    a
}

#[cfg(test)]
mod tests {

    /// Every non-test `include_str!` of a repository file in the launcher's
    /// crates must be in [`LAUNCHER_EMBEDS`], so new files get the check too.
    #[test]
    fn launcher_embeds_lists_every_embedded_repository_file() {
        let crates = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
        let mut found = std::collections::BTreeSet::new();
        for krate in ["launcher", "patchset", "import"] {
            let src = crates.join(krate).join("src");
            for entry in fs::read_dir(&src).unwrap() {
                let path = entry.unwrap().path();
                if path.extension().is_none_or(|e| e != "rs") {
                    continue;
                }
                let text = fs::read_to_string(&path).unwrap();
                // Test modules come last in these files; what follows is test-only.
                let live = text.split("#[cfg(test)]").next().unwrap_or("");
                for piece in live.split("include_str!(\"").skip(1) {
                    let rel = piece.split('"').next().unwrap();
                    let rel = rel.trim_start_matches("../").to_owned();
                    found.insert(rel);
                }
            }
        }
        let listed: std::collections::BTreeSet<String> = LAUNCHER_EMBEDS.iter().map(|s| (*s).to_owned()).collect();
        assert_eq!(found, listed);
    }
    use super::*;
    use crate::entitlements::{ALLOW_JIT, HARDENED_PROCESS, Policy, RendererJit};

    fn fake_app(root: &Path) -> PathBuf {
        let app = root.join("Tantalum.app");
        let v = app.join("Contents/Frameworks/Tantalum Framework.framework/Versions/160.0.8195.45");
        for d in [
            "Libraries",
            "Helpers/Tantalum Helper.app",
            "Helpers/Tantalum Helper (GPU).app",
            "Helpers/Tantalum Helper (Renderer).app",
            "Helpers/Tantalum Helper (Alerts).app",
        ] {
            fs::create_dir_all(v.join(d)).unwrap();
        }
        fs::write(v.join("Libraries/libEGL.dylib"), b"").unwrap();
        fs::write(v.join("Libraries/libGLESv2.dylib"), b"").unwrap();
        fs::write(v.join("Helpers/chrome_crashpad_handler"), b"").unwrap();
        std::os::unix::fs::symlink(
            "160.0.8195.45",
            app.join("Contents/Frameworks/Tantalum Framework.framework/Versions/Current"),
        )
        .unwrap();
        fs::create_dir_all(app.join("Contents/MacOS")).unwrap();
        fs::write(app.join("Contents/MacOS/Tantalum"), b"chromium").unwrap();
        app
    }

    fn write_plist(path: &Path, icon_name: bool) {
        let mut d = plist::Dictionary::new();
        d.insert("CFBundleIconFile".into(), Value::String("app.icns".into()));
        if icon_name {
            d.insert("CFBundleIconName".into(), Value::String("AppIcon".into()));
        }
        Value::Dictionary(d).to_file_xml(path).unwrap();
    }

    /// The bundle as the patched build lays it out: `app.icns` only.
    fn app_with_icons(root: &Path) -> PathBuf {
        let app = fake_app(root);
        let alerts = app.join(
            "Contents/Frameworks/Tantalum Framework.framework/Versions/160.0.8195.45/Helpers/Tantalum Helper (Alerts).app",
        );
        for b in [&app, &alerts] {
            fs::create_dir_all(b.join("Contents/Resources")).unwrap();
            fs::write(b.join("Contents/Resources/app.icns"), b"icns").unwrap();
            write_plist(&b.join("Contents/Info.plist"), false);
        }
        app
    }

    fn write_identity_plist(path: &Path, name: &str, id: &str) {
        let mut d = plist::Dictionary::new();
        for key in ["CFBundleName", "CFBundleDisplayName", "CFBundleExecutable"] {
            d.insert(key.into(), Value::String(name.into()));
        }
        d.insert("CFBundleIdentifier".into(), Value::String(id.into()));
        Value::Dictionary(d).to_file_xml(path).unwrap();
    }

    #[test]
    fn only_a_wholly_tantalum_bundle_passes_the_identity_check() {
        use tantalum_patchset::product::BUNDLE_ID;
        let dir = tempfile::tempdir().unwrap();
        let ok = dir.path().join("ok");
        let app = ok.join("Tantalum.app");
        let helper =
            app.join("Contents/Frameworks/Tantalum Framework.framework/Versions/1/Helpers/Tantalum Helper.app");
        fs::create_dir_all(helper.join("Contents")).unwrap();
        fs::create_dir_all(app.join("Contents/Resources/Licenses/Trivalent")).unwrap();
        fs::write(app.join("Contents/Resources/Licenses/Trivalent/LICENSE"), "credit").unwrap();
        write_identity_plist(&app.join("Contents/Info.plist"), "Tantalum", BUNDLE_ID);
        write_identity_plist(&helper.join("Contents/Info.plist"), "Tantalum Helper", &format!("{BUNDLE_ID}.helper"));
        check_identity(&app).unwrap();

        write_identity_plist(&helper.join("Contents/Info.plist"), "Tantalum Helper", "dev.secureblue.Trivalent.helper");
        assert!(matches!(check_identity(&app), Err(BundleError::ForeignIdentity(p, _)) if p.starts_with(&helper)));
        write_identity_plist(&helper.join("Contents/Info.plist"), "Chromium Helper", &format!("{BUNDLE_ID}.helper"));
        assert!(check_identity(&app).is_err());
        write_identity_plist(&helper.join("Contents/Info.plist"), "Tantalum Helper", &format!("{BUNDLE_ID}x.helper"));
        assert!(check_identity(&app).is_err(), "a look-alike prefix is not ours");
        write_identity_plist(&helper.join("Contents/Info.plist"), "Tantalum Helper", &format!("{BUNDLE_ID}.helper"));
        fs::write(app.join("Contents/Resources/Chromium Logo.png"), "x").unwrap();
        assert!(check_identity(&app).is_err());
        fs::remove_file(app.join("Contents/Resources/Chromium Logo.png")).unwrap();
        check_identity(&app).unwrap();
        // A helper still named after Trivalent, as a missed BRANDING edit leaves it.
        let old = helper.with_file_name("Trivalent Helper.app");
        fs::rename(&helper, &old).unwrap();
        assert!(matches!(check_identity(&app), Err(BundleError::ForeignIdentity(p, _)) if p == old));
    }

    #[test]
    fn only_trivalents_icns_passes_the_icon_check() {
        let dir = tempfile::tempdir().unwrap();
        let app = app_with_icons(dir.path());
        check_icon(&app).unwrap();
        let alerts = app.join(
            "Contents/Frameworks/Tantalum Framework.framework/Versions/160.0.8195.45/Helpers/Tantalum Helper (Alerts).app",
        );

        // A catalog in a helper, reached only through the real version
        // directory, not the Current link.
        fs::write(alerts.join("Contents/Resources/Assets.car"), b"car").unwrap();
        assert!(matches!(check_icon(&app), Err(BundleError::ForeignIcon(p, _)) if p.ends_with("Assets.car")));
        fs::remove_file(alerts.join("Contents/Resources/Assets.car")).unwrap();

        write_plist(&alerts.join("Contents/Info.plist"), true);
        assert!(matches!(check_icon(&app), Err(BundleError::ForeignIcon(p, _)) if p.starts_with(&alerts)));
        write_plist(&alerts.join("Contents/Info.plist"), false);

        write_plist(&app.join("Contents/Info.plist"), true);
        assert!(
            matches!(check_icon(&app), Err(BundleError::ForeignIcon(p, _)) if p == app.join("Contents/Info.plist"))
        );
        write_plist(&app.join("Contents/Info.plist"), false);

        fs::remove_file(app.join("Contents/Resources/app.icns")).unwrap();
        assert!(matches!(check_icon(&app), Err(BundleError::ForeignIcon(p, _)) if p.ends_with("app.icns")));
    }

    #[test]
    fn signing_goes_inside_out_with_the_right_profiles() {
        let dir = tempfile::tempdir().unwrap();
        let app = fake_app(dir.path());
        let plan = sign_plan(&app).unwrap();
        let names: Vec<String> =
            plan.iter().map(|s| s.path.file_name().unwrap().to_string_lossy().into_owned()).collect();
        assert_eq!(
            names,
            [
                "libEGL.dylib",
                "libGLESv2.dylib",
                "chrome_crashpad_handler",
                "Tantalum Helper (Alerts).app",
                "Tantalum Helper (GPU).app",
                "Tantalum Helper (Renderer).app",
                "Tantalum Helper.app",
                "Tantalum Framework.framework",
                "Tantalum Browser",
                "Tantalum.app",
            ]
        );
        let profile = |n: &str| plan.iter().find(|s| s.path.ends_with(n)).unwrap().profile;
        assert_eq!(profile("Tantalum Helper (GPU).app"), Profile::Gpu);
        assert_eq!(profile("Tantalum Helper (Renderer).app"), Profile::Renderer);
        assert_eq!(profile("Tantalum Helper (Alerts).app"), Profile::Helper);
        assert_eq!(profile("chrome_crashpad_handler"), Profile::Helper);
        assert_eq!(profile("libEGL.dylib"), Profile::Library);
        assert_eq!(profile("Tantalum Framework.framework"), Profile::Library);
        assert_eq!(profile("Tantalum Browser"), Profile::Browser);
        assert_eq!(profile("Tantalum.app"), Profile::Browser);
    }

    #[test]
    fn every_executable_is_hardened_and_only_the_renderer_may_jit() {
        let dir = tempfile::tempdir().unwrap();
        let plan = sign_plan(&fake_app(dir.path())).unwrap();
        for jit in [RendererJit::Allow, RendererJit::Forbid] {
            let policy = Policy { renderer_jit: jit, ..Policy::default() };
            for step in &plan {
                let e = step.profile.entitlements(&policy);
                let may_jit = step.profile == Profile::Renderer && jit == RendererJit::Allow;
                assert_eq!(e.contains_key(ALLOW_JIT), may_jit, "{}", step.path.display());
                assert_eq!(
                    e.contains_key(HARDENED_PROCESS),
                    step.profile != Profile::Library,
                    "{}",
                    step.path.display()
                );
            }
        }
    }

    #[test]
    fn an_unknown_helper_kind_stops_packaging() {
        assert!(matches!(helper_profile("Tantalum Helper (Plugin).app"), Err(BundleError::UnknownHelper(_))));
        assert!(matches!(helper_profile("Something.app"), Err(BundleError::UnknownHelper(_))));
        assert_eq!(helper_profile("Tantalum Helper.app").unwrap(), Profile::Helper);
        assert!(matches!(helper_profile("Tantalum Helper (Aperitif Plugin).app"), Err(BundleError::UnknownHelper(_))));
        assert!(matches!(helper_profile("Tantalum Helper (AperitifGPU).app"), Err(BundleError::UnknownHelper(_))));
    }

    /// Every helper the Chromium 159 build makes (as `out/Trivalent` lists
    /// them), with the profile upstream's signing gives it.
    #[test]
    fn every_159_helper_gets_upstreams_profile() {
        for (name, profile) in [
            ("Tantalum Helper.app", Profile::Helper),
            ("Tantalum Helper (Alerts).app", Profile::Helper),
            ("Tantalum Helper (GPU).app", Profile::Gpu),
            ("Tantalum Helper (Renderer).app", Profile::Renderer),
            ("Tantalum Helper (Aperitif).app", Profile::Helper),
            ("Tantalum Helper (Aperitif Alerts).app", Profile::Helper),
            ("Tantalum Helper (Aperitif GPU).app", Profile::Gpu),
            ("Tantalum Helper (Aperitif Renderer).app", Profile::Renderer),
        ] {
            assert_eq!(helper_profile(name).unwrap(), profile, "{name}");
        }
    }

    #[test]
    fn the_launcher_takes_the_main_executable_slot_idempotently() {
        let dir = tempfile::tempdir().unwrap();
        let app = fake_app(dir.path());
        let launcher = dir.path().join("tantalum-launcher");
        fs::write(&launcher, b"launcher").unwrap();
        install_launcher(&app, &launcher).unwrap();
        install_launcher(&app, &launcher).unwrap();
        assert_eq!(fs::read(app.join("Contents/MacOS/Tantalum")).unwrap(), b"launcher");
        assert_eq!(fs::read(app.join("Contents/MacOS/Tantalum Browser")).unwrap(), b"chromium");
    }

    #[test]
    fn a_launcher_missing_the_current_labels_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let launcher = dir.path().join("tantalum-launcher");
        let current: &[u8] = b"[TantalumNew]\nlabel = \"New switch\"\n";
        fs::write(
            &launcher,
            [b"\x7fELF..old code..".as_slice(), b"[TantalumOld]\nlabel = \"Old\"\n", b"key-1"].concat(),
        )
        .unwrap();
        let err = check_launcher_embeds(&launcher, &[("macos/settings.toml", current), ("key", b"key-1")]).unwrap_err();
        assert!(matches!(&err, BundleError::StaleLauncher(_, name) if name == "macos/settings.toml"), "{err}");
        assert!(err.to_string().contains("cargo build --release -p tantalum-launcher"), "{err}");

        fs::write(&launcher, [b"code".as_slice(), current, b"more code key-1 end"].concat()).unwrap();
        check_launcher_embeds(&launcher, &[("macos/settings.toml", current), ("key", b"key-1")]).unwrap();
    }

    #[test]
    fn contains_finds_needles_anywhere_and_only_whole() {
        assert!(contains(b"abcabd", b"abd"));
        assert!(contains(b"abd", b"abd"));
        assert!(!contains(b"abcab", b"abd"));
        assert!(!contains(b"ab", b"abd"));
        assert!(contains(b"x", b""));
    }

    #[test]
    fn info_plist_gets_the_profile_directory_and_checks_identity() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("Info.plist");
        let mut d = plist::Dictionary::new();
        d.insert("CFBundleExecutable".into(), Value::String("Tantalum".into()));
        d.insert("CFBundleIdentifier".into(), Value::String("io.github.cameronaaron.Tantalum".into()));
        Value::Dictionary(d.clone()).to_file_xml(&p).unwrap();
        edit_info_plist(&p, "io.github.cameronaaron.Tantalum").unwrap();
        let v = Value::from_file(&p).unwrap();
        assert_eq!(v.as_dictionary().unwrap().get("CrProductDirName").and_then(Value::as_string), Some("Tantalum"));

        d.insert("CFBundleIdentifier".into(), Value::String("org.chromium.Chromium".into()));
        Value::Dictionary(d).to_file_xml(&p).unwrap();
        let err = edit_info_plist(&p, "io.github.cameronaaron.Tantalum").unwrap_err();
        assert!(err.to_string().contains("did the brand step run"));
    }

    #[test]
    fn codesign_uses_the_hardened_runtime_and_timestamps_real_identities() {
        let step = SignStep { path: "/x/Tantalum.app".into(), profile: Profile::Browser };
        let adhoc = codesign_args(&step, "-", None);
        assert!(adhoc.contains(&"runtime".into()) && adhoc.contains(&"--timestamp=none".into()));
        let real = codesign_args(&step, "Developer ID Application: X", Some(Path::new("/e.plist")));
        assert!(real.contains(&"--timestamp".into()) && real.contains(&"--entitlements".into()));
        assert_eq!(real.last(), Some(&"/x/Tantalum.app".into()));
    }
}
