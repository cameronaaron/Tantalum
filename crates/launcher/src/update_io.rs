//! The launcher's update steps that touch the network, the disk and the
//! system tools: fetch and stage a release, swap a staged app in. Every
//! decision about trusting what was fetched is `tantalum_launcher::update`.

use std::fs;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, SystemTime};

use tantalum_launcher::update::{self, Assets, UpdateError};
use tantalum_patchset::product;

const API: &str = "https://api.github.com/repos";
/// Background checks happen at most this often.
const CHECK_EVERY: Duration = Duration::from_secs(24 * 60 * 60);

/// The app bundle the launcher at `wrapper` (`<app>/Contents/MacOS/<exe>`) is in.
pub fn app_root(wrapper: &Path) -> Option<PathBuf> {
    Some(wrapper.parent()?.parent()?.parent()?.to_path_buf())
}

/// A GitHub token stored with `--tantalum-update=set-token`, if any. The
/// public repository needs none; a token only lifts the rate limit or reaches
/// a private fork.
#[cfg(target_os = "macos")]
fn token() -> Result<Option<String>, String> {
    match security_framework::passwords::get_generic_password(update::TOKEN_SERVICE, update::TOKEN_ACCOUNT) {
        Ok(bytes) => String::from_utf8(bytes).map(Some).map_err(|_| "the update token is not UTF-8".into()),
        Err(_) => Ok(None),
    }
}

#[cfg(not(target_os = "macos"))]
fn token() -> Result<Option<String>, String> {
    Err("updates are macOS only".into())
}

/// Stores a token read from standard input.
pub fn set_token() -> Result<String, String> {
    let mut line = String::new();
    std::io::stdin().read_line(&mut line).map_err(|e| format!("stdin: {e}"))?;
    let token = line.trim();
    // Validates the characters the same way requests will.
    update::curl_config("https://api.github.com/", Some(token), "application/json").map_err(|e| e.to_string())?;
    #[cfg(target_os = "macos")]
    {
        security_framework::passwords::set_generic_password(
            update::TOKEN_SERVICE,
            update::TOKEN_ACCOUNT,
            token.as_bytes(),
        )
        .map_err(|e| format!("Keychain: {e}"))?;
        Ok("update token stored in the Keychain".into())
    }
    #[cfg(not(target_os = "macos"))]
    Err("updates are macOS only".into())
}

/// One request; the body, or the file it was saved to.
fn fetch(url: &str, token: Option<&str>, accept: &str, out: Option<&Path>) -> Result<Vec<u8>, String> {
    let config = update::curl_config(url, token, accept).map_err(|e| e.to_string())?;
    let mut cmd = Command::new("/usr/bin/curl");
    cmd.args(["-fsSL", "--proto", "=https", "--proto-redir", "=https", "--max-time", "1800", "-K", "-"])
        .env_clear()
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if let Some(out) = out {
        cmd.arg("-o").arg(out);
    }
    let mut child = cmd.spawn().map_err(|e| format!("curl: {e}"))?;
    child.stdin.take().ok_or("curl has no stdin")?.write_all(config.as_bytes()).map_err(|e| format!("curl: {e}"))?;
    let result = child.wait_with_output().map_err(|e| format!("curl: {e}"))?;
    if result.status.success() {
        Ok(result.stdout)
    } else {
        Err(format!("{url}: {}", String::from_utf8_lossy(&result.stderr).trim()))
    }
}

fn asset_url(id: u64) -> String {
    format!("{API}/{}/releases/assets/{id}", update::REPOSITORY)
}

fn run(cmd: &mut Command) -> Result<String, String> {
    let out = cmd.env_clear().stdin(Stdio::null()).output().map_err(|e| format!("{:?}: {e}", cmd.get_program()))?;
    let text = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    if out.status.success() { Ok(text) } else { Err(format!("{:?} failed: {}", cmd.get_program(), text.trim())) }
}

/// The Team ID an app is signed with (`None` for ad hoc).
fn team_id(app: &Path) -> Result<Option<String>, String> {
    let text = run(Command::new("/usr/bin/codesign").args(["-dv", "--verbose=2"]).arg(app))?;
    Ok(text.lines().find_map(|l| l.strip_prefix("TeamIdentifier=")).filter(|t| *t != "not set").map(str::to_owned))
}

