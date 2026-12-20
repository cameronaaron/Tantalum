//! Assembles, signs and verifies `Tantalum.app`, then wraps it in a `.dmg`.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use tantalum_macos::bundle::{self, BundleError, SignStep};
use tantalum_macos::entitlements::{Policy, Profile};
use thiserror::Error;

#[derive(Debug, Error)]
pub enum PackageError {
    #[error(transparent)]
    Bundle(#[from] BundleError),
    #[error("{0}: {1}")]
    Io(PathBuf, std::io::Error),
    #[error("{0} failed ({1}):\n{2}")]
    Tool(String, String, String),
    #[error("writing entitlements {0}: {1}")]
    Plist(PathBuf, String),
    #[error(transparent)]
    Licenses(#[from] crate::licenses::LicenseError),
}

/// Runs a tool, capturing output for the error message.
fn run(cmd: &mut Command) -> Result<String, PackageError> {
    let shown = format!("{cmd:?}");
    let out = cmd.output().map_err(|e| PackageError::Io(PathBuf::from(cmd.get_program()), e))?;
    let text = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    if out.status.success() { Ok(text) } else { Err(PackageError::Tool(shown, out.status.to_string(), text)) }
}

/// The processes whose executable lies inside `app`, from `ps -axww -o
/// pid=,command=` output: packaging over a running app would replace the
/// files under it while it runs.
#[must_use]
pub fn pids_running_from(ps_output: &str, app: &Path) -> Vec<u32> {
    let prefix = format!("{}/", app.display());
    ps_output
        .lines()
        .filter_map(|line| {
            let (pid, command) = line.trim_start().split_once(char::is_whitespace)?;
            command.trim_start().starts_with(&prefix).then(|| pid.parse().ok()).flatten()
        })
        .collect()
}

/// The processes running from inside `app` right now.
///
/// # Errors
/// If `ps` cannot run.
pub fn running_from(app: &Path) -> Result<Vec<u32>, PackageError> {
    let out = run(Command::new("/bin/ps").args(["-axww", "-o", "pid=,command="]))?;
    // `ps` shows the path a program was started by, which may or may not go
    // through a symlink (/var is /private/var): match both spellings.
    let mut pids = pids_running_from(&out, app);
    if let Ok(real) = app.canonicalize() {
        pids.extend(pids_running_from(&out, &real));
    }
    pids.sort_unstable();
    pids.dedup();
    Ok(pids)
}

/// Copies a directory tree, preserving symlinks (frameworks rely on them).
///
/// # Errors
/// I/O errors.
pub fn copy_tree(from: &Path, to: &Path) -> Result<(), PackageError> {
    // `ditto` preserves symlinks, extended attributes and resource forks.
    if to.exists() {
        fs::remove_dir_all(to).map_err(|e| PackageError::Io(to.to_path_buf(), e))?;
    }
    run(Command::new("/usr/bin/ditto").arg(from).arg(to)).map(|_| ())
}

/// Writes one plist per profile that has entitlements; returns the paths.
fn write_entitlements(
    dir: &Path,
    steps: &[SignStep],
    policy: &Policy,
) -> Result<Vec<(Profile, PathBuf)>, PackageError> {
    fs::create_dir_all(dir).map_err(|e| PackageError::Io(dir.to_path_buf(), e))?;
    let mut written: Vec<(Profile, PathBuf)> = Vec::new();
    for s in steps {
        if written.iter().any(|(p, _)| *p == s.profile) {
            continue;
        }
        if let Some(value) = s.profile.plist(policy) {
            let name = format!("{:?}.entitlements", s.profile);
            let path = dir.join(name);
            value.to_file_xml(&path).map_err(|e| PackageError::Plist(path.clone(), e.to_string()))?;
            written.push((s.profile, path));
        }
    }
    Ok(written)
}

/// Signs every step with `identity` (`-` for ad hoc), in order.
///
/// # Errors
/// The first `codesign` failure.
pub fn sign(
    app: &Path,
    identity: &str,
    policy: &Policy,
    scratch: &Path,
    mut log: impl FnMut(&str),
) -> Result<(), PackageError> {
    let policy = &Policy { ad_hoc: identity == "-", ..*policy };
    let steps = bundle::sign_plan(app)?;
    let ents = write_entitlements(scratch, &steps, policy)?;
    for step in &steps {
        let ent = ents.iter().find(|(p, _)| *p == step.profile).map(|(_, path)| path.as_path());
        log(&format!("codesign {:?} {}", step.profile, step.path.display()));
        run(Command::new("/usr/bin/codesign").args(bundle::codesign_args(step, identity, ent)))?;
    }
    Ok(())
}

/// Verifies the signature of the whole bundle, that every item still has
/// the hardened runtime, and that each carries exactly its profile's
/// entitlements under `policy`.
///
/// # Errors
/// A missing licence notice, a failing `codesign --verify`, a step without
/// the runtime flag, or entitlements that differ from the profile.
pub fn verify(app: &Path, policy: &Policy) -> Result<(), PackageError> {
    crate::licenses::check_app(app)?;
    run(Command::new("/usr/bin/codesign").args(["--verify", "--deep", "--strict", "--verbose=2"]).arg(app))?;
    for step in bundle::sign_plan(app)? {
        let info = run(Command::new("/usr/bin/codesign").args(["--display", "--verbose=2"]).arg(&step.path))?;
        if !info.contains("runtime") {
            return Err(PackageError::Tool(
                format!("hardened runtime check on {}", step.path.display()),
                "flag missing".into(),
                info,
            ));
        }
        // Checked against the signature as it is: an ad hoc one may (and
        // must) carry disable-library-validation, any other may not.
        let policy = &Policy { ad_hoc: info.contains("Signature=adhoc"), ..*policy };
        let xml = Command::new("/usr/bin/codesign")
            .args(["--display", "--entitlements", "-", "--xml"])
            .arg(&step.path)
            .output()
            .map_err(|e| PackageError::Io(PathBuf::from("/usr/bin/codesign"), e))?;
        if let Err(why) = tantalum_macos::entitlements::check_signed(step.profile, policy, &xml.stdout) {
            return Err(PackageError::Tool(
                format!("entitlements check on {}", step.path.display()),
                why,
                String::from_utf8_lossy(&xml.stderr).into_owned(),
            ));
        }
    }
    Ok(())
}

/// Lays out what the disk image shows: the app, and a link to
/// /Applications to drag it onto. `staging` is replaced.
///
/// # Errors
/// A failing copy or link.
pub fn stage_dmg(app: &Path, staging: &Path) -> Result<(), PackageError> {
    if staging.exists() {
        fs::remove_dir_all(staging).map_err(|e| PackageError::Io(staging.to_owned(), e))?;
    }
    fs::create_dir_all(staging).map_err(|e| PackageError::Io(staging.to_owned(), e))?;
    let name =
        app.file_name().ok_or_else(|| PackageError::Io(app.to_owned(), std::io::ErrorKind::InvalidInput.into()))?;
    // ditto keeps the signature's extended attributes and clones on APFS.
    run(Command::new("/usr/bin/ditto").arg(app).arg(staging.join(name)))?;
    let link = staging.join("Applications");
    std::os::unix::fs::symlink("/Applications", &link).map_err(|e| PackageError::Io(link, e))
}

/// Builds a compressed disk image of `app`, with a link to /Applications
/// beside it. The updater reads only the app.
///
/// # Errors
/// A failing copy or `hdiutil`.
pub fn dmg(app: &Path, out: &Path) -> Result<(), PackageError> {
    let staging = out.with_extension("dmg-staging");
    stage_dmg(app, &staging)?;
    let made = run(Command::new("/usr/bin/hdiutil")
        .args(["create", "-volname", tantalum_patchset::product::NAME, "-format", "UDZO", "-ov", "-srcfolder"])
        .arg(&staging)
        .arg(out));
    let _ = fs::remove_dir_all(&staging);
    made.map(|_| ())
}

#[cfg(test)]
mod tests {
    #[test]
    fn disk_image_holds_the_app_and_an_applications_link() {
        let tmp = tempfile::tempdir().unwrap();
        let app = tmp.path().join("Tantalum.app");
        std::fs::create_dir_all(app.join("Contents/MacOS")).unwrap();
        std::fs::write(app.join("Contents/MacOS/Tantalum"), b"bin").unwrap();
        let staging = tmp.path().join("stage");
        std::fs::create_dir_all(staging.join("leftover")).unwrap();
        super::stage_dmg(&app, &staging).unwrap();
        let mut names: Vec<_> =
            std::fs::read_dir(&staging).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect();
        names.sort();
        assert_eq!(names, ["Applications", "Tantalum.app"]);
        assert_eq!(std::fs::read(staging.join("Tantalum.app/Contents/MacOS/Tantalum")).unwrap(), b"bin");
        assert_eq!(std::fs::read_link(staging.join("Applications")).unwrap(), std::path::Path::new("/Applications"));
    }

    #[test]
    fn finds_only_processes_whose_executable_is_inside_the_app() {
        let app = std::path::Path::new("/w/dist/Tantalum.app");
        let ps = "  101 /w/dist/Tantalum.app/Contents/MacOS/Tantalum Browser --flag\n\
                  102 /w/dist/Tantalum.app/Contents/Frameworks/X.framework/Helpers/H --type=gpu\n\
                  103 /w/test-dist/Tantalum Test.app/Contents/MacOS/Tantalum Browser\n\
                  104 /usr/bin/open /w/dist/Tantalum.app/Contents/MacOS/Tantalum Browser\n\
                  105 /w/dist/Tantalum.app2/Contents/MacOS/x\n\
                  junk\n";
        assert_eq!(super::pids_running_from(ps, app), vec![101, 102]);
    }
}
