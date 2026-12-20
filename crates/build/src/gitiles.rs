//! Single Chromium files at any version from gitiles, without a checkout.
//!
//! `preview` only needs the few hundred files the series touches (about
//! 20 MB). Files under a gclient dependency come from that repository at the
//! revision `DEPS` pins.

use std::collections::BTreeMap;
use std::process::Command;

use base64::Engine as _;
use regex::Regex;
use thiserror::Error;

/// The gitiles host every Chromium repository is served from.
pub const HOST: &str = "https://chromium.googlesource.com";

#[derive(Debug, Error)]
pub enum GitilesError {
    #[error("curl: {0}")]
    Curl(String),
    #[error("{url}: HTTP {status}")]
    Http { url: String, status: String },
    #[error("{0}: the answer is not base64")]
    Decode(String),
    #[error("DEPS: {0}")]
    Deps(String),
}

/// Where a dependency lives: repository path on [`HOST`] and pinned revision.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Dep {
    pub repo: String,
    pub revision: String,
}

/// The gclient dependencies in `DEPS` that are fetched from [`HOST`], keyed by
/// their directory relative to `src/` (`v8`, `third_party/...`).
///
/// # Errors
/// A dependency names a revision variable that `DEPS` does not define.
pub fn parse_deps(deps: &str) -> Result<BTreeMap<String, Dep>, GitilesError> {
    let var = Regex::new(r"(?m)^\s*'([A-Za-z0-9_]+)':\s*'([^']*)',").map_err(|e| GitilesError::Deps(e.to_string()))?;
    let vars: BTreeMap<&str, &str> =
        var.captures_iter(deps).filter_map(|c| Some((c.get(1)?.as_str(), c.get(2)?.as_str()))).collect();
    let entry = Regex::new(
        r"'src/([^']+)':\s*(?:\{\s*'url':\s*)?Var\('chromium_git'\)\s*\+\s*'([^']+)'\s*\+\s*'@'\s*\+\s*(?:'([0-9a-f]{40})'|Var\('([A-Za-z0-9_]+)'\))",
    )
    .map_err(|e| GitilesError::Deps(e.to_string()))?;
    let mut out = BTreeMap::new();
    for c in entry.captures_iter(deps) {
        let (Some(dir), Some(repo)) = (c.get(1), c.get(2)) else { continue };
        let revision = match (c.get(3), c.get(4)) {
            (Some(rev), _) => rev.as_str().to_owned(),
            (None, Some(name)) => {
                (*vars.get(name.as_str()).ok_or_else(|| GitilesError::Deps(format!("no var {}", name.as_str())))?)
                    .to_owned()
            }
            (None, None) => continue,
        };
        let repo = repo.as_str().trim_end_matches(".git").to_owned();
        out.insert(dir.as_str().to_owned(), Dep { repo, revision });
    }
    Ok(out)
}

/// The gitiles URL (base64 `?format=TEXT`) for `path` (relative to `src/`) at
/// Chromium `version`, honouring dependencies: the longest dependency directory
/// containing the path wins.
#[must_use]
pub fn file_url(version: &str, deps: &BTreeMap<String, Dep>, path: &str) -> String {
    let owner = deps
        .iter()
        .filter(|(dir, _)| path.strip_prefix(dir.as_str()).is_some_and(|rest| rest.starts_with('/')))
        .max_by_key(|(dir, _)| dir.len());
    match owner {
        Some((dir, dep)) => {
            format!("{HOST}{}/+/{}/{}?format=TEXT", dep.repo, dep.revision, &path[dir.len() + 1..])
        }
        None => format!("{HOST}/chromium/src/+/refs/tags/{version}/{path}?format=TEXT"),
    }
}

/// Pause between requests, to stay a polite client of a shared server.
pub const PACE: std::time::Duration = std::time::Duration::from_millis(150);

/// Fetches one file: `Ok(None)` if the server says it does not exist.
/// Retries throttling and malformed answers a few times with growing waits.
///
/// # Errors
/// Network failures, other HTTP errors, or an answer that stays malformed.
pub fn fetch(url: &str) -> Result<Option<Vec<u8>>, GitilesError> {
    let mut wait = std::time::Duration::from_secs(2);
    let mut last = GitilesError::Curl("no attempt".into());
    for _ in 0..4 {
        std::thread::sleep(PACE);
        match fetch_once(url) {
            Ok(v) => return Ok(v),
            Err(e @ (GitilesError::Decode(_) | GitilesError::Curl(_))) => last = e,
            Err(GitilesError::Http { url, status }) if status == "429" || status.starts_with('5') => {
                last = GitilesError::Http { url, status };
            }
            Err(e) => return Err(e),
        }
        std::thread::sleep(wait);
        wait *= 2;
    }
    Err(last)
}

