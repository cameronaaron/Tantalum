//! Builds Chromium with the Command Line Tools instead of Xcode.
//!
//! Chromium takes its compiler and linker from its own download. The macOS SDK
//! and the tools it needs ([`REQUIRED_TOOLS`], plus `migcom`) come from the
//! Command Line Tools. Two checks still expect full Xcode: `sdk_info.py` runs
//! `xcodebuild -version` when `use_system_xcode = true`, and `find_sdk.py`
//! expects Xcode's directory layout. [`install_shim`] builds the "hermetic
//! Xcode" layout Chromium reads when `use_system_xcode = false`, out of
//! symlinks into the Command Line Tools, and [`gn_args`] points the build at
//! it. `ibtool`, `actool` and `metal` are used only by iOS targets.
//!
//! `xcrun` does not accept the shim as a developer directory, so only
//! Chromium's iOS wrapper runs tools through it. Clang modules are off because
//! Chromium's pinned module maps may not match the SDK the Command Line Tools
//! ship. Plain headers work with any SDK, only more slowly.
//!
//! Checked on macOS 27.4 with Command Line Tools 27.3: a program linked
//! against the shim's SDK. A full `gn gen` and compile have not run yet.

use std::fs;
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};

use plist::{Dictionary, Value};
use thiserror::Error;

use crate::gn::{Arg, Value as GnValue};

/// Where `xcode-select` installs the Command Line Tools.
pub const DEFAULT_CLT: &str = "/Library/Developer/CommandLineTools";

/// The hermetic Xcode path Chromium reads, relative to `src/`.
pub const SHIM_IN_SRC: &str = "build/mac_files/xcode_binaries";

/// Present only in a shim this module built; nothing else is ever replaced.
pub const MARKER: &str = ".trivalent-command-line-tools-shim";

/// Tools Chromium's macOS build runs from the toolchain `bin` directory
/// (`mac_bin_path`).
pub const REQUIRED_TOOLS: &[&str] =
    &["nm", "mig", "gperf", "libtool", "otool", "strip", "size", "dsymutil", "lipo", "install_name_tool"];

/// Run by `mig` from `../libexec` relative to the tools (crashpad's BUILD.gn).
pub const REQUIRED_LIBEXEC: &[&str] = &["migcom"];

#[derive(Debug, Error)]
pub enum ToolchainError {
    #[error("{0}: {1}")]
    Io(PathBuf, std::io::Error),
    #[error("no macOS SDK under {0}")]
    NoSdk(PathBuf),
    #[error("{path}: {why}")]
    BadSdk { path: PathBuf, why: String },
    #[error("the Command Line Tools at {root} lack {missing:?}")]
    MissingTools { root: PathBuf, missing: Vec<String> },
    #[error("{0} exists and was not made by tantalum-build; move it away to use the Command Line Tools")]
    NotOurs(PathBuf),
}

/// A macOS SDK inside the Command Line Tools.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Sdk {
    /// The real (not symlinked) `MacOSX<version>.sdk` directory.
    pub path: PathBuf,
    /// `ProductVersion`, e.g. `27.3`.
    pub version: String,
    /// `ProductBuildVersion`, e.g. `26C57`.
    pub build: String,
}

fn io(path: &Path) -> impl FnOnce(std::io::Error) -> ToolchainError + '_ {
    move |e| ToolchainError::Io(path.to_path_buf(), e)
}

/// `27.3` → `(27, 3)`; `None` if it is not `<major>.<minor>`.
fn parse_version(v: &str) -> Option<(u32, u32)> {
    let (a, b) = v.split_once('.')?;
    Some((a.parse().ok()?, b.parse().ok()?))
}