/// Whether `app` is the product itself rather than a test copy or a build
/// under another bundle ID.
fn takes_updates(app: &Path) -> bool {
    update::updates_bundle(bundle_id(app).ok().as_deref())
}

fn bundle_id(app: &Path) -> Result<String, String> {
    run(Command::new("/usr/libexec/PlistBuddy")
        .args(["-c", "Print :CFBundleIdentifier"])
        .arg(app.join("Contents/Info.plist")))
    .map(|s| s.trim().to_owned())
}

/// Every check an app must pass before it may replace `installed`: a valid
/// signature, this product's bundle ID, the expected build, the same Team ID.
fn check_app(candidate: &Path, installed: &Path, m: &update::Manifest) -> Result<(), String> {
    // A link could point the checks at one app and the install at another.
    if fs::symlink_metadata(candidate).map_err(|e| format!("{}: {e}", candidate.display()))?.is_symlink() {
        return Err(UpdateError::BadStagedApp(format!("{} is a symbolic link", candidate.display())).to_string());
    }
    run(Command::new("/usr/bin/codesign").args(["--verify", "--deep", "--strict"]).arg(candidate))?;
    // The signed manifest pins the code directory hash, which covers the
    // whole sealed bundle: a valid signature with this hash is the release.
    let shown = run(Command::new("/usr/bin/codesign").arg("-dvvv").arg(candidate))?;
    let cdhash = update::parse_cdhash(&shown).ok_or("codesign shows no CDHash")?;
    if cdhash != m.cdhash {
        return Err(UpdateError::BadStagedApp(format!(
            "code directory hash {cdhash}, the signed manifest says {}",
            m.cdhash
        ))
        .to_string());
    }
    let build = m.build;
    let id = bundle_id(candidate)?;
    if id != product::BUNDLE_ID {
        return Err(UpdateError::BadStagedApp(format!("bundle {id}, not {}", product::BUNDLE_ID)).to_string());
    }
    let got = update::installed_build(candidate);
    if got != build {
        return Err(UpdateError::BadStagedApp(format!("build {got}, the manifest says {build}")).to_string());
    }
    if team_id(candidate)? != team_id(installed)? {
        return Err(UpdateError::BadStagedApp("signed by a different team than the installed app".into()).to_string());
    }
    Ok(())
}

/// Mounts `image` read-only, runs `f` on the app inside, and detaches.
fn with_mounted<T>(image: &Path, mount: &Path, f: impl FnOnce(&Path) -> Result<T, String>) -> Result<T, String> {
    run(Command::new("/usr/bin/hdiutil")
        .args(["attach", "-nobrowse", "-readonly", "-noautoopen", "-mountpoint"])
        .arg(mount)
        .arg(image))?;
    let result = f(&mount.join(product::APP_BUNDLE));
    let _ = run(Command::new("/usr/bin/hdiutil").args(["detach", "-quiet", "-force"]).arg(mount));
    result
}

/// Fetches the latest release; if it is a verified newer build, stages the
/// signed manifest, its signature and the image beside `app` for the next
/// launch, which verifies them all again. Returns what happened.
pub fn check(app: &Path) -> Result<String, String> {
    if !takes_updates(app) {
        return Err(format!("this copy isn't {}, so it doesn't update", product::BUNDLE_ID));
    }
    let token = token()?;
    let token = token.as_deref();
    let latest =
        fetch(&format!("{API}/{}/releases/latest", update::REPOSITORY), token, "application/vnd.github+json", None)?;
    let assets = Assets::parse(&latest).map_err(|e| e.to_string())?;
    let manifest = fetch(&asset_url(assets.manifest), token, "application/octet-stream", None)?;
    let signature = fetch(&asset_url(assets.signature), token, "application/octet-stream", None)?;
    let signature = String::from_utf8(signature).map_err(|_| "the signature is not text".to_owned())?;
    let m = update::verify(&manifest, &signature, update::PUBLIC_KEY).map_err(|e| e.to_string())?;
    let installed = update::installed_build(app);
    if !update::is_newer(&m, installed) {
        return Ok(format!("up to date (build {installed}; latest {})", m.build));
    }
    let staging = update::staging_dir(app);
    if staging.exists() {
        fs::remove_dir_all(&staging).map_err(|e| format!("{}: {e}", staging.display()))?;
    }
    fs::create_dir_all(&staging).map_err(|e| format!("{}: {e}", staging.display()))?;
    let image = staging.join(update::STAGED_IMAGE);
    fetch(
        &asset_url(assets.id_of(&m.image.name).map_err(|e| e.to_string())?),
        token,
        "application/octet-stream",
        Some(&image),
    )?;
    update::check_image(&image, &m.image).map_err(|e| e.to_string())?;
    // Fails early on an app that would be refused at install time anyway.
    with_mounted(&image, &staging.join("mnt"), |new| check_app(new, app, &m))?;
    fs::write(staging.join(update::MANIFEST), &manifest).map_err(|e| e.to_string())?;
    fs::write(staging.join(update::SIGNATURE), signature).map_err(|e| e.to_string())?;
    Ok(format!("staged build {} ({}); it is installed at the next launch", m.build, m.version))
}

