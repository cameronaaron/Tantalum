//! Ad and tracker blocking for the macOS build.
//!
//! The lists in `macos/filters.toml` are compiled with Chromium's own
//! `ruleset_converter` and shipped inside the app as a preinstalled
//! component, which Chromium loads at startup. The code signature seals the
//! rules, and no C++ change is needed. The version follows the Linux package
//! (seconds since the epoch / 4000), so it always beats Google's ruleset.

use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::cmp::Ordering;
use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};
pub use tantalum_launcher::filters::{BundledIndex, BundledList, Category, valid_id};

/// The list manifest, relative to the repository.
pub const CONFIG: &str = "macos/filters.toml";
/// Where the component goes, relative to the framework's `Libraries`.
/// `GetRelativeInstallDir()` of `SubresourceFilterComponentInstallerPolicy`.
pub const COMPONENT_DIR: &str = "Subresource Filter/Unindexed Rules";
/// `kUnindexedRulesetDataFileName`.
pub const RULES_FILE: &str = "Filtering Rules";
/// `kUnindexedRulesetLicenseFileName`.
pub const LICENSE_FILE: &str = "LICENSE";
/// The component manifest `update_client::ReadManifest` reads.
pub const MANIFEST_FILE: &str = "manifest.json";
/// `kCurrentRulesetFormat`: Chromium ignores a component with any other.
pub const RULESET_FORMAT: u32 = 1;
/// The same notices, beside the app's other licences.
pub const NOTICE_IN_LICENSES: &str = "FILTER_LISTS.txt";
/// Where the prepared texts and their index go, inside `Contents/Resources`.
pub use tantalum_launcher::filters::{CONVERTER, INDEX_FILE, LISTS_DIR};

#[derive(Debug, thiserror::Error)]
pub enum FilterError {
    #[error("{CONFIG}: {0}")]
    Config(String),
    #[error("copr_script.sh: {0}")]
    Upstream(String),
    #[error("{0}: {1}")]
    Io(PathBuf, std::io::Error),
    #[error("{0}")]
    App(String),
}

/// The repository and commit whose `copr_script.sh` names the lists.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Pin {
    pub repo: String,
    pub commit: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct List {
    /// Stable name for the list: its file name in the app and its key in the
    /// user's settings. Never change one, or users' choices are lost.
    pub id: String,
    /// What Tantalum Control shows.
    pub name: String,
    pub url: String,
    pub category: Category,
    #[serde(default)]
    pub license: Option<String>,
    /// On unless the user switches it off.
    #[serde(default = "yes")]
    pub default: bool,
    /// Not in the Linux build's list; the app offers it as an extra.
    #[serde(default)]
    pub macos_only: bool,
    #[serde(default = "yes")]
    pub include: bool,
    #[serde(default)]
    pub reason: Option<String>,
}

const fn yes() -> bool {
    true
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    pub source: Pin,
    #[serde(rename = "list")]
    pub lists: Vec<List>,
}

impl Config {
    /// The lists the app carries, in order.
    pub fn included(&self) -> impl Iterator<Item = &List> {
        self.lists.iter().filter(|l| l.include)
    }

    /// The lists the Linux build compiles, in its order.
    pub fn linux(&self) -> impl Iterator<Item = &List> {
        self.lists.iter().filter(|l| !l.macos_only)
    }

    /// The raw URL of the pinned `copr_script.sh`.
    ///
    /// # Errors
    /// When `source.repo` is not a `https://github.com/<owner>/<repo>` URL.
    pub fn script_url(&self) -> Result<String, FilterError> {
        let path = self
            .source
            .repo
            .strip_prefix("https://github.com/")
            .map(|p| p.trim_end_matches('/').trim_end_matches(".git"))
            .filter(|p| p.split('/').count() == 2 && !p.split('/').any(str::is_empty))
            .ok_or_else(|| {
                FilterError::Config(format!("source.repo {:?} is not a GitHub repository", self.source.repo))
            })?;
        Ok(format!("https://raw.githubusercontent.com/{path}/{}/copr_script.sh", self.source.commit))
    }
}

