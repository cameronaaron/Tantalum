//! Checks that this Mac can build Chromium before hours are spent finding out.

use std::path::Path;
use std::process::{Command, Stdio};

/// Free space wanted in the work directory, in GiB. An estimate, not a
/// measurement: a history-free Chromium checkout plus an official build
/// output. Revise it with the size of the first real build.
pub const REQUIRED_FREE_GIB: u64 = 150;

/// One check's result.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Check {
    pub name: &'static str,
    pub ok: bool,
    pub detail: String,
}

fn output(cmd: &str, args: &[&str]) -> Option<String> {
    let out = Command::new(cmd).args(args).stdin(Stdio::null()).stderr(Stdio::null()).output().ok()?;
    out.status.success().then(|| String::from_utf8_lossy(&out.stdout).trim().to_owned())
}

/// Which Apple developer tools a build uses.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DevTools {
    /// Full Xcode, as `xcode-select` reports it.
    Xcode,
    /// The Command Line Tools, through the shim in `tantalum_macos::toolchain`.
    CommandLineTools,
}

/// Picks the tools for `--toolchain auto`: Xcode when `xcode-select -p`
/// names an Xcode app, the Command Line Tools otherwise.
#[must_use]
pub fn choose_dev_tools(developer_dir: Option<&str>) -> DevTools {
    match developer_dir {
        Some(d) if d.contains(".app/Contents/Developer") => DevTools::Xcode,
        _ => DevTools::CommandLineTools,
    }
}

/// Judges the developer tools: Xcode as `xcode-select` reports it, or else
/// the Command Line Tools at `clt`, which must have an SDK and every tool
/// the build runs.
#[must_use]
pub fn judge_dev_tools(developer_dir: Option<&str>, clt: &Path) -> Check {
    if choose_dev_tools(developer_dir) == DevTools::Xcode {
        return Check {
            name: "developer tools",
            ok: true,
            detail: format!("Xcode at {}", developer_dir.unwrap_or("")),
        };
    }
    let missing = tantalum_macos::toolchain::missing_tools(clt);
    let sdk = tantalum_macos::toolchain::find_sdk(clt);
    match (missing.is_empty(), sdk) {
        (true, Ok(sdk)) => Check {
            name: "developer tools",
            ok: true,
            detail: format!(
                "Command Line Tools at {}, macOS SDK {} ({}); no Xcode needed",
                clt.display(),
                sdk.version,
                sdk.build
            ),
        },
        (_, Err(e)) => {
            Check { name: "developer tools", ok: false, detail: format!("{e}; run `xcode-select --install`") }
        }
        (false, Ok(_)) => Check {
            name: "developer tools",
            ok: false,
            detail: format!("the Command Line Tools at {} lack {missing:?}", clt.display()),
        },
    }
}

/// Judges free space in bytes.
#[must_use]
pub fn judge_free_space(free_bytes: Option<u64>, where_: &Path) -> Check {
    let gib = free_bytes.map(|b| b / (1024 * 1024 * 1024));
    match gib {
        None => Check { name: "disk", ok: false, detail: format!("cannot read free space at {}", where_.display()) },
        Some(g) => Check {
            name: "disk",
            ok: g >= REQUIRED_FREE_GIB,
            detail: format!("{g} GiB free at {} (want {REQUIRED_FREE_GIB} GiB)", where_.display()),
        },
    }
}

/// Free bytes on the file system holding `path` (or its nearest existing ancestor).
#[must_use]
pub fn free_bytes(path: &Path) -> Option<u64> {
    let existing = path.ancestors().find(|p| p.exists())?;
    let st = rustix::fs::statvfs(existing).ok()?;
    Some(st.f_bavail.saturating_mul(st.f_frsize))
}

/// Runs every check.
#[must_use]
pub fn run(work: &Path, depot_tools: &Path) -> Vec<Check> {
    let developer_dir = output("/usr/bin/xcode-select", &["-p"]);
    let mut checks = vec![judge_dev_tools(developer_dir.as_deref(), Path::new(tantalum_macos::toolchain::DEFAULT_CLT))];
    checks.push(judge_free_space(free_bytes(work), work));
    // No git-lfs: depot_tools commands run with the LFS filter off (`git_lfs_off`).
    for (name, cmd) in [("git", "git"), ("python3", "python3")] {
        let v = output(cmd, &["--version"]);
        checks.push(Check { name, ok: v.is_some(), detail: v.unwrap_or_else(|| format!("{cmd} not found")) });
    }
    let gclient = depot_tools.join("gclient");
    checks.push(Check {
        name: "depot_tools",
        ok: gclient.is_file(),
        detail: if gclient.is_file() {
            depot_tools.display().to_string()
        } else {
            "absent; `tantalum-build fetch` clones it".into()
        },
    });
    checks
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn xcode_is_used_only_when_xcode_select_names_it() {
        assert_eq!(choose_dev_tools(Some("/Applications/Xcode-beta.app/Contents/Developer")), DevTools::Xcode);
        assert_eq!(choose_dev_tools(Some("/Library/Developer/CommandLineTools")), DevTools::CommandLineTools);
        assert_eq!(choose_dev_tools(None), DevTools::CommandLineTools);
    }

    #[test]
    fn the_command_line_tools_pass_only_when_complete() {
        let dir = tempfile::tempdir().unwrap();
        let clt = dir.path();
        let check = || judge_dev_tools(Some("/Library/Developer/CommandLineTools"), clt);
        assert!(!check().ok, "empty directory");
        let sdk = clt.join("SDKs/MacOSX27.3.sdk/System/Library/CoreServices");
        std::fs::create_dir_all(&sdk).unwrap();
        let mut d = plist::Dictionary::new();
        d.insert("ProductVersion".into(), plist::Value::String("27.3".into()));
        d.insert("ProductBuildVersion".into(), plist::Value::String("26C57".into()));
        plist::Value::Dictionary(d).to_file_xml(sdk.join("SystemVersion.plist")).unwrap();
        assert!(!check().ok, "SDK but no tools");
        for (dir, tools) in [
            ("usr/bin", tantalum_macos::toolchain::REQUIRED_TOOLS),
            ("usr/libexec", tantalum_macos::toolchain::REQUIRED_LIBEXEC),
        ] {
            std::fs::create_dir_all(clt.join(dir)).unwrap();
            for t in tools {
                std::fs::write(clt.join(dir).join(t), b"").unwrap();
            }
        }
        let ok = check();
        assert!(ok.ok && ok.detail.contains("27.3"), "{ok:?}");
    }

    #[test]
    fn free_space_is_compared_in_gib() {
        let gib = 1024 * 1024 * 1024;
        assert!(judge_free_space(Some(REQUIRED_FREE_GIB * gib), Path::new("/")).ok);
        assert!(!judge_free_space(Some(REQUIRED_FREE_GIB * gib - 1), Path::new("/")).ok);
        assert!(!judge_free_space(None, Path::new("/")).ok);
    }

    #[test]
    fn free_space_is_readable_for_a_path_that_does_not_exist_yet() {
        assert!(free_bytes(Path::new("/tmp/trivalent-does-not-exist/a/b")).is_some());
    }
}