/// Whether a browser of this profile is running: Chromium's `SingletonLock`
/// is a link to `<host>-<pid>`.
fn browser_running(profile: &Path) -> bool {
    let Ok(target) = fs::read_link(profile.join("SingletonLock")) else { return false };
    target
        .to_string_lossy()
        .rsplit_once('-')
        .and_then(|(_, pid)| pid.parse::<i32>().ok())
        .and_then(rustix::process::Pid::from_raw)
        .is_some_and(|pid| rustix::process::test_kill_process(pid).is_ok())
}

/// What installing a staged update came to.
pub enum Applied {
    /// Nothing to install, or not now.
    Nothing,
    /// A message for the user; the app at the path is sound either way.
    Note(String),
    /// The update went in: a message, and the what's-new page to open.
    Updated { message: String, whats_new: String },
}

/// Installs a staged update, if there is one and no browser of `profile` is
/// running. Nothing in the staging folder is trusted: the signatures are
/// checked again, and the app must match the code directory hash the
/// manifest pins, both before and after it's moved into place.
///
/// # Errors
/// Only when the installed app could be neither updated nor restored: the
/// browser must not start from it then.
pub fn apply_staged(app: &Path, profile: &Path) -> Result<Applied, String> {
    let staging = update::staging_dir(app);
    let Ok(manifest) = fs::read(staging.join(update::MANIFEST)) else { return Ok(Applied::Nothing) };
    if !takes_updates(app) {
        let _ = fs::remove_dir_all(&staging);
        return Ok(Applied::Nothing);
    }
    let discard = |why: String| {
        let _ = fs::remove_dir_all(&staging);
        Ok(Applied::Note(why))
    };
    let Ok(signature) = fs::read_to_string(staging.join(update::SIGNATURE)) else {
        return discard("a staged update without its signature was discarded".into());
    };
    let m = match update::verify(&manifest, &signature, update::PUBLIC_KEY) {
        Ok(m) => m,
        Err(e) => return discard(format!("a staged update was discarded: {e}")),
    };
    if !update::is_newer(&m, update::installed_build(app)) {
        let _ = fs::remove_dir_all(&staging);
        return Ok(Applied::Nothing);
    }
    if browser_running(profile) {
        return Ok(Applied::Nothing);
    }
    let result = install(app, &staging, &m);
    let _ = fs::remove_dir_all(&staging);
    match result {
        Ok(()) => Ok(Applied::Updated {
            message: format!("updated to {} (build {})", m.version, m.build),
            whats_new: update::whats_new_url(&m),
        }),
        Err(Install::Refused(e)) => {
            Ok(Applied::Note(format!("update to build {} not installed, the app is unchanged: {e}", m.build)))
        }
        Err(Install::Unrestored(e)) => Err(e),
    }
}

enum Install {
    /// The installed app was not touched, or was put back.
    Refused(String),
    /// The installed app is neither the old one nor a checked new one.
    Unrestored(String),
}