/// Parses and checks `macos/filters.toml`.
///
/// # Errors
/// When the commit is not a full hash, a URL is not `https` or repeats, an
/// included list has no licence, or an excluded one gives no reason.
pub fn parse_config(text: &str) -> Result<Config, FilterError> {
    let config: Config = toml::from_str(text).map_err(|e| FilterError::Config(e.to_string()))?;
    let c = &config.source.commit;
    if c.len() != 40 || !c.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)) {
        return Err(FilterError::Config(format!("source.commit {c:?} is not a full commit hash")));
    }
    config.script_url()?;
    let mut seen = std::collections::BTreeSet::new();
    let mut ids = std::collections::BTreeSet::new();
    for l in &config.lists {
        if !l.url.starts_with("https://") {
            return Err(FilterError::Config(format!("{} is not an https URL", l.url)));
        }
        if !seen.insert(l.url.as_str()) {
            return Err(FilterError::Config(format!("{} is listed twice", l.url)));
        }
        if !valid_id(&l.id) {
            return Err(FilterError::Config(format!("{}: id {:?} must be a-z, 0-9 and -", l.url, l.id)));
        }
        if !ids.insert(l.id.as_str()) {
            return Err(FilterError::Config(format!("id {} is used twice", l.id)));
        }
        if l.name.trim().is_empty() {
            return Err(FilterError::Config(format!("{} has no name", l.id)));
        }
        let has = |s: &Option<String>| s.as_deref().is_some_and(|s| !s.trim().is_empty());
        if l.include && !has(&l.license) {
            return Err(FilterError::Config(format!("{} is included but names no licence", l.url)));
        }
        if !l.include && !has(&l.reason) {
            return Err(FilterError::Config(format!("{} is left out but gives no reason", l.url)));
        }
    }
    if !config.included().any(|l| l.default) {
        return Err(FilterError::Config("no included list is on by default".into()));
    }
    Ok(config)
}

/// The URLs in the `LIST_SOURCES=( ... )` array of `copr_script.sh`.
///
/// # Errors
/// When the array is missing, unterminated, empty or holds something other
/// than one double-quoted URL per line.
pub fn upstream_lists(script: &str) -> Result<Vec<String>, FilterError> {
    let mut lines = script.lines().map(str::trim);
    lines
        .find(|l| l.ends_with("LIST_SOURCES=(") && l.starts_with("declare"))
        .ok_or_else(|| FilterError::Upstream("no `declare -r LIST_SOURCES=(` line".into()))?;
    let mut urls = Vec::new();
    for line in lines {
        if line == ")" {
            if urls.is_empty() {
                return Err(FilterError::Upstream("LIST_SOURCES is empty".into()));
            }
            return Ok(urls);
        }
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let url = line
            .strip_prefix('"')
            .and_then(|l| l.strip_suffix('"'))
            .filter(|u| !u.contains('"') && !u.contains(char::is_whitespace))
            .ok_or_else(|| FilterError::Upstream(format!("unexpected line in LIST_SOURCES: {line}")))?;
        urls.push(url.to_owned());
    }
    Err(FilterError::Upstream("LIST_SOURCES is not closed".into()))
}

/// Fails unless the manifest's lists not marked `macos_only` are exactly the
/// upstream lists, in order.
///
/// # Errors
/// The first difference.
pub fn check_upstream(config: &Config, upstream: &[String]) -> Result<(), FilterError> {
    let ours: Vec<&str> = config.linux().map(|l| l.url.as_str()).collect();
    for (i, theirs) in upstream.iter().enumerate() {
        match ours.get(i) {
            Some(o) if *o == theirs => {}
            Some(o) => {
                return Err(FilterError::Config(format!("list {} is {o}; the Linux build has {theirs} there", i + 1)));
            }
            None => return Err(FilterError::Config(format!("the Linux build also compiles {theirs}"))),
        }
    }
    if let Some(extra) = ours.get(upstream.len()) {
        return Err(FilterError::Config(format!("{extra} is not in the Linux build")));
    }
    Ok(())
}

/// What a list's `!` comment header says about itself.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Header {
    pub title: Option<String>,
    pub version: Option<String>,
    /// The licence line as the list words it, whatever its language.
    pub license: Option<String>,
}

/// Reads the comment header at the top of a filter list.
pub fn header(text: &str) -> Header {
    let mut h = Header::default();
    for line in text.trim_start_matches('\u{feff}').lines().take(200) {
        let line = line.trim();
        if line.starts_with('[') {
            continue;
        }
        let Some(comment) = line.strip_prefix('!') else { break };
        let Some((key, value)) = comment.split_once(':') else { continue };
        let (key, value) = (key.trim().to_ascii_lowercase(), value.trim());
        if value.is_empty() {
            continue;
        }
        let slot = if key == "title" {
            &mut h.title
        } else if key == "version" {
            &mut h.version
        } else if ["licence", "license", "licenza", "lisens", "lizenz", "licencia", "licença"]
            .iter()
            .any(|w| key.split(|c: char| !c.is_alphabetic()).any(|part| part == *w))
        {
            &mut h.license
        } else {
            continue;
        };
        if slot.is_none() {
            *slot = Some(value.to_owned());
        }
    }
    h
}

/// Whether `body` starts as a filter list does (an `[Adblock ...]` line or a
/// `!` comment), not as an error page a server sent with a 200.
pub fn looks_like_filter_list(body: &[u8]) -> bool {
    let text = String::from_utf8_lossy(&body[..body.len().min(4096)]);
    text.trim_start_matches('\u{feff}')
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .is_some_and(|l| l.starts_with('!') || l.starts_with("[Adblock") || l.starts_with("[uBlock"))
}

/// Whether `body` is plain list text rather than an HTML error page. An
/// included file need not start with a header, so this is all that can be
/// asked of one.
pub fn looks_like_list_text(body: &[u8]) -> bool {
    let text = String::from_utf8_lossy(&body[..body.len().min(4096)]);
    !body.is_empty() && !text.contains('\0') && !text.trim_start_matches('\u{feff}').trim_start().starts_with('<')
}

