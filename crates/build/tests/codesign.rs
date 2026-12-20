//! Signs a miniature Tantalum.app (real Mach-O files, Chromium's bundle
//! layout) with the real signing code and checks the result with `codesign`.
#![forbid(unsafe_code)]
#![allow(clippy::unwrap_used, clippy::expect_used)] // test-only crate

use std::fs;
use std::os::unix::fs::symlink;
use std::path::Path;
use std::process::Command;

use tantalum_build::{licenses, package};
use tantalum_macos::entitlements::{
    ALLOW_JIT, HARDENED_PROCESS, MemoryTagging, NO_TAGGED_RECEIVE, Policy, RendererJit, TAGGING_SOFT_MODE,
};

const MACHO: &str = "/usr/bin/true";

fn info_plist(dir: &Path, exe: &str, id: &str, package_type: &str) {
    fs::create_dir_all(dir).unwrap();
    let text = format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
<key>CFBundleExecutable</key><string>{exe}</string>
<key>CFBundleIdentifier</key><string>{id}</string>
<key>CFBundlePackageType</key><string>{package_type}</string>
<key>CFBundleName</key><string>{exe}</string>
</dict></plist>"#
    );
    fs::write(dir.join("Info.plist"), text).unwrap();
}

fn helper(helpers: &Path, name: &str, id: &str) {
    let app = helpers.join(format!("{name}.app/Contents"));
    info_plist(&app, name, id, "APPL");
    fs::create_dir_all(app.join("MacOS")).unwrap();
    fs::copy(MACHO, app.join("MacOS").join(name)).unwrap();
}

/// Where the real browser executable loads `libaperitif.dylib` from.
const APERITIF_INSTALL_NAME: &str =
    "@executable_path/../Frameworks/Tantalum Framework.framework/Versions/160.0.8195.45/Libraries/libaperitif.dylib";

/// A library and an executable that loads it at launch, like the browser
/// executable and `libaperitif.dylib`, so the launch test exercises the
/// hardened runtime's library validation (`/usr/bin/true` loads only
/// system libraries, which it always accepts).
fn linked_pair(dir: &Path) -> (std::path::PathBuf, std::path::PathBuf) {
    fs::create_dir_all(dir).unwrap();
    fs::write(dir.join("lib.c"), "int trivalent_probe(void) { return 0; }\n").unwrap();
    fs::write(dir.join("main.c"), "int trivalent_probe(void);\nint main(void) { return trivalent_probe(); }\n")
        .unwrap();
    let lib = dir.join("libaperitif.dylib");
    let exe = dir.join("browser");
    let cc = |args: &[&std::ffi::OsStr]| {
        let status = Command::new("/usr/bin/cc").args(args).current_dir(dir).status().unwrap();
        assert!(status.success(), "cc {args:?}");
    };
    cc(&[
        "-dynamiclib".as_ref(),
        "-install_name".as_ref(),
        APERITIF_INSTALL_NAME.as_ref(),
        "-o".as_ref(),
        lib.as_os_str(),
        "lib.c".as_ref(),
    ]);
    cc(&["-o".as_ref(), exe.as_os_str(), "main.c".as_ref(), lib.as_os_str()]);
    (lib, exe)
}

