//! Getting Chromium's source: a depot_tools `gclient` checkout pinned to the
//! release tag, with the macOS toolchain hooks. (Linux uses a pre-pruned
//! tarball that has no macOS toolchain.)

use serde::Deserialize;
use thiserror::Error;

/// depot_tools, cloned into the work directory when absent.
pub const DEPOT_TOOLS_URL: &str = "https://chromium.googlesource.com/chromium/tools/depot_tools.git";
/// Chromium's source repository.
pub const CHROMIUM_URL: &str = "https://chromium.googlesource.com/chromium/src.git";
/// The Linux build's source package in Trivalent's COPR. Its newest successful
/// build is the Chromium version the patch series currently targets.
pub const TRIVALENT_SOURCE_URL: &str = "https://copr.fedorainfracloud.org/api_3/package/?ownername=secureblue&projectname=trivalent&packagename=trivalent-chromium-clean-source&with_latest_succeeded_build=true";
/// Chrome's release API: the newest stable version for macOS.
pub const MAC_STABLE_URL: &str =
    "https://versionhistory.googleapis.com/v1/chrome/platforms/mac/channels/stable/versions?pageSize=1";
/// Chrome's release API: the newest beta version for macOS.
pub const MAC_BETA_URL: &str =
    "https://versionhistory.googleapis.com/v1/chrome/platforms/mac/channels/beta/versions?pageSize=1";

/// Which Chromium version to check out.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Source {
    /// The version this branch's patch series targets (`series`), recorded
    /// in `macos/chromium-version.txt`. The default.
    Series,
    /// The version the Linux build packages now (`trivalent`). The shared
    /// patches follow it upstream; a branch whose series moved does not.
    Trivalent,
    /// The newest macOS stable release (`mac-stable`). It can run ahead of
    /// Trivalent, even by a major version: move the series with `rebase`.
    MacStable,
    /// The newest macOS beta (`mac-beta`), about one major version ahead of stable.
    MacBeta,
    /// An exact version.
    Exact(String),
}

impl Source {
    /// Parses `series`, `trivalent`, `mac-stable`, `mac-beta` or a version
    /// such as `159.0.8154.112`.
    ///
    /// # Errors
    /// [`VersionError::Malformed`] for anything else.
    pub fn parse(s: &str) -> Result<Self, VersionError> {
        match s {
            "series" => Ok(Self::Series),
            "trivalent" => Ok(Self::Trivalent),
            "mac-stable" => Ok(Self::MacStable),
            "mac-beta" => Ok(Self::MacBeta),
            v => Ok(Self::Exact(validate_version(v)?.to_owned())),
        }
    }

    /// The URL to ask, or `None` for an exact version or the series (whose
    /// answer is the recorded file's text).
    #[must_use]
    pub fn url(&self) -> Option<&'static str> {
        match self {
            Self::Trivalent => Some(TRIVALENT_SOURCE_URL),
            Self::MacStable => Some(MAC_STABLE_URL),
            Self::MacBeta => Some(MAC_BETA_URL),
            Self::Exact(_) | Self::Series => None,
        }
    }

    /// Resolves the version from the answer fetched from [`Source::url`],
    /// or for [`Source::Series`] from the text of `macos/chromium-version.txt`.
    ///
    /// # Errors
    /// [`VersionError`] if the answer has no valid version.
    pub fn resolve(&self, answer: Option<&str>) -> Result<String, VersionError> {
        match (self, answer) {
            (Self::Exact(v), _) => Ok(v.clone()),
            (Self::Series, Some(text)) => Ok(validate_version(text.trim())?.to_owned()),
            (Self::Trivalent, Some(json)) => parse_copr(json),
            (Self::MacStable | Self::MacBeta, Some(json)) => parse_latest(json),
            (_, None) => Err(VersionError::NotFound),
        }
    }
}

#[derive(Debug, Error, PartialEq, Eq)]
pub enum VersionError {
    #[error("{0:?} is not a Chromium version (four dot-separated numbers)")]
    Malformed(String),
    #[error("no version found in the release API's answer")]
    NotFound,
    #[error("{0:?} is not a full git commit hash")]
    NotACommit(String),
}