fn install(app: &Path, staging: &Path, m: &update::Manifest) -> Result<(), Install> {
    let refused = Install::Refused;
    let bytes = fs::read(staging.join(update::STAGED_IMAGE)).map_err(|e| refused(e.to_string()))?;
    update::check_image_bytes(&bytes, &m.image).map_err(|e| refused(e.to_string()))?;
    // Randomly named, created exclusively, owner-only: nothing can be
    // placed in it in advance.
    let private = tempfile::Builder::new()
        .prefix("tantalum-update-")
        .permissions(std::os::unix::fs::PermissionsExt::from_mode(0o700))
        .tempdir()
        .map_err(|e| refused(format!("private folder: {e}")))?;
    let image = private.path().join(update::STAGED_IMAGE);
    fs::write(&image, &bytes).map_err(|e| refused(e.to_string()))?;
    let copy = private.path().join(product::APP_BUNDLE);
    with_mounted(&image, &private.path().join("mnt"), |mounted| {
        run(Command::new("/usr/bin/ditto").arg(mounted).arg(&copy)).map(|_| ())
    })
    .map_err(refused)?;
    // The copy that will be installed is the one checked.
    check_app(&copy, app, m).map_err(refused)?;
    let aside = update::swap(&copy, app).map_err(|e| refused(e.to_string()))?;
    match check_app(app, &aside, m) {
        Ok(()) => {
            update::finish_swap(&aside);
            Ok(())
        }
        Err(e) => match update::undo_swap(&aside, app) {
            Ok(()) => Err(refused(format!("the installed copy failed its check and was rolled back: {e}"))),
            Err(u) => Err(Install::Unrestored(format!(
                "the installed copy failed its check ({e}) and the old app could not be put back ({u}); reinstall Tantalum"
            ))),
        },
    }
}

/// Starts a background check, at most once a day, detached from the browser.
/// Without an absolute home directory it does nothing: the stamp and log
/// would otherwise land relative to wherever the launcher was started.
pub fn maybe_check_in_background(wrapper: &Path, app: &Path, home: &Path) {
    if !home.is_absolute() {
        return;
    }
    let stamp = home.join("Library/Application Support").join(product::PROFILE_DIR_NAME).join("update-last-check");
    let due = fs::metadata(&stamp)
        .and_then(|m| m.modified())
        .map_or(true, |t| SystemTime::now().duration_since(t).map_or(true, |age| age >= CHECK_EVERY));
    if !due || !takes_updates(app) {
        return;
    }
    if let Some(dir) = stamp.parent() {
        let _ = fs::create_dir_all(dir);
    }
    let _ = fs::write(&stamp, b"");
    let log = home.join("Library/Logs").join(product::NAME).join("update.log");
    let stderr = log
        .parent()
        .and_then(|d| fs::create_dir_all(d).ok())
        .and_then(|()| fs::OpenOptions::new().create(true).append(true).open(&log).ok());
    let mut cmd = Command::new(wrapper);
    cmd.arg(crate::UPDATE_CHECK).env_clear().stdin(Stdio::null()).stdout(Stdio::null());
    if let Some(home) = home.to_str() {
        cmd.env("HOME", home);
    }
    match stderr {
        Some(f) => cmd.stderr(f),
        None => cmd.stderr(Stdio::null()),
    };
    std::os::unix::process::CommandExt::process_group(&mut cmd, 0);
    let _ = cmd.spawn();
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    fn app_with_id(dir: &Path, id: &str) -> PathBuf {
        let app = dir.join(product::APP_BUNDLE);
        fs::create_dir_all(app.join("Contents")).unwrap();
        fs::write(
            app.join("Contents/Info.plist"),
            format!(
                "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<plist version=\"1.0\"><dict>\
                 <key>CFBundleIdentifier</key><string>{id}</string></dict></plist>\n"
            ),
        )
        .unwrap();
        app
    }

    /// The gate reads the real bundle layout: the product's own app still
    /// takes updates, and its test copy doesn't.
    #[test]
    fn only_an_app_with_the_products_bundle_id_takes_updates() {
        let dir = tempfile::tempdir().unwrap();
        assert!(takes_updates(&app_with_id(&dir.path().join("real"), product::BUNDLE_ID)));
        assert!(!takes_updates(&app_with_id(&dir.path().join("test"), &format!("{}.test", product::BUNDLE_ID))));
        assert!(!takes_updates(&dir.path().join("missing").join(product::APP_BUNDLE)));
    }
}