fn mini_app(root: &Path) -> std::path::PathBuf {
    let app = root.join("Tantalum.app");
    let contents = app.join("Contents");
    info_plist(&contents, "Tantalum", "io.github.cameronaaron.Tantalum", "APPL");
    fs::create_dir_all(contents.join("MacOS")).unwrap();
    fs::copy(MACHO, contents.join("MacOS/Tantalum")).unwrap();
    let (lib, browser) = linked_pair(&root.join("cc"));
    fs::copy(&browser, contents.join("MacOS/Tantalum Browser")).unwrap();

    let fw = contents.join("Frameworks/Tantalum Framework.framework");
    let v = fw.join("Versions/160.0.8195.45");
    info_plist(&v.join("Resources"), "Tantalum Framework", "io.github.cameronaaron.Tantalum.framework", "FMWK");
    fs::copy(MACHO, v.join("Tantalum Framework")).unwrap();
    fs::create_dir_all(v.join("Libraries")).unwrap();
    fs::copy(MACHO, v.join("Libraries/libEGL.dylib")).unwrap();
    fs::create_dir_all(v.join("Helpers")).unwrap();
    fs::copy(MACHO, v.join("Helpers/chrome_crashpad_handler")).unwrap();
    helper(&v.join("Helpers"), "Tantalum Helper", "io.github.cameronaaron.Tantalum.helper");
    helper(&v.join("Helpers"), "Tantalum Helper (GPU)", "io.github.cameronaaron.Tantalum.helper.gpu");
    helper(&v.join("Helpers"), "Tantalum Helper (Renderer)", "io.github.cameronaaron.Tantalum.helper.renderer");
    // Chromium 159's twins, which load libaperitif.dylib first; the
    // browser executable loads it too.
    fs::copy(&lib, v.join("Libraries/libaperitif.dylib")).unwrap();
    helper(&v.join("Helpers"), "Tantalum Helper (Aperitif GPU)", "io.github.cameronaaron.Tantalum.helper");
    helper(
        &v.join("Helpers"),
        "Tantalum Helper (Aperitif Renderer)",
        "io.github.cameronaaron.Tantalum.helper.renderer",
    );
    symlink("160.0.8195.45", fw.join("Versions/Current")).unwrap();
    for top in ["Tantalum Framework", "Resources", "Libraries", "Helpers"] {
        symlink(format!("Versions/Current/{top}"), fw.join(top)).unwrap();
    }
    // The real licence files, as `package` writes them before signing.
    let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    licenses::write_into_app(&app, &repo, "notices", &source()).unwrap();
    app
}

fn source() -> licenses::Source {
    licenses::Source {
        repo_url: "https://github.com/secureblue/Trivalent".into(),
        commit: "0".repeat(40),
        not_for_distribution: None,
        chromium_version: "160.0.8195.45".into(),
        vanadium_commit: "1".repeat(40),
    }
}

fn entitlements(path: &Path) -> String {
    let out = Command::new("/usr/bin/codesign")
        .args(["--display", "--entitlements", "-", "--xml"])
        .arg(path)
        .output()
        .unwrap();
    String::from_utf8_lossy(&out.stdout).into_owned()
}

#[test]
fn the_bundle_signs_verifies_and_carries_per_helper_entitlements() {
    let dir = tempfile::tempdir().unwrap();
    let app = mini_app(dir.path());
    package::sign(&app, "-", &Policy::default(), &dir.path().join("ents"), |_| {}).unwrap();
    package::verify(&app, &Policy::default()).unwrap();

    let helpers = app.join("Contents/Frameworks/Tantalum Framework.framework/Versions/Current/Helpers");
    assert!(entitlements(&helpers.join("Tantalum Helper (Renderer).app")).contains(ALLOW_JIT));
    assert!(!entitlements(&helpers.join("Tantalum Helper (GPU).app")).contains(ALLOW_JIT));
    assert!(!entitlements(&helpers.join("Tantalum Helper.app")).contains(ALLOW_JIT));
    assert!(entitlements(&helpers.join("Tantalum Helper (Aperitif Renderer).app")).contains(ALLOW_JIT));
    let aperitif_gpu = entitlements(&helpers.join("Tantalum Helper (Aperitif GPU).app"));
    assert!(!aperitif_gpu.contains(ALLOW_JIT) && aperitif_gpu.contains(NO_TAGGED_RECEIVE), "{aperitif_gpu}");
    let browser = entitlements(&app.join("Contents/MacOS/Tantalum Browser"));
    assert!(browser.contains("com.apple.security.device.camera"), "{browser}");
    assert!(!browser.contains(ALLOW_JIT));
    // Enhanced Security, as actually signed: tagging in soft mode everywhere,
    // and only the untrusted-code helpers refuse tagged memory from others.
    for exe in [browser, entitlements(&helpers.join("chrome_crashpad_handler"))] {
        assert!(exe.contains(HARDENED_PROCESS) && exe.contains(TAGGING_SOFT_MODE), "{exe}");
        assert!(!exe.contains(NO_TAGGED_RECEIVE), "{exe}");
    }
    assert!(entitlements(&helpers.join("Tantalum Helper (GPU).app")).contains(NO_TAGGED_RECEIVE));
    assert!(entitlements(&helpers.join("../Libraries/libEGL.dylib")).trim().is_empty());
}