fn fetch_once(url: &str) -> Result<Option<Vec<u8>>, GitilesError> {
    let out = Command::new("/usr/bin/curl")
        .args(["-sS", "--proto", "=https", "-w", "\n%{http_code}", url])
        .output()
        .map_err(|e| GitilesError::Curl(e.to_string()))?;
    if !out.status.success() {
        return Err(GitilesError::Curl(String::from_utf8_lossy(&out.stderr).into_owned()));
    }
    decode_answer(url, &out.stdout)
}

/// Splits curl's output (body, then a line with the HTTP status) and decodes the body.
fn decode_answer(url: &str, stdout: &[u8]) -> Result<Option<Vec<u8>>, GitilesError> {
    let text = String::from_utf8_lossy(stdout);
    let (body, status) = text.rsplit_once('\n').unwrap_or(("", &text));
    match status.trim() {
        "200" => {
            let clean: String = body.chars().filter(|c| !c.is_whitespace()).collect();
            base64::engine::general_purpose::STANDARD.decode(&clean).map(Some).map_err(|e| {
                let start: String = body.chars().take(80).collect();
                GitilesError::Decode(format!("{url} ({e}; answer starts {start:?})"))
            })
        }
        "404" => Ok(None),
        other => Err(GitilesError::Http { url: url.to_owned(), status: other.to_owned() }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Excerpt of Chromium 159.0.8154.112's DEPS (fetched 2026-12-18).
    const DEPS: &str = r"
vars = {
  'chromium_git': 'https://chromium.googlesource.com',
  'v8_revision': 'ac27cdef9f6b34eb0df0842974001cc4fcca4dbc',
}
deps = {
  'src/third_party/search_engines_data/resources':
    Var('chromium_git') + '/external/search_engines_data.git' + '@' + '54e52a25f58421c226805a39507a42e2ff364b28',

  'src/third_party/search_engines_data/resources_internal': {
    'url': Var('chrome_git') + '/external/search_engines_data_internal.git' + '@' + '348335df388bf9a9634bca40a487e5ac07fc949b',
  },
  'src/v8':
    Var('chromium_git') + '/v8/v8.git' + '@' +  Var('v8_revision'),
}
";

    #[test]
    fn answers_decode_by_status() {
        // "// x\n" in base64, as gitiles sends it, then curl's status line.
        assert_eq!(decode_answer("u", b"Ly8geAo=\n200").unwrap(), Some(b"// x\n".to_vec()));
        assert_eq!(decode_answer("u", b"Not Found\n404").unwrap(), None);
        assert!(matches!(decode_answer("u", b"<html>quota</html>\n200"), Err(GitilesError::Decode(_))));
        assert!(matches!(decode_answer("u", b"busy\n429"), Err(GitilesError::Http { .. })));
    }

    #[test]
    fn deps_entries_resolve_literal_and_variable_revisions() {
        let deps = parse_deps(DEPS).unwrap();
        assert_eq!(
            deps["v8"],
            Dep { repo: "/v8/v8".into(), revision: "ac27cdef9f6b34eb0df0842974001cc4fcca4dbc".into() }
        );
        assert_eq!(deps["third_party/search_engines_data/resources"].repo, "/external/search_engines_data");
        // Internal (chrome_git) repositories are not public and are left out.
        assert!(!deps.contains_key("third_party/search_engines_data/resources_internal"));
    }

    #[test]
    fn files_come_from_the_repository_that_owns_them() {
        let deps = parse_deps(DEPS).unwrap();
        assert_eq!(
            file_url("159.0.8154.112", &deps, "v8/BUILD.gn"),
            "https://chromium.googlesource.com/v8/v8/+/ac27cdef9f6b34eb0df0842974001cc4fcca4dbc/BUILD.gn?format=TEXT"
        );
        assert_eq!(
            file_url("159.0.8154.112", &deps, "third_party/search_engines_data/resources/definitions/x.json"),
            "https://chromium.googlesource.com/external/search_engines_data/+/54e52a25f58421c226805a39507a42e2ff364b28/definitions/x.json?format=TEXT"
        );
        assert_eq!(
            file_url("159.0.8154.112", &deps, "chrome/BUILD.gn"),
            "https://chromium.googlesource.com/chromium/src/+/refs/tags/159.0.8154.112/chrome/BUILD.gn?format=TEXT"
        );
        // A sibling whose name only starts with a dependency's name is not inside it.
        assert!(file_url("1.2.3.4", &deps, "v8x/a").contains("/chromium/src/"));
    }
}