/// The newest `MacOSX<major>.<minor>.sdk` in `<clt>/SDKs` that is a real
/// directory, with its version read from the SDK itself.
///
/// # Errors
/// No SDK, or one whose `SystemVersion.plist` disagrees with its name.
pub fn find_sdk(clt: &Path) -> Result<Sdk, ToolchainError> {
    let dir = clt.join("SDKs");
    let mut best: Option<((u32, u32), PathBuf)> = None;
    for entry in fs::read_dir(&dir).map_err(io(&dir))? {
        let path = entry.map_err(io(&dir))?.path();
        let meta = fs::symlink_metadata(&path).map_err(io(&path))?;
        let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
        let Some(v) = name.strip_prefix("MacOSX").and_then(|n| n.strip_suffix(".sdk")).and_then(parse_version) else {
            continue;
        };
        if meta.is_dir() && best.as_ref().is_none_or(|(b, _)| v > *b) {
            best = Some((v, path));
        }
    }
    let ((major, minor), path) = best.ok_or_else(|| ToolchainError::NoSdk(dir.clone()))?;
    let plist = path.join("System/Library/CoreServices/SystemVersion.plist");
    let bad = |why: String| ToolchainError::BadSdk { path: plist.clone(), why };
    let d = Value::from_file(&plist).map_err(|e| bad(e.to_string()))?;
    let d = d.as_dictionary().ok_or_else(|| bad("not a dictionary".into()))?;
    let get = |k: &str| d.get(k).and_then(Value::as_string).map(str::to_owned).ok_or_else(|| bad(format!("no {k}")));
    let (version, build) = (get("ProductVersion")?, get("ProductBuildVersion")?);
    if parse_version(&version) != Some((major, minor)) {
        return Err(bad(format!("ProductVersion {version} does not match the directory name")));
    }
    Ok(Sdk { path, version, build })
}

/// The tools from [`REQUIRED_TOOLS`] and [`REQUIRED_LIBEXEC`] that `clt` lacks.
#[must_use]
pub fn missing_tools(clt: &Path) -> Vec<String> {
    let bins = REQUIRED_TOOLS.iter().map(|t| format!("usr/bin/{t}"));
    let libexec = REQUIRED_LIBEXEC.iter().map(|t| format!("usr/libexec/{t}"));
    bins.chain(libexec).filter(|rel| !clt.join(rel).is_file()).collect()
}

/// Builds the hermetic-Xcode layout at `dest` as symlinks into `clt`.
/// Replaces an earlier shim, but nothing else.
///
/// # Errors
/// Missing tools, a `dest` this module did not make, or I/O errors.
pub fn install_shim(dest: &Path, clt: &Path, sdk: &Sdk) -> Result<(), ToolchainError> {
    let missing = missing_tools(clt);
    if !missing.is_empty() {
        return Err(ToolchainError::MissingTools { root: clt.to_path_buf(), missing });
    }
    if let Ok(meta) = fs::symlink_metadata(dest) {
        if !meta.is_dir() || !dest.join(MARKER).is_file() {
            return Err(ToolchainError::NotOurs(dest.to_path_buf()));
        }
        // The shim holds only symlinks and two small files, and remove_dir_all
        // does not follow symlinks.
        fs::remove_dir_all(dest).map_err(io(dest))?;
    }
    let developer = dest.join("Contents/Developer");
    let sdks = developer.join("Platforms/MacOSX.platform/Developer/SDKs");
    let toolchain = developer.join("Toolchains/XcodeDefault.xctoolchain");
    for d in [&sdks, &toolchain] {
        fs::create_dir_all(d).map_err(io(d))?;
    }
    let marker = dest.join(MARKER);
    let note = format!(
        "Made by tantalum-build from {}: a stand-in for Xcode, so Chromium builds with the Command Line Tools.\n",
        clt.display()
    );
    fs::write(&marker, note).map_err(io(&marker))?;

    let mut version = Dictionary::new();
    version.insert("CFBundleShortVersionString".into(), Value::String(sdk.version.clone()));
    version.insert("ProductBuildVersion".into(), Value::String(sdk.build.clone()));
    let version_plist = dest.join("Contents/version.plist");
    Value::Dictionary(version)
        .to_file_xml(&version_plist)
        .map_err(|e| ToolchainError::Io(version_plist.clone(), std::io::Error::other(e.to_string())))?;

    let links = [
        (sdk.path.clone(), sdks.join(format!("MacOSX{}.sdk", sdk.version))),
        (sdk.path.clone(), sdks.join("MacOSX.sdk")),
        (clt.join("usr"), toolchain.join("usr")),
        (clt.join("usr"), developer.join("usr")),
    ];
    for (target, link) in links {
        symlink(&target, &link).map_err(io(&link))?;
    }
    Ok(())
}