/// One downloaded list.
#[derive(Debug, Clone)]
pub struct Fetched {
    pub id: String,
    pub name: String,
    pub url: String,
    pub license: String,
    pub default: bool,
    pub sha256: String,
    pub bytes: usize,
    pub header: Header,
}

impl Fetched {
    pub fn new(list: &List, body: &[u8]) -> Self {
        Self {
            id: list.id.clone(),
            name: list.name.clone(),
            url: list.url.clone(),
            license: list.license.clone().unwrap_or_default(),
            default: list.default,
            sha256: hex(&Sha256::digest(body)),
            bytes: body.len(),
            header: header(&String::from_utf8_lossy(body)),
        }
    }
}

/// The index of the lists the app carries. `prepared` pairs each included
/// list with the SHA-256 of its prepared text.
pub fn index(version: &str, prepared: &[(&List, String)]) -> BundledIndex {
    BundledIndex {
        version: version.to_owned(),
        lists: prepared
            .iter()
            .map(|(l, sha256)| BundledList {
                id: l.id.clone(),
                name: l.name.clone(),
                category: l.category,
                default: l.default,
                license: l.license.clone().unwrap_or_default(),
                source: l.url.clone(),
                sha256: sha256.clone(),
            })
            .collect(),
    }
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().fold(String::with_capacity(bytes.len() * 2), |mut s, b| {
        let _ = write!(s, "{b:02x}");
        s
    })
}

/// The component version for a build made at `unix_secs`: the Linux
/// package's numbering (`os.time() // 4000`), so it only grows.
pub fn version(unix_secs: u64) -> String {
    (unix_secs / 4000).to_string()
}

/// Orders two versions as `base::Version` does: numeric components, missing
/// ones counting as zero. `None` when either is not a valid version.
pub fn compare_versions(a: &str, b: &str) -> Option<Ordering> {
    let parse = |v: &str| v.split('.').map(|c| c.parse::<u32>().ok()).collect::<Option<Vec<u32>>>();
    let (a, b) = (parse(a)?, parse(b)?);
    let n = a.len().max(b.len());
    let at = |v: &[u32], i: usize| v.get(i).copied().unwrap_or(0);
    Some((0..n).map(|i| at(&a, i).cmp(&at(&b, i))).find(|o| o.is_ne()).unwrap_or(Ordering::Equal))
}

/// The component manifest, as the Linux `install_filter.sh` writes it.
pub fn manifest(version: &str) -> String {
    serde_json::json!({
        "manifest_version": 2,
        "name": "Subresource Filtering Rules",
        "ruleset_format": RULESET_FORMAT,
        "version": version,
    })
    .to_string()
}

/// The licence notices for the compiled ruleset: every list it was made
/// from, with its licence, source and digest, and every list left out.
pub fn notices(pin: &Pin, version: &str, fetched: &[Fetched], left_out: &[&List]) -> String {
    let mut s = String::new();
    let _ = writeln!(s, "Tantalum's ad and tracker blocking rules, version {version}");
    let _ = writeln!(s);
    let _ = writeln!(s, "Tantalum carries the filter lists below, which their authors publish under");
    let _ = writeln!(s, "the licences named. Before compiling, each list's `!#include` files were");
    let _ = writeln!(s, "inlined and its `!#if` blocks for other platforms dropped; the text as");
    let _ = writeln!(s, "compiled is in Tantalum.app/Contents/Resources/{LISTS_DIR}/<id>.txt, with a");
    let _ = writeln!(s, "notice at its top. The lists on by default are compiled into the rules the");
    let _ = writeln!(s, "app ships; Tantalum Control switches any of them on or off. The unmodified");
    let _ = writeln!(s, "lists are at the URLs given; the SHA-256 identifies the exact copy");
    let _ = writeln!(s, "downloaded. The lists not marked macOS-only are the Linux build's:");
    let _ = writeln!(s, "{}/blob/{}/copr_script.sh", pin.repo.trim_end_matches('/'), pin.commit);
    for (i, f) in fetched.iter().enumerate() {
        let _ = writeln!(s);
        let _ = writeln!(s, "{}. {}", i + 1, f.header.title.as_deref().unwrap_or(&f.name));
        let _ = writeln!(
            s,
            "   File:    {LISTS_DIR}/{}.txt, {}",
            f.id,
            if f.default { "on by default" } else { "off by default" }
        );
        let _ = writeln!(s, "   Source:  {}", f.url);
        if let Some(v) = &f.header.version {
            let _ = writeln!(s, "   Version: {v}");
        }
        let _ = writeln!(s, "   SHA-256: {} ({} bytes)", f.sha256, f.bytes);
        let _ = writeln!(s, "   Licence: {}", f.license);
        if let Some(l) = &f.header.license {
            let _ = writeln!(s, "   The list's own licence line: {l}");
        }
    }
    if !left_out.is_empty() {
        let _ = writeln!(s);
        let _ = writeln!(s, "Left out of this build, for want of a licence that allows it:");
        for l in left_out {
            let _ = writeln!(s, "  {}: {}", l.url, l.reason.as_deref().unwrap_or(""));
        }
    }
    s
}