/// Every executable that was signed, by its path inside the mini bundle.
fn executables(app: &Path) -> Vec<std::path::PathBuf> {
    let v = app.join("Contents/Frameworks/Tantalum Framework.framework/Versions/Current/Helpers");
    let mut out = vec![app.join("Contents/MacOS/Tantalum"), app.join("Contents/MacOS/Tantalum Browser")];
    out.push(v.join("chrome_crashpad_handler"));
    for h in [
        "Tantalum Helper",
        "Tantalum Helper (GPU)",
        "Tantalum Helper (Renderer)",
        "Tantalum Helper (Aperitif GPU)",
        "Tantalum Helper (Aperitif Renderer)",
    ] {
        out.push(v.join(format!("{h}.app/Contents/MacOS/{h}")));
    }
    out
}

/// The kernel accepts every entitlement set at launch. A key that needs a
/// provisioning profile gets the process killed before `main`, which a
/// signature check alone does not show.
#[test]
fn every_signed_executable_launches_under_each_policy() {
    for policy in [
        Policy::default(),
        Policy { memory_tagging: MemoryTagging::Enforce, renderer_jit: RendererJit::Forbid, ..Policy::default() },
        Policy { memory_tagging: MemoryTagging::Off, mach_ipc_restrictions: true, ..Policy::default() },
    ] {
        let dir = tempfile::tempdir().unwrap();
        let app = mini_app(dir.path());
        package::sign(&app, "-", &policy, &dir.path().join("ents"), |_| {}).unwrap();
        package::verify(&app, &policy).unwrap();
        for exe in executables(&app) {
            let status = Command::new(&exe).status().unwrap();
            assert!(status.success(), "{} under {policy:?}: {status}", exe.display());
        }
    }
}

/// Checks the instrument of the test above: a key that needs a provisioning
/// profile really does stop the process. Measured on macOS 27.4, ten of ten
/// runs each: `com.apple.developer.hardened-process` together with
/// `com.apple.security.hardened-process` is refused at launch; the developer
/// key alone is ignored and the process runs.
#[test]
fn a_profile_only_entitlement_is_killed_at_launch() {
    let dir = tempfile::tempdir().unwrap();
    let exe = dir.path().join("probe");
    fs::copy(MACHO, &exe).unwrap();
    let ents = dir.path().join("e.plist");
    fs::write(
        &ents,
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
<key>com.apple.developer.hardened-process</key><true/>
<key>com.apple.security.hardened-process</key><true/>
<key>com.apple.security.hardened-process.enhanced-security-version-string</key><string>2</string>
</dict></plist>"#,
    )
    .unwrap();
    let signed = Command::new("/usr/bin/codesign")
        .args(["--force", "--sign", "-", "--options", "runtime", "--timestamp=none", "--entitlements"])
        .arg(&ents)
        .arg(&exe)
        .status()
        .unwrap();
    assert!(signed.success());
    // Refused either way: exec fails (EBADMACHO when spawned from here) or
    // the process is killed (what a shell reports as exit 137).
    let launched = Command::new(&exe).status();
    assert!(launched.as_ref().map_or(true, |s| !s.success()), "{launched:?}");
}

#[test]
fn forbidding_renderer_jit_leaves_no_jit_anywhere() {
    let dir = tempfile::tempdir().unwrap();
    let app = mini_app(dir.path());
    let policy = Policy { renderer_jit: RendererJit::Forbid, ..Policy::default() };
    package::sign(&app, "-", &policy, &dir.path().join("ents"), |_| {}).unwrap();
    package::verify(&app, &policy).unwrap();
    let helpers = app.join("Contents/Frameworks/Tantalum Framework.framework/Versions/Current/Helpers");
    assert!(!entitlements(&helpers.join("Tantalum Helper (Renderer).app")).contains(ALLOW_JIT));
    assert!(!entitlements(&helpers.join("Tantalum Helper (Aperitif Renderer).app")).contains(ALLOW_JIT));
}