/// Validates a version such as `160.0.8195.45`. It ends up in a git ref and a
/// Python file, so nothing but digits and dots is accepted.
///
/// # Errors
/// [`VersionError::Malformed`].
pub fn validate_version(v: &str) -> Result<&str, VersionError> {
    let parts: Vec<&str> = v.split('.').collect();
    let ok = parts.len() == 4
        && parts.iter().all(|p| !p.is_empty() && p.len() <= 6 && p.bytes().all(|b| b.is_ascii_digit()));
    if ok { Ok(v) } else { Err(VersionError::Malformed(v.to_owned())) }
}

#[derive(Deserialize)]
struct Releases {
    versions: Vec<Release>,
}

#[derive(Deserialize)]
struct Release {
    version: String,
}

/// The newest version in the release API's answer.
///
/// # Errors
/// [`VersionError`] if absent or malformed.
pub fn parse_latest(json: &str) -> Result<String, VersionError> {
    let r: Releases = serde_json::from_str(json).map_err(|_| VersionError::NotFound)?;
    let first = r.versions.into_iter().next().ok_or(VersionError::NotFound)?;
    Ok(validate_version(&first.version)?.to_owned())
}

#[derive(Deserialize)]
struct CoprPackage {
    builds: CoprBuilds,
}

#[derive(Deserialize)]
struct CoprBuilds {
    latest_succeeded: Option<CoprBuild>,
}

#[derive(Deserialize)]
struct CoprBuild {
    source_package: CoprSource,
}

#[derive(Deserialize)]
struct CoprSource {
    version: String,
}

/// The Chromium version of the newest successful clean-source build in
/// Trivalent's COPR. The package version is `<chromium version>-<release>`.
///
/// # Errors
/// [`VersionError`] if there is no successful build or its version is malformed.
pub fn parse_copr(json: &str) -> Result<String, VersionError> {
    let p: CoprPackage = serde_json::from_str(json).map_err(|_| VersionError::NotFound)?;
    let version = p.builds.latest_succeeded.ok_or(VersionError::NotFound)?.source_package.version;
    let chromium = version.split_once('-').map_or(version.as_str(), |(v, _release)| v);
    Ok(validate_version(chromium)?.to_owned())
}

/// The `.gclient` file for a checkout of `version`.
///
/// `checkout_pgo_profiles` is needed because official builds default to
/// profile-guided optimisation (`chrome_pgo_phase = 2`) and fail without the
/// profiles.
///
/// # Errors
/// [`VersionError::Malformed`].
pub fn gclient_file(version: &str) -> Result<String, VersionError> {
    let v = validate_version(version)?;
    Ok(format!(
        r#"solutions = [
  {{
    "name": "src",
    "url": "{CHROMIUM_URL}@refs/tags/{v}",
    "managed": False,
    "custom_deps": {{}},
    "custom_vars": {{
      "checkout_pgo_profiles": True,
    }},
  }},
]
target_os = ["mac"]
"#
    ))
}

/// `gclient sync` arguments for a shallow, history-free checkout.
///
/// Pass the tag's `commit` when `src` already has it: given a tag name,
/// gclient fetches every branch, which hangs on a shallow clone (measured:
/// 25 minutes, then nothing). A fresh checkout passes `None`.
///
/// # Errors
/// [`VersionError::Malformed`] or [`VersionError::NotACommit`].
pub fn sync_args(version: &str, commit: Option<&str>) -> Result<Vec<String>, VersionError> {
    validate_version(version)?;
    let revision = match commit {
        Some(c) if is_commit(c) => {
            format!("src@{c}")
        }
        Some(c) => return Err(VersionError::NotACommit(c.to_owned())),
        None => format!("src@refs/tags/{version}"),
    };
    Ok(vec![
        "sync".into(),
        "--nohooks".into(),
        "--no-history".into(),
        "--shallow".into(),
        "--revision".into(),
        revision,
    ])
}

/// `gclient sync` arguments for moving an existing checkout to `version`:
/// as [`sync_args`], plus `--reset` to drop local edits (branding) first.
///
/// # Errors
/// As [`sync_args`].
pub fn resync_args(version: &str, commit: Option<&str>) -> Result<Vec<String>, VersionError> {
    let mut args = sync_args(version, commit)?;
    args.push("--reset".into());
    Ok(args)
}