/// Writes the component (rules, manifest, notices) into `dir`, replacing it.
///
/// # Errors
/// Filesystem errors, or empty rules.
pub fn write_component(dir: &Path, rules: &[u8], version: &str, notices: &str) -> Result<(), FilterError> {
    if rules.is_empty() {
        return Err(FilterError::App("the compiled ruleset is empty".into()));
    }
    let io = |p: &Path| {
        let p = p.to_path_buf();
        move |e| FilterError::Io(p, e)
    };
    if dir.exists() {
        fs::remove_dir_all(dir).map_err(io(dir))?;
    }
    fs::create_dir_all(dir).map_err(io(dir))?;
    for (name, bytes) in
        [(RULES_FILE, rules), (MANIFEST_FILE, manifest(version).as_bytes()), (LICENSE_FILE, notices.as_bytes())]
    {
        let p = dir.join(name);
        fs::write(&p, bytes).map_err(io(&p))?;
    }
    Ok(())
}

/// The framework's versioned `Libraries` directory in `app`: the one
/// `chrome::DIR_COMPONENTS` resolves to in a bundled build.
///
/// # Errors
/// Unless `Contents/Frameworks` holds exactly one `* Framework.framework`
/// with exactly one version directory.
pub fn libraries_dir(app: &Path) -> Result<PathBuf, FilterError> {
    let frameworks = app.join("Contents/Frameworks");
    let one = |dir: &Path, keep: &dyn Fn(&Path) -> bool, what: &str| -> Result<PathBuf, FilterError> {
        let entries = fs::read_dir(dir).map_err(|e| FilterError::Io(dir.to_path_buf(), e))?;
        let mut found: Vec<PathBuf> = entries.flatten().map(|e| e.path()).filter(|p| keep(p)).collect();
        if found.len() != 1 {
            return Err(FilterError::App(format!("{}: expected one {what}, found {}", dir.display(), found.len())));
        }
        Ok(found.remove(0))
    };
    let framework = one(
        &frameworks,
        &|p| p.is_dir() && p.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.ends_with(" Framework.framework")),
        "\"* Framework.framework\"",
    )?;
    let version = one(
        &framework.join("Versions"),
        &|p| p.file_name().is_some_and(|n| n != "Current") && !p.is_symlink() && p.is_dir(),
        "version directory",
    )?;
    Ok(version.join("Libraries"))
}

/// Fails unless `dir` holds a valid index and, for each list it names, a
/// text matching its digest; returns the index.
///
/// # Errors
/// What is missing or does not match.
pub fn check_lists(dir: &Path) -> Result<BundledIndex, FilterError> {
    let path = dir.join(INDEX_FILE);
    let text = fs::read_to_string(&path).map_err(|e| FilterError::Io(path.clone(), e))?;
    let index = BundledIndex::parse(&text).map_err(|e| FilterError::App(format!("{}: {e}", path.display())))?;
    for l in &index.lists {
        let p = dir.join(l.file());
        let bytes = fs::read(&p).map_err(|e| FilterError::Io(p.clone(), e))?;
        if hex(&Sha256::digest(&bytes)) != l.sha256 {
            return Err(FilterError::App(format!("{} does not match {INDEX_FILE}", p.display())));
        }
    }
    Ok(index)
}

/// The framework's `Helpers` folder in `app`, where the converter goes.
///
/// # Errors
/// As [`libraries_dir`].
pub fn helpers_dir(app: &Path) -> Result<PathBuf, FilterError> {
    Ok(libraries_dir(app)?.with_file_name("Helpers"))
}