/// GN arguments that point the build at a shim made for `sdk`.
#[must_use]
pub fn gn_args(sdk: &Sdk) -> Vec<Arg> {
    vec![
        Arg {
            key: "use_system_xcode",
            value: GnValue::Bool(false),
            why: "Command Line Tools: read the hermetic-Xcode shim at build/mac_files/xcode_binaries",
        },
        Arg {
            key: "mac_sdk_official_version",
            value: GnValue::Str(sdk.version.clone()),
            why: "Command Line Tools: the SDK version the shim links to",
        },
        Arg {
            key: "mac_sdk_official_build_version",
            value: GnValue::Str(sdk.build.clone()),
            why: "Command Line Tools: that SDK's build",
        },
        Arg {
            key: "use_clang_modules",
            value: GnValue::Bool(false),
            why: "Command Line Tools: Chromium's prebuilt module maps target its pinned SDK, not this one",
        },
        Arg {
            key: ANGLE_PREBUILD_SHADERS,
            value: GnValue::Bool(false),
            why: "Command Line Tools: no Metal compiler, so ANGLE compiles its internal shaders at startup, as on iOS",
        },
    ]
}

/// Paths into the shim that the generated build's commands name but `exists`
/// reports absent. Each is a tool or file the Command Line Tools lack, and the
/// step using it would fail partway through the compile, as ANGLE's `metal`
/// did. `exists` is asked once per distinct path.
pub fn missing_shim_paths(ninja: &str, exists: impl Fn(&str) -> bool) -> std::collections::BTreeSet<&str> {
    let stop = |c: char| c.is_whitespace() || matches!(c, '"' | '\'' | ',' | '=' | ':' | ';');
    let mut named = std::collections::BTreeSet::new();
    let mut from = 0;
    while let Some(i) = ninja[from..].find(SHIM_IN_SRC) {
        let at = from + i;
        let token_start = ninja[..at].rfind(stop).map_or(0, |j| j + 1);
        let end = ninja[at..].find(stop).map_or(ninja.len(), |j| at + j);
        let token = &ninja[token_start..end];
        // The path proper starts at its first `.` or `/`, or at the shim.
        let path_start = token.find(['.', '/']).filter(|&k| k < at - token_start).unwrap_or(at - token_start);
        named.insert(&token[path_start..]);
        from = end;
    }
    named.into_iter().filter(|p| !exists(p)).collect()
}