/// `git` arguments that fetch only `version`'s tag, one commit deep, into an
/// existing shallow `src`, so that [`sync_args`] can be given its hash.
///
/// # Errors
/// [`VersionError::Malformed`].
pub fn tag_fetch_args(version: &str) -> Result<Vec<String>, VersionError> {
    validate_version(version)?;
    Ok(vec![
        "fetch".into(),
        "--depth=1".into(),
        "--no-tags".into(),
        "origin".into(),
        format!("+refs/tags/{version}:refs/tags/{version}"),
    ])
}

/// A full commit hash as git prints it: 40 lowercase hex digits.
fn is_commit(s: &str) -> bool {
    s.len() == 40 && s.bytes().all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
}

/// Git dependencies not at the commit DEPS pins, from `gclient revinfo`
/// (`pinned`) and `gclient revinfo --actual` (`actual`), one
/// `path: url@revision` line each. Only entries pinned to a commit hash are
/// compared: `src` is pinned to a tag, and CIPD and storage entries are
/// listed in different forms by the two commands.
///
/// gclient can report success with a dependency left broken: one whose
/// first checkout failed keeps its `.git` directory, and later syncs skip it.
#[must_use]
pub fn mismatched_deps(pinned: &str, actual: &str) -> Vec<String> {
    fn entries(text: &str) -> impl Iterator<Item = (&str, &str)> {
        text.lines().filter_map(|l| {
            let (path, rest) = l.split_once(": ")?;
            Some((path, rest.rsplit_once('@')?.1))
        })
    }
    let actual: std::collections::HashMap<&str, &str> = entries(actual).collect();
    entries(pinned)
        .filter(|(_, rev)| is_commit(rev))
        .filter_map(|(path, rev)| match actual.get(path) {
            Some(have) if *have == rev => None,
            Some(have) => Some(format!("{path}: at {have}, DEPS pins {rev}")),
            None => Some(format!("{path}: not checked out (DEPS pins {rev})")),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn deps_off_their_pin_are_listed_and_tags_and_cipd_ignored() {
        let a = "a".repeat(40);
        let b = "b".repeat(40);
        let pinned = format!(
            "src: https://h/src.git@refs/tags/159.0.8154.112\n\
             src/v8: https://h/v8.git@{a}\n\
             src/third_party/litert/src: https://h/LiteRT.git@{a}\n\
             src/third_party/gone: https://h/gone.git@{b}\n\
             src/buildtools/mac:gn/gn/mac-${{arch}}: https://cipd/gn/gn/mac-${{arch}}@git_revision:{a}\n"
        );
        let actual = format!(
            "src: https://h/src.git@{b}\n\
             src/v8: https://h/v8.git@{a}\n\
             src/third_party/litert/src: https://h/LiteRT.git@{b}\n\
             src/buildtools/mac:gn/gn/mac-${{arch}}: https://cipd/p/gn/gn/mac-arm64/+/xyz\n"
        );
        assert_eq!(
            mismatched_deps(&pinned, &actual),
            [
                format!("src/third_party/litert/src: at {b}, DEPS pins {a}"),
                format!("src/third_party/gone: not checked out (DEPS pins {b})"),
            ]
        );
        assert!(mismatched_deps(&actual, &actual).is_empty());
    }

    #[test]
    fn versions_are_four_numbers_only() {
        assert_eq!(validate_version("160.0.8195.45"), Ok("160.0.8195.45"));
        for bad in ["160.0.8195", "160.0.8195.45.1", "160.0.8195.x", "160.0.8195.45\"]", "", "1..2.3"] {
            assert!(validate_version(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn the_release_api_answer_parses() {
        // Shape of the real answer (fetched 2026-12-18).
        let json = r#"{"versions":[{"name":"chrome/platforms/mac/channels/stable/versions/160.0.8195.45","version": "160.0.8195.45"}],"nextPageToken":"x"}"#;
        assert_eq!(parse_latest(json).unwrap(), "160.0.8195.45");
        assert_eq!(parse_latest("{}"), Err(VersionError::NotFound));
        assert!(parse_latest(r#"{"version":"1; rm -rf /"}"#).is_err());
    }

    #[test]
    fn the_copr_answer_gives_the_chromium_version() {
        // Shape of the real answer (fetched 2026-12-18), trimmed.
        let json = r#"{"id":1,"name":"trivalent-chromium-clean-source","builds":{"latest":null,"latest_succeeded":{"id":11543144,"state":"succeeded","source_package":{"name":"trivalent-chromium-clean-source","url":"https://example.invalid/x.src.rpm","version":"159.0.8154.112-898769"}}}}"#;
        assert_eq!(parse_copr(json).unwrap(), "159.0.8154.112");
        let none = r#"{"builds":{"latest":null,"latest_succeeded":null}}"#;
        assert_eq!(parse_copr(none), Err(VersionError::NotFound));
        let evil = json.replace("159.0.8154.112-898769", "159.0.8154.112\"; import os-1");
        assert!(parse_copr(&evil).is_err());
    }

    #[test]
    fn sources_resolve_to_versions() {
        assert_eq!(Source::parse("trivalent"), Ok(Source::Trivalent));
        assert_eq!(Source::parse("series"), Ok(Source::Series));
        assert_eq!(Source::Series.url(), None);
        assert_eq!(Source::Series.resolve(Some("161.0.8219.4\n")).unwrap(), "161.0.8219.4");
        assert!(Source::Series.resolve(Some("161.0.8219")).is_err());
        assert_eq!(Source::Series.resolve(None), Err(VersionError::NotFound));
        assert_eq!(Source::parse("mac-stable"), Ok(Source::MacStable));
        assert_eq!(Source::parse("mac-beta"), Ok(Source::MacBeta));
        assert_eq!(Source::MacBeta.url(), Some(MAC_BETA_URL));
        assert_eq!(Source::parse("159.0.8154.112"), Ok(Source::Exact("159.0.8154.112".into())));
        assert!(Source::parse("latest").is_err(), "ambiguous: say which channel");
        assert_eq!(Source::Trivalent.url(), Some(TRIVALENT_SOURCE_URL));
        assert_eq!(Source::Exact("1.2.3.4".into()).url(), None);
        assert_eq!(Source::Exact("1.2.3.4".into()).resolve(None).unwrap(), "1.2.3.4");
        assert_eq!(Source::Trivalent.resolve(None), Err(VersionError::NotFound));
    }

    #[test]
    fn the_gclient_file_pins_the_tag_and_requests_pgo_profiles() {
        let f = gclient_file("160.0.8195.45").unwrap();
        assert!(f.contains("src.git@refs/tags/160.0.8195.45"));
        assert!(f.contains("\"checkout_pgo_profiles\": True"));
        assert!(f.contains("target_os = [\"mac\"]"));
        assert!(gclient_file("160\"; import os").is_err());
    }

    const COMMIT: &str = "320e043c27115e490236803d38a3bac84239eff5";

    #[test]
    fn sync_pins_the_commit_when_src_has_it_and_the_tag_otherwise() {
        let pinned = sync_args("159.0.8154.112", Some(COMMIT)).unwrap();
        assert_eq!(pinned.last().unwrap(), &format!("src@{COMMIT}"));
        assert!(!pinned.iter().any(|a| a.contains("refs/tags")), "{pinned:?}");
        let fresh = sync_args("159.0.8154.112", None).unwrap();
        assert_eq!(fresh.last().unwrap(), "src@refs/tags/159.0.8154.112");
        for args in [&pinned, &fresh] {
            assert!(args.contains(&"--no-history".to_owned()) && args.contains(&"--nohooks".to_owned()));
        }
        assert_eq!(resync_args("159.0.8154.112", Some(COMMIT)).unwrap().last().unwrap(), "--reset");
    }

    #[test]
    fn only_a_full_lowercase_hash_or_a_version_reaches_gclient() {
        for bad in ["320e043c", "refs/heads/main", &COMMIT.to_uppercase(), &format!("{COMMIT} --jobs=1"), ""] {
            assert!(matches!(sync_args("159.0.8154.112", Some(bad)), Err(VersionError::NotACommit(_))), "{bad:?}");
        }
        assert!(sync_args("159; rm", None).is_err());
        assert!(tag_fetch_args("159.0.8154.112 --upload-pack=x").is_err());
    }

    #[test]
    fn the_tag_fetch_is_one_commit_of_one_tag() {
        let args = tag_fetch_args("161.0.8219.4").unwrap();
        assert_eq!(
            args,
            ["fetch", "--depth=1", "--no-tags", "origin", "+refs/tags/161.0.8219.4:refs/tags/161.0.8219.4"]
        );
    }
}