/// Copies what `tantalum-build filters` made into `app`: the compiled
/// default rules where Chromium looks for a preinstalled component, every
/// list's prepared text with its index in `Contents/Resources`, the
/// converter (for the launcher, when the user picks other lists) in the
/// framework's `Helpers`, and the notices beside the app's other licences.
///
/// # Errors
/// When an input is incomplete or the app's layout is not Chromium's.
pub fn install_into_app(
    app: &Path,
    component: &Path,
    lists: &Path,
    converter: &Path,
    licenses_dir: &Path,
) -> Result<PathBuf, FilterError> {
    check_component(component)?;
    let index = check_lists(lists)?;
    if !converter.is_file() {
        return Err(FilterError::App(format!("{} is not built", converter.display())));
    }
    let dest = libraries_dir(app)?.join(COMPONENT_DIR);
    let io = |p: &Path| {
        let p = p.to_path_buf();
        move |e| FilterError::Io(p, e)
    };
    if dest.exists() {
        fs::remove_dir_all(&dest).map_err(io(&dest))?;
    }
    fs::create_dir_all(&dest).map_err(io(&dest))?;
    for name in [RULES_FILE, MANIFEST_FILE, LICENSE_FILE] {
        let (from, to) = (component.join(name), dest.join(name));
        fs::copy(&from, &to).map_err(io(&from))?;
    }
    let shipped = app.join("Contents/Resources").join(LISTS_DIR);
    if shipped.exists() {
        fs::remove_dir_all(&shipped).map_err(io(&shipped))?;
    }
    fs::create_dir_all(&shipped).map_err(io(&shipped))?;
    for name in index.lists.iter().map(BundledList::file).chain([INDEX_FILE.to_owned()]) {
        let (from, to) = (lists.join(&name), shipped.join(&name));
        fs::copy(&from, &to).map_err(io(&from))?;
    }
    let helpers = helpers_dir(app)?;
    fs::create_dir_all(&helpers).map_err(io(&helpers))?;
    let tool = helpers.join(CONVERTER);
    fs::copy(converter, &tool).map_err(io(converter))?;
    fs::set_permissions(&tool, std::os::unix::fs::PermissionsExt::from_mode(0o755)).map_err(io(&tool))?;
    fs::create_dir_all(licenses_dir).map_err(io(licenses_dir))?;
    let notice = licenses_dir.join(NOTICE_IN_LICENSES);
    fs::copy(component.join(LICENSE_FILE), &notice).map_err(io(&notice))?;
    Ok(dest)
}

/// Fails unless `dir` holds non-empty rules, notices, and a manifest Chromium
/// accepts (`ruleset_format` 1, a valid version).
///
/// # Errors
/// What is missing or wrong.
pub fn check_component(dir: &Path) -> Result<(), FilterError> {
    let missing = |name: &str| {
        FilterError::App(format!("{} is missing or empty; run `tantalum-build filters`", dir.join(name).display()))
    };
    for name in [RULES_FILE, LICENSE_FILE] {
        if fs::metadata(dir.join(name)).map_or(true, |m| m.len() == 0) {
            return Err(missing(name));
        }
    }
    let text = fs::read_to_string(dir.join(MANIFEST_FILE)).map_err(|_| missing(MANIFEST_FILE))?;
    let m: serde_json::Value =
        serde_json::from_str(&text).map_err(|e| FilterError::App(format!("{MANIFEST_FILE}: {e}")))?;
    if m["ruleset_format"].as_u64() != Some(u64::from(RULESET_FORMAT)) {
        return Err(FilterError::App(format!("{MANIFEST_FILE}: ruleset_format must be {RULESET_FORMAT}")));
    }
    let v = m["version"].as_str().unwrap_or_default();
    if compare_versions(v, "0").is_none() {
        return Err(FilterError::App(format!("{MANIFEST_FILE}: version {v:?} is not a valid version")));
    }
    Ok(())
}