/// The setting `add-angle-metal-shader-prebuild-switch.patch` adds to ANGLE.
pub const ANGLE_PREBUILD_SHADERS: &str = "angle_metal_prebuild_internal_shaders";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shim_paths_the_build_names_but_lacks_are_found() {
        let ninja = "rule x\n  command = python3 ../../a.py --metal ../../build/mac_files/xcode_binaries/Contents/Developer/\
                     Toolchains/XcodeDefault.xctoolchain/usr/bin/metal -o out\n\
                     build a: x \"../../build/mac_files/xcode_binaries/usr/bin/gperf\" \
                     -isysroot=../../build/mac_files/xcode_binaries/SDK,../../build/mac_files/xcode_binaries/usr/bin/\n";
        let have = ["../../build/mac_files/xcode_binaries/usr/bin/gperf", "../../build/mac_files/xcode_binaries/SDK"];
        let missing = missing_shim_paths(ninja, |p| have.contains(&p) || p.ends_with('/'));
        assert_eq!(
            missing.into_iter().collect::<Vec<_>>(),
            [
                "../../build/mac_files/xcode_binaries/Contents/Developer/Toolchains/XcodeDefault.xctoolchain/usr/bin/metal"
            ]
        );
        assert!(missing_shim_paths("no shim here", |_| false).is_empty());
        let flags = "-F../../build/mac_files/xcode_binaries/F -Lbuild/mac_files/xcode_binaries/L";
        assert_eq!(
            missing_shim_paths(flags, |_| false).into_iter().collect::<Vec<_>>(),
            ["../../build/mac_files/xcode_binaries/F", "build/mac_files/xcode_binaries/L"]
        );
    }

    /// gn only warns about a setting nothing declares, so a renamed or
    /// dropped patch would silently bring back the build-time Metal compile.
    #[test]
    fn the_angle_setting_is_declared_by_the_patch() {
        let patch = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../patches/macos/trivalent/add-angle-metal-shader-prebuild-switch.patch");
        let text = std::fs::read_to_string(&patch).unwrap();
        assert!(text.contains(&format!("+  {ANGLE_PREBUILD_SHADERS} = true")), "{}", patch.display());
        assert!(text.contains(&format!("+    angle_has_build && {ANGLE_PREBUILD_SHADERS} &&")));
    }

    fn system_version(sdk: &Path, version: &str, build: &str) {
        let dir = sdk.join("System/Library/CoreServices");
        fs::create_dir_all(&dir).unwrap();
        let mut d = Dictionary::new();
        d.insert("ProductVersion".into(), Value::String(version.into()));
        d.insert("ProductBuildVersion".into(), Value::String(build.into()));
        Value::Dictionary(d).to_file_xml(dir.join("SystemVersion.plist")).unwrap();
    }

    /// A Command Line Tools tree laid out like the real one on macOS 27.4.
    fn fake_clt(root: &Path) -> PathBuf {
        let clt = root.join("CommandLineTools");
        let sdks = clt.join("SDKs");
        system_version(&sdks.join("MacOSX26.5.sdk"), "26.5", "25F70");
        system_version(&sdks.join("MacOSX27.3.sdk"), "27.3", "26C57");
        symlink("MacOSX27.3.sdk", sdks.join("MacOSX.sdk")).unwrap();
        symlink("MacOSX27.3.sdk", sdks.join("MacOSX27.sdk")).unwrap();
        // A newer-looking name that is only a symlink must not win.
        symlink("MacOSX26.5.sdk", sdks.join("MacOSX99.0.sdk")).unwrap();
        for dir in ["usr/bin", "usr/libexec"] {
            fs::create_dir_all(clt.join(dir)).unwrap();
        }
        for t in REQUIRED_TOOLS {
            fs::write(clt.join("usr/bin").join(t), b"").unwrap();
        }
        for t in REQUIRED_LIBEXEC {
            fs::write(clt.join("usr/libexec").join(t), b"").unwrap();
        }
        clt
    }

    #[test]
    fn the_newest_real_sdk_is_chosen_and_read_from_the_sdk() {
        let dir = tempfile::tempdir().unwrap();
        let clt = fake_clt(dir.path());
        let sdk = find_sdk(&clt).unwrap();
        assert_eq!((sdk.version.as_str(), sdk.build.as_str()), ("27.3", "26C57"));
        assert_eq!(sdk.path, clt.join("SDKs/MacOSX27.3.sdk"));
    }

    #[test]
    fn an_sdk_whose_contents_disagree_with_its_name_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let clt = fake_clt(dir.path());
        system_version(&clt.join("SDKs/MacOSX27.3.sdk"), "27.2", "X");
        assert!(matches!(find_sdk(&clt), Err(ToolchainError::BadSdk { .. })));
        assert!(matches!(find_sdk(&dir.path().join("none")), Err(ToolchainError::Io(..))));
    }

    #[test]
    fn the_shim_has_the_layout_chromium_reads() {
        let dir = tempfile::tempdir().unwrap();
        let clt = fake_clt(dir.path());
        let sdk = find_sdk(&clt).unwrap();
        let shim = dir.path().join("src").join(SHIM_IN_SRC);
        install_shim(&shim, &clt, &sdk).unwrap();

        // sdk_info.py: FillXcodeVersion.
        let v = Value::from_file(shim.join("Contents/version.plist")).unwrap();
        let v = v.as_dictionary().unwrap();
        assert_eq!(v.get("CFBundleShortVersionString").and_then(Value::as_string), Some("27.3"));
        assert_eq!(v.get("ProductBuildVersion").and_then(Value::as_string), Some("26C57"));
        // mac_sdk.gni: the SDK under mac_sdk_official_version, and mac_bin_path.
        let dev = shim.join("Contents/Developer");
        let sdk_dir = dev.join("Platforms/MacOSX.platform/Developer/SDKs");
        assert!(sdk_dir.join("MacOSX27.3.sdk/System/Library/CoreServices/SystemVersion.plist").is_file());
        assert!(sdk_dir.join("MacOSX.sdk/System/Library/CoreServices/SystemVersion.plist").is_file());
        let bin = dev.join("Toolchains/XcodeDefault.xctoolchain/usr/bin");
        for t in REQUIRED_TOOLS {
            assert!(bin.join(t).is_file(), "{t}");
        }
        // crashpad: migcom_path = mac_bin_path + "../libexec/migcom".
        assert!(bin.join("../libexec/migcom").is_file());
        let args = gn_args(&sdk);
        let get = |k: &str| args.iter().find(|a| a.key == k).map(|a| a.value.clone());
        assert_eq!(get("mac_sdk_official_version"), Some(GnValue::Str("27.3".into())));
        assert_eq!(get("use_system_xcode"), Some(GnValue::Bool(false)));
    }

    #[test]
    fn reinstalling_replaces_only_our_own_shim() {
        let dir = tempfile::tempdir().unwrap();
        let clt = fake_clt(dir.path());
        let sdk = find_sdk(&clt).unwrap();
        let shim = dir.path().join("xcode_binaries");
        install_shim(&shim, &clt, &sdk).unwrap();
        install_shim(&shim, &clt, &sdk).unwrap();
        // Removing the shim never reaches through its links.
        assert!(clt.join("usr/bin/nm").is_file() && sdk.path.is_dir());

        // A real hermetic Xcode (no marker) is never touched.
        let other = dir.path().join("real_xcode");
        fs::create_dir_all(other.join("Contents")).unwrap();
        fs::write(other.join("Contents/version.plist"), b"x").unwrap();
        assert!(matches!(install_shim(&other, &clt, &sdk), Err(ToolchainError::NotOurs(_))));
        assert_eq!(fs::read(other.join("Contents/version.plist")).unwrap(), b"x");
    }

    #[test]
    fn missing_tools_are_named_before_anything_is_written() {
        let dir = tempfile::tempdir().unwrap();
        let clt = fake_clt(dir.path());
        let sdk = find_sdk(&clt).unwrap();
        fs::remove_file(clt.join("usr/bin/gperf")).unwrap();
        fs::remove_file(clt.join("usr/libexec/migcom")).unwrap();
        assert_eq!(missing_tools(&clt), ["usr/bin/gperf", "usr/libexec/migcom"]);
        let shim = dir.path().join("shim");
        assert!(matches!(install_shim(&shim, &clt, &sdk), Err(ToolchainError::MissingTools { .. })));
        assert!(!shim.exists());
    }
}