#[test]
fn an_app_without_its_licence_notices_fails_verification() {
    let dir = tempfile::tempdir().unwrap();
    let app = mini_app(dir.path());
    fs::remove_dir_all(app.join(licenses::DIR_IN_APP)).unwrap();
    package::sign(&app, "-", &Policy::default(), &dir.path().join("ents"), |_| {}).unwrap();
    let err = package::verify(&app, &Policy::default()).unwrap_err().to_string();
    assert!(licenses::REQUIRED.iter().any(|r| err.contains(r)) && err.contains("missing"), "{err}");
}

#[test]
fn the_signature_seals_the_licence_notices() {
    let dir = tempfile::tempdir().unwrap();
    let app = mini_app(dir.path());
    package::sign(&app, "-", &Policy::default(), &dir.path().join("ents"), |_| {}).unwrap();
    package::verify(&app, &Policy::default()).unwrap();
    fs::write(app.join(licenses::DIR_IN_APP).join("SOURCE.txt"), "edited after signing").unwrap();
    assert!(package::verify(&app, &Policy::default()).is_err());
}

#[test]
fn tampering_after_signing_is_detected() {
    let dir = tempfile::tempdir().unwrap();
    let app = mini_app(dir.path());
    package::sign(&app, "-", &Policy::default(), &dir.path().join("ents"), |_| {}).unwrap();
    fs::write(app.join("Contents/Frameworks/Tantalum Framework.framework/Versions/Current/Resources/extra.txt"), "x")
        .unwrap();
    assert!(package::verify(&app, &Policy::default()).is_err());
}

#[test]
fn verify_rejects_entitlements_that_differ_from_the_profile() {
    let dir = tempfile::tempdir().unwrap();
    let app = mini_app(dir.path());
    package::sign(&app, "-", &Policy::default(), &dir.path().join("ents"), |_| {}).unwrap();
    // The renderer can JIT, but the caller asked for a bundle where nothing can.
    let no_jit = Policy { renderer_jit: RendererJit::Forbid, ..Policy::default() };
    let err = package::verify(&app, &no_jit).unwrap_err().to_string();
    assert!(err.contains("Renderer") && err.contains(ALLOW_JIT), "{err}");
    // Signed with tagging in soft mode, checked against a request to enforce it.
    let enforce = Policy { memory_tagging: MemoryTagging::Enforce, ..Policy::default() };
    let err = package::verify(&app, &enforce).unwrap_err().to_string();
    assert!(err.contains(TAGGING_SOFT_MODE), "{err}");

    // Re-sign the GPU helper with a forbidden entitlement: still a valid signature, wrong profile.
    let gpu =
        app.join("Contents/Frameworks/Tantalum Framework.framework/Versions/Current/Helpers/Tantalum Helper (GPU).app");
    let ents = dir.path().join("bad.plist");
    fs::write(
        &ents,
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict><key>com.apple.security.get-task-allow</key><true/></dict></plist>"#,
    )
    .unwrap();
    let status = Command::new("/usr/bin/codesign")
        .args(["--force", "--sign", "-", "--options", "runtime", "--timestamp=none", "--entitlements"])
        .arg(&ents)
        .arg(&gpu)
        .status()
        .unwrap();
    assert!(status.success());
    // Re-seal outward, keeping the outer entitlements, so the signature verifies and only the
    // entitlement check can catch the change.
    for outer in [app.join("Contents/Frameworks/Tantalum Framework.framework"), app.clone()] {
        let status = Command::new("/usr/bin/codesign")
            .args(["--force", "--sign", "-", "--options", "runtime", "--timestamp=none"])
            .arg("--preserve-metadata=entitlements")
            .arg(&outer)
            .status()
            .unwrap();
        assert!(status.success());
    }
    let deep = Command::new("/usr/bin/codesign").args(["--verify", "--deep", "--strict"]).arg(&app).status().unwrap();
    assert!(deep.success(), "the re-sealed bundle must pass codesign's own check");
    let err = package::verify(&app, &Policy::default()).unwrap_err().to_string();
    assert!(err.contains("get-task-allow"), "{err}");
}