/// Fails unless `app` carries the blocking rules where Chromium looks, the
/// list texts and converter the launcher needs, and the notices beside the
/// other licences.
///
/// # Errors
/// What is missing.
pub fn check_app(app: &Path, licenses_dir: &Path) -> Result<(), FilterError> {
    check_component(&libraries_dir(app)?.join(COMPONENT_DIR))?;
    check_lists(&app.join("Contents/Resources").join(LISTS_DIR))?;
    let tool = helpers_dir(app)?.join(CONVERTER);
    if !tool.is_file() {
        return Err(FilterError::App(format!("{} is missing", tool.display())));
    }
    if !licenses_dir.join(NOTICE_IN_LICENSES).is_file() {
        return Err(FilterError::App(format!("{} is missing", licenses_dir.join(NOTICE_IN_LICENSES).display())));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]
    use super::*;

    const SCRIPT: &str = r#"#! /bin/bash -x
set -ueo pipefail
declare -r LIST_SOURCES=(
    "https://example.org/a.txt"
    "https://example.org/b%20c.txt"
)
declare -r NAME="trivalent-subresource-filter"
"#;

    fn config(lists: &str) -> String {
        format!("[source]\nrepo = \"https://github.com/o/r\"\ncommit = \"{}\"\n{lists}", "a".repeat(40))
    }

    /// A `[[list]]` entry with the given id and URL and extra fields.
    fn entry(id: &str, url: &str, extra: &str) -> String {
        format!("[[list]]\nid = \"{id}\"\nname = \"List {id}\"\nurl = \"{url}\"\ncategory = \"ads\"\n{extra}")
    }

    const TWO: &str = "[[list]]\nid = \"a\"\nname = \"A\"\nurl = \"https://example.org/a.txt\"\ncategory = \"ads\"\nlicense = \"MIT\"\n\
                       [[list]]\nid = \"b\"\nname = \"B\"\nurl = \"https://example.org/b%20c.txt\"\ncategory = \"regional\"\ninclude = false\nreason = \"none found\"\n";

    #[test]
    fn the_upstream_array_is_read_line_by_line() {
        assert_eq!(upstream_lists(SCRIPT).unwrap(), ["https://example.org/a.txt", "https://example.org/b%20c.txt"]);
        for broken in [
            "no array here",
            "declare -r LIST_SOURCES=(\n\"https://x\"\n",
            "declare -r LIST_SOURCES=(\n)\n",
            "declare -r LIST_SOURCES=(\n\"https://x\" \"https://y\"\n)\n",
            "declare -r LIST_SOURCES=(\nhttps://x\n)\n",
        ] {
            assert!(upstream_lists(broken).is_err(), "{broken:?}");
        }
    }

    #[test]
    fn the_manifest_must_name_the_linux_lists_in_order() {
        let c = parse_config(&config(TWO)).unwrap();
        let up = upstream_lists(SCRIPT).unwrap();
        check_upstream(&c, &up).unwrap();
        let reordered: Vec<String> = up.iter().rev().cloned().collect();
        assert!(check_upstream(&c, &reordered).is_err());
        assert!(check_upstream(&c, &up[..1]).is_err(), "an extra list of ours");
        let mut more = up.clone();
        more.push("https://example.org/new.txt".into());
        assert!(check_upstream(&c, &more).unwrap_err().to_string().contains("new.txt"));
        let extra = parse_config(&config(&format!(
            "{}{TWO}",
            entry("x", "https://example.org/x.txt", "license = \"MIT\"\nmacos_only = true\ndefault = false\n")
        )))
        .unwrap();
        check_upstream(&extra, &up).expect("macOS-only lists may sit anywhere");
    }

    #[test]
    fn every_list_needs_a_licence_or_a_reason_to_be_left_out() {
        parse_config(&config(TWO)).unwrap();
        let no_licence = entry("a", "https://example.org/a.txt", "");
        assert!(parse_config(&config(&no_licence)).unwrap_err().to_string().contains("no licence"));
        let no_reason = format!(
            "{}{}",
            entry("a", "https://example.org/a.txt", "license = \"MIT\"\n"),
            entry("b", "https://example.org/b.txt", "include = false\n")
        );
        assert!(parse_config(&config(&no_reason)).unwrap_err().to_string().contains("no reason"));
        let http = entry("a", "http://example.org/a.txt", "license = \"MIT\"\n");
        assert!(parse_config(&config(&http)).is_err());
        let twice = format!("{TWO}{}", entry("c", "https://example.org/a.txt", "license = \"MIT\"\n"));
        assert!(parse_config(&config(&twice)).is_err());
        let short = TWO.replace("aaaa", "");
        assert!(
            parse_config(&format!("[source]\nrepo = \"https://github.com/o/r\"\ncommit = \"abc\"\n{short}")).is_err()
        );
        let none = entry("a", "https://e/a", "include = false\nreason = \"x\"\n");
        assert!(parse_config(&config(&none)).is_err());
    }

    #[test]
    fn ids_are_unique_file_names_and_some_list_is_on() {
        let same_id = format!("{TWO}{}", entry("a", "https://example.org/z.txt", "license = \"MIT\"\n"));
        assert!(parse_config(&config(&same_id)).unwrap_err().to_string().contains("used twice"));
        let bad_id = entry("../a", "https://example.org/a.txt", "license = \"MIT\"\n");
        assert!(parse_config(&config(&bad_id)).is_err());
        let all_off = entry("a", "https://example.org/a.txt", "license = \"MIT\"\ndefault = false\n");
        assert!(parse_config(&config(&all_off)).unwrap_err().to_string().contains("on by default"));
        let unknown_category = TWO.replacen("\"ads\"", "\"crypto\"", 1);
        assert!(parse_config(&config(&unknown_category)).is_err());
    }

    #[test]
    fn the_repository_manifest_is_valid_and_leaves_out_only_unlicensed_lists() {
        let text = include_str!("../../../macos/filters.toml");
        let c = parse_config(text).unwrap();
        assert_eq!(
            c.script_url().unwrap(),
            format!(
                "https://raw.githubusercontent.com/secureblue/trivalent-subresource-filter/{}/copr_script.sh",
                c.source.commit
            )
        );
        for l in c.lists.iter().filter(|l| !l.include) {
            let why = l.reason.as_deref().unwrap();
            assert!(
                why.starts_with("No licence") || why.starts_with("Licence forbids"),
                "{} is left out for a reason other than its licence: {why}",
                l.url
            );
        }
        let on: Vec<&str> = c.included().filter(|l| l.default).map(|l| l.id.as_str()).collect();
        for core in ["easylist", "easyprivacy", "fanboy-annoyance"] {
            assert!(on.contains(&core), "{core} must be on by default");
        }
    }

    #[test]
    fn by_default_the_mac_blocks_with_exactly_the_linux_lists() {
        let c = parse_config(include_str!("../../../macos/filters.toml")).unwrap();
        let on: Vec<&str> = c.included().filter(|l| l.default).map(|l| l.url.as_str()).collect();
        let linux: Vec<&str> = c.linux().filter(|l| l.include).map(|l| l.url.as_str()).collect();
        assert_eq!(on, linux, "extras are opt-in, and every Linux list we may ship is on");
    }

    #[test]
    fn headers_give_title_version_and_licence_in_any_wording() {
        let h = header(
            "\u{feff}[Adblock Plus 2.0]\n! Title: EasyList\n! Version: 202612190622\n! Licence: https://easylist.to/pages/licence.html\n! Title: later\n||ads.example^\n! License: not header\n",
        );
        assert_eq!(h.title.as_deref(), Some("EasyList"));
        assert_eq!(h.version.as_deref(), Some("202612190622"));
        assert_eq!(h.license.as_deref(), Some("https://easylist.to/pages/licence.html"));
        for (line, want) in [
            ("! Licenza: https://x", "https://x"),
            ("! Lisens / Licence: https://y", "https://y"),
            ("! Licence : https://z", "https://z"),
            ("! License: GPL3 - https://w", "GPL3 - https://w"),
        ] {
            assert_eq!(header(&format!("[x]\n{line}\n")).license.as_deref(), Some(want), "{line}");
        }
        assert_eq!(header("[x]\n! Homepage: https://h\n||a^\n").license, None);
    }

    #[test]
    fn included_files_need_only_be_text() {
        assert!(looks_like_list_text(b"||a.example^$3p\nb.example##.ad\n"));
        assert!(!looks_like_list_text(b"  <!DOCTYPE html><html>"));
        assert!(!looks_like_list_text(b""));
        assert!(!looks_like_list_text(b"\0\x01binary"));
    }

    #[test]
    fn error_pages_are_not_taken_for_filter_lists() {
        assert!(looks_like_filter_list(b"\xef\xbb\xbf[Adblock Plus 2.0]\n! Title: x\n"));
        assert!(looks_like_filter_list(b"\n! Title: x\n||a^\n"));
        assert!(!looks_like_filter_list(b"<!DOCTYPE html><title>Just a moment...</title>"));
        assert!(!looks_like_filter_list(b""));
    }

    #[test]
    fn versions_compare_like_base_version_and_ours_outrank_googles() {
        assert_eq!(compare_versions("1.2", "1.2.0"), Some(Ordering::Equal));
        assert_eq!(compare_versions("10", "9.99.99"), Some(Ordering::Greater));
        assert_eq!(compare_versions("1.10", "1.9"), Some(Ordering::Greater));
        assert_eq!(compare_versions("1.x", "1"), None);
        // The start of 2026-12-19 (UTC) gives the number the Linux package uses that day.
        let ours = version(1_797_638_400);
        assert_eq!(ours, "449409");
        // Google's ruleset component has a version like 9.66.0.
        assert_eq!(compare_versions(&ours, "99.999.999"), Some(Ordering::Greater));
        assert_eq!(
            compare_versions(&version(1_797_642_400), &ours),
            Some(Ordering::Greater),
            "later builds rank higher"
        );
    }

    #[test]
    fn the_manifest_is_the_one_chromium_accepts() {
        let m: serde_json::Value = serde_json::from_str(&manifest("449409")).unwrap();
        assert_eq!(m["ruleset_format"], 1);
        assert_eq!(m["version"], "449409");
        assert_eq!(m["name"], "Subresource Filtering Rules");
    }

    #[test]
    fn the_index_lists_every_carried_list_with_its_prepared_digest() {
        let c = parse_config(&config(TWO)).unwrap();
        let carried: Vec<(&List, String)> = c.included().map(|l| (l, "ab".repeat(32))).collect();
        let i = index("449409", &carried);
        let parsed = BundledIndex::parse(&i.to_toml().unwrap()).unwrap();
        assert_eq!(parsed.lists.len(), 1);
        let l = &parsed.lists[0];
        assert_eq!((l.id.as_str(), l.name.as_str(), l.category, l.default), ("a", "A", Category::Ads, true));
        assert_eq!((l.source.as_str(), l.license.as_str()), ("https://example.org/a.txt", "MIT"));
        assert_eq!(parsed.version, "449409");
    }

    #[test]
    fn notices_name_every_list_its_licence_and_digest_and_what_was_left_out() {
        let c = parse_config(&config(TWO)).unwrap();
        let f = Fetched::new(&c.lists[0], b"[Adblock Plus 2.0]\n! Title: A list\n! License: GPL\n||ads^\n");
        let left: Vec<&List> = c.lists.iter().filter(|l| !l.include).collect();
        let text = notices(&c.source, "7", std::slice::from_ref(&f), &left);
        for want in [
            "version 7",
            "1. A list",
            "https://example.org/a.txt",
            &f.sha256,
            "Licence: MIT",
            "licence line: GPL",
            "b%20c.txt: none found",
            "FilterLists/a.txt, on by default",
            "Contents/Resources/FilterLists",
        ] {
            assert!(text.contains(want), "{want:?} missing from\n{text}");
        }
        assert_eq!(f.sha256.len(), 64);
    }

    fn fake_app(root: &Path) -> PathBuf {
        let app = root.join("Tantalum.app");
        let v = app.join("Contents/Frameworks/Tantalum Framework.framework/Versions/159.0.8154.112");
        fs::create_dir_all(v.join("Libraries")).unwrap();
        std::os::unix::fs::symlink("159.0.8154.112", v.with_file_name("Current")).unwrap();
        app
    }

    /// A lists folder as `tantalum-build filters` writes it.
    fn lists(root: &Path) -> PathBuf {
        let dir = root.join("lists");
        fs::create_dir_all(&dir).unwrap();
        let c = parse_config(&config(TWO)).unwrap();
        let text = b"! prepared\n||a.example^\n";
        fs::write(dir.join("a.txt"), text).unwrap();
        let carried: Vec<(&List, String)> = c.included().map(|l| (l, hex(&Sha256::digest(text)))).collect();
        fs::write(dir.join(INDEX_FILE), index("449409", &carried).to_toml().unwrap()).unwrap();
        dir
    }

    #[test]
    fn the_component_lands_where_chromium_looks_for_preinstalled_components() {
        let tmp = tempfile::tempdir().unwrap();
        let app = fake_app(tmp.path());
        let component = tmp.path().join("component");
        write_component(&component, b"\x0a\x02rules", "449409", "notices").unwrap();
        let licenses = app.join("Contents/Resources/Licenses");
        let lists = lists(tmp.path());
        let converter = tmp.path().join("ruleset_converter");
        fs::write(&converter, b"tool").unwrap();
        let dest = install_into_app(&app, &component, &lists, &converter, &licenses).unwrap();
        assert_eq!(
            dest,
            app.join("Contents/Frameworks/Tantalum Framework.framework/Versions/159.0.8154.112/Libraries/Subresource Filter/Unindexed Rules")
        );
        assert_eq!(fs::read(dest.join("Filtering Rules")).unwrap(), b"\x0a\x02rules");
        let shipped = app.join("Contents/Resources/FilterLists");
        assert_eq!(fs::read(shipped.join("a.txt")).unwrap(), b"! prepared\n||a.example^\n");
        let tool = app
            .join("Contents/Frameworks/Tantalum Framework.framework/Versions/159.0.8154.112/Helpers/ruleset_converter");
        assert_eq!(fs::read(&tool).unwrap(), b"tool");
        assert_eq!(
            tantalum_launcher::filters::converter_path(&app.join("Contents")),
            Some(
                app.join("Contents/Frameworks/Tantalum Framework.framework/Versions/Current/Helpers/ruleset_converter")
            ),
            "the launcher finds the converter where the build put it"
        );
        check_app(&app, &licenses).unwrap();
        // Installing again replaces, and a component without rules is refused.
        install_into_app(&app, &component, &lists, &converter, &licenses).unwrap();
        fs::write(shipped.join("a.txt"), b"altered").unwrap();
        assert!(check_app(&app, &licenses).unwrap_err().to_string().contains("does not match"));
        fs::write(component.join(RULES_FILE), b"").unwrap();
        assert!(install_into_app(&app, &component, &lists, &converter, &licenses).is_err());
        fs::remove_file(dest.join(MANIFEST_FILE)).unwrap();
        assert!(check_app(&app, &licenses).is_err());
    }

    #[test]
    fn a_list_altered_after_preparation_is_refused() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = lists(tmp.path());
        check_lists(&dir).unwrap();
        fs::write(dir.join("a.txt"), b"! prepared\n||other.example^\n").unwrap();
        assert!(check_lists(&dir).is_err());
        fs::remove_file(dir.join("a.txt")).unwrap();
        assert!(check_lists(&dir).is_err());
    }

    #[test]
    fn a_manifest_with_another_ruleset_format_is_refused() {
        let tmp = tempfile::tempdir().unwrap();
        write_component(tmp.path(), b"r", "1", "n").unwrap();
        check_component(tmp.path()).unwrap();
        fs::write(
            tmp.path().join(MANIFEST_FILE),
            manifest("1").replace("\"ruleset_format\":1", "\"ruleset_format\":2"),
        )
        .unwrap();
        assert!(check_component(tmp.path()).is_err());
        fs::write(tmp.path().join(MANIFEST_FILE), manifest("v1")).unwrap();
        assert!(check_component(tmp.path()).is_err());
        assert!(write_component(tmp.path(), b"", "1", "n").is_err());
    }

    #[test]
    fn an_app_whose_framework_is_ambiguous_is_refused() {
        let tmp = tempfile::tempdir().unwrap();
        let app = fake_app(tmp.path());
        fs::create_dir_all(app.join("Contents/Frameworks/Tantalum Framework.framework/Versions/160.0.1.1")).unwrap();
        assert!(libraries_dir(&app).unwrap_err().to_string().contains("found 2"));
        let empty = tmp.path().join("Empty.app/Contents/Frameworks");
        fs::create_dir_all(&empty).unwrap();
        assert!(libraries_dir(&tmp.path().join("Empty.app")).is_err());
    }
}
