//! The licence notices that ship in `Tantalum.app/Contents/Resources/Licenses/`.
//!
//! That's Trivalent's and Vanadium's licence files, the licence text of every
//! Rust crate linked into the launcher, and `SOURCE.txt`, which says where the
//! corresponding source is (GPL-2.0 section 3). [`allowed`] is the licence
//! policy for crates: permissive or MPL-2.0, nothing GPL-2.0-only can't take.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};

use serde::Deserialize;
use thiserror::Error;

/// Licences a linked crate may use. A `WITH` exception only adds permissions,
/// so `X WITH e` is allowed when `X` is.
pub const ALLOWED: &[&str] = &[
    "0BSD",
    "Apache-2.0",
    "BSD-2-Clause",
    "BSD-3-Clause",
    "BSL-1.0",
    "CC0-1.0",
    "ISC",
    "MIT",
    "MIT-0",
    "MPL-2.0",
    "NCSA",
    "Unicode-3.0",
    "Unicode-DFS-2016",
    "Unlicense",
    "Zlib",
];

/// Where the notices go inside the app bundle.
pub const DIR_IN_APP: &str = "Contents/Resources/Licenses";

/// Files that must exist under [`DIR_IN_APP`]; `verify` checks them.
pub const REQUIRED: &[&str] = &[
    "NOTICE",
    "SOURCE.txt",
    "THIRD_PARTY_RUST.txt",
    "Trivalent/LICENSE",
    "Trivalent/LICENSE.GPL-2.0",
    "Trivalent/LICENSE.Apache-2.0-note",
    "Trivalent/LICENSE.FTL-note",
    "Trivalent/LICENSE.Webview-note",
    "Vanadium/LICENSE",
    "Vanadium/LICENSE.GPL-2.0",
    "Vanadium/LICENSE.Apache-2.0-note",
    "Vanadium/LICENSE.FTL-note",
    "Vanadium/LICENSE.WebView-note",
];

#[derive(Debug, Error)]
pub enum LicenseError {
    #[error("{0}: {1}")]
    Io(PathBuf, std::io::Error),
    #[error("licence expression {0:?}: {1}")]
    Expression(String, String),
    #[error("cargo metadata: {0}")]
    Metadata(String),
    #[error("{0} is not in cargo metadata's dependency graph")]
    NoRoot(String),
    #[error("{0} {1} has no SPDX licence expression; review it and add one to the policy by hand")]
    NoExpression(String, String),
    #[error("{0} {1} is licensed {2:?}, which the policy does not allow (allowed: {allowed})", allowed = ALLOWED.join(", "))]
    NotAllowed(String, String, String),
    #[error("{0} {1} ships no LICENSE, COPYING or NOTICE file to reproduce")]
    NoLicenseText(String, String),
    #[error("{0} is missing; it must be shipped in the app")]
    Missing(PathBuf),
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Token {
    Open,
    Close,
    And,
    Or,
    With,
    Id(String),
}

fn tokens(expr: &str) -> Vec<Token> {
    let spaced = expr.replace('(', " ( ").replace(')', " ) ").replace('/', " OR ");
    spaced
        .split_whitespace()
        .map(|w| match w.to_ascii_uppercase().as_str() {
            "(" => Token::Open,
            ")" => Token::Close,
            "AND" => Token::And,
            "OR" => Token::Or,
            "WITH" => Token::With,
            _ => Token::Id(w.to_owned()),
        })
        .collect()
}

struct Parser<'a> {
    toks: &'a [Token],
    at: usize,
    allow: &'a dyn Fn(&str) -> bool,
}

impl Parser<'_> {
    fn next(&mut self) -> Option<&Token> {
        let t = self.toks.get(self.at);
        self.at += 1;
        t
    }

    fn peek(&self) -> Option<&Token> {
        self.toks.get(self.at)
    }

    fn or(&mut self) -> Result<bool, String> {
        let mut ok = self.and()?;
        while self.peek() == Some(&Token::Or) {
            self.at += 1;
            ok |= self.and()?;
        }
        Ok(ok)
    }

    fn and(&mut self) -> Result<bool, String> {
        let mut ok = self.atom()?;
        while self.peek() == Some(&Token::And) {
            self.at += 1;
            ok &= self.atom()?;
        }
        Ok(ok)
    }

    fn atom(&mut self) -> Result<bool, String> {
        match self.next().cloned() {
            Some(Token::Open) => {
                let ok = self.or()?;
                match self.next() {
                    Some(Token::Close) => Ok(ok),
                    _ => Err("unbalanced parenthesis".into()),
                }
            }
            Some(Token::Id(id)) => {
                if self.peek() == Some(&Token::With) {
                    self.at += 1;
                    match self.next() {
                        Some(Token::Id(_)) => {}
                        _ => return Err("WITH needs an exception name".into()),
                    }
                }
                Ok((self.allow)(&id))
            }
            Some(t) => Err(format!("unexpected {t:?}")),
            None => Err("ends too early".into()),
        }
    }
}

/// Whether some choice the SPDX expression offers uses only [`ALLOWED`]
/// licences. Accepts the legacy `MIT/Apache-2.0` form as `OR`.
///
/// # Errors
/// [`LicenseError::Expression`] for an expression that does not parse.
pub fn allowed(expr: &str) -> Result<bool, LicenseError> {
    let toks = tokens(expr);
    let allow = |id: &str| ALLOWED.contains(&id);
    let mut p = Parser { toks: &toks, at: 0, allow: &allow };
    let ok = p.or().map_err(|why| LicenseError::Expression(expr.to_owned(), why))?;
    if p.at != toks.len() {
        return Err(LicenseError::Expression(expr.to_owned(), "trailing tokens".into()));
    }
    Ok(ok)
}

#[derive(Debug, Deserialize)]
struct Metadata {
    packages: Vec<MetaPackage>,
    resolve: Option<Resolve>,
    workspace_members: Vec<String>,
}

#[derive(Debug, Deserialize)]
struct MetaPackage {
    id: String,
    name: String,
    version: String,
    license: Option<String>,
    manifest_path: PathBuf,
    targets: Vec<MetaTarget>,
}

#[derive(Debug, Deserialize)]
struct MetaTarget {
    kind: Vec<String>,
}

#[derive(Debug, Deserialize)]
struct Resolve {
    nodes: Vec<Node>,
}

#[derive(Debug, Deserialize)]
struct Node {
    id: String,
    deps: Vec<NodeDep>,
}

#[derive(Debug, Deserialize)]
struct NodeDep {
    pkg: String,
    dep_kinds: Vec<DepKind>,
}

#[derive(Debug, Deserialize)]
struct DepKind {
    kind: Option<String>,
}

/// A third-party crate as the notices list it.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct Crate {
    pub name: String,
    pub version: String,
    pub license: Option<String>,
    pub dir: PathBuf,
}

fn parse(json: &str) -> Result<Metadata, LicenseError> {
    serde_json::from_str(json).map_err(|e| LicenseError::Metadata(e.to_string()))
}

fn to_crate(p: &MetaPackage) -> Crate {
    Crate {
        name: p.name.clone(),
        version: p.version.clone(),
        license: p.license.clone(),
        dir: p.manifest_path.parent().map(Path::to_path_buf).unwrap_or_default(),
    }
}

/// Every third-party package in `cargo metadata` output (all targets, all
/// dependency kinds): what [`check_policy`] holds to [`ALLOWED`].
///
/// # Errors
/// Output that does not parse.
pub fn all_crates(metadata_json: &str) -> Result<Vec<Crate>, LicenseError> {
    let m = parse(metadata_json)?;
    let ours: BTreeSet<&str> = m.workspace_members.iter().map(String::as_str).collect();
    let mut out: Vec<Crate> = m.packages.iter().filter(|p| !ours.contains(p.id.as_str())).map(to_crate).collect();
    out.sort();
    Ok(out)
}

/// The third-party crates linked into `root`'s binary: its normal
/// dependencies, transitively, as `cargo metadata --filter-platform` resolved
/// them for the target. Build scripts, dev-dependencies and proc-macros run
/// only at build time, so neither they nor what only they pull in are
/// listed; nor are the workspace's own crates, which are Trivalent's.
///
/// # Errors
/// Output that does not parse, or no package named `root`.
pub fn linked_crates(metadata_json: &str, root: &str) -> Result<Vec<Crate>, LicenseError> {
    let m = parse(metadata_json)?;
    let by_id: BTreeMap<&str, &MetaPackage> = m.packages.iter().map(|p| (p.id.as_str(), p)).collect();
    let ours: BTreeSet<&str> = m.workspace_members.iter().map(String::as_str).collect();
    let nodes: BTreeMap<&str, &Node> =
        m.resolve.as_ref().map(|r| r.nodes.iter().map(|n| (n.id.as_str(), n)).collect()).unwrap_or_default();
    let start = m
        .packages
        .iter()
        .find(|p| p.name == root && ours.contains(p.id.as_str()))
        .ok_or_else(|| LicenseError::NoRoot(root.to_owned()))?;

    let mut seen = BTreeSet::new();
    let mut todo = vec![start.id.as_str()];
    let mut out = Vec::new();
    while let Some(id) = todo.pop() {
        if !seen.insert(id) {
            continue;
        }
        let Some(pkg) = by_id.get(id) else { continue };
        if !ours.contains(id) {
            out.push(to_crate(pkg));
        }
        let Some(node) = nodes.get(id) else { continue };
        for dep in &node.deps {
            let normal = dep.dep_kinds.iter().any(|k| k.kind.is_none());
            let proc_macro = by_id
                .get(dep.pkg.as_str())
                .is_some_and(|p| p.targets.iter().any(|t| t.kind.iter().any(|k| k == "proc-macro")));
            if normal && !proc_macro {
                todo.push(dep.pkg.as_str());
            }
        }
    }
    out.sort();
    Ok(out)
}

/// Holds every crate to the policy.
///
/// # Errors
/// The first crate without an expression, or with one the policy does not allow.
pub fn check_policy(crates: &[Crate]) -> Result<(), LicenseError> {
    for c in crates {
        let expr = c.license.as_deref().ok_or_else(|| LicenseError::NoExpression(c.name.clone(), c.version.clone()))?;
        if !allowed(expr)? {
            return Err(LicenseError::NotAllowed(c.name.clone(), c.version.clone(), expr.to_owned()));
        }
    }
    Ok(())
}

fn is_license_file(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    ["license", "licence", "copying", "notice", "copyright"].iter().any(|p| lower.starts_with(p))
}

fn read_dir_sorted(dir: &Path) -> Result<Vec<(String, PathBuf)>, LicenseError> {
    let mut out = Vec::new();
    for entry in fs::read_dir(dir).map_err(|e| LicenseError::Io(dir.to_path_buf(), e))? {
        let entry = entry.map_err(|e| LicenseError::Io(dir.to_path_buf(), e))?;
        out.push((entry.file_name().to_string_lossy().into_owned(), entry.path()));
    }
    out.sort();
    Ok(out)
}

/// The notices file for `crates`: for each, its name, version, expression and
/// the text of every licence file in its package, in a stable order.
///
/// # Errors
/// A crate that fails the policy or ships no licence file.
pub fn notices(binary: &str, crates: &[Crate]) -> Result<String, LicenseError> {
    check_policy(crates)?;
    let rule = "=".repeat(78);
    let mut out = format!(
        "Third-party Rust crates linked into {binary}\n\n\
         Each crate below is used under the licence expression shown; where it\n\
         offers a choice, any of the listed licences. The text of every licence\n\
         file the crate ships follows its entry. Generated by tantalum-build\n\
         from Cargo.lock.\n"
    );
    for c in crates {
        let files: Vec<_> = read_dir_sorted(&c.dir)?
            .into_iter()
            .filter(|(name, path)| is_license_file(name) && path.is_file())
            .collect();
        if files.is_empty() {
            return Err(LicenseError::NoLicenseText(c.name.clone(), c.version.clone()));
        }
        let _ = write!(
            out,
            "\n{rule}\n{} {}  ({})\nhttps://crates.io/crates/{}/{}\n",
            c.name,
            c.version,
            c.license.as_deref().unwrap_or_default(),
            c.name,
            c.version
        );
        for (name, path) in files {
            let text = fs::read(&path).map_err(|e| LicenseError::Io(path.clone(), e))?;
            let _ = write!(out, "\n--- {name} ---\n\n{}", String::from_utf8_lossy(&text));
            if !out.ends_with('\n') {
                out.push('\n');
            }
        }
    }
    Ok(out)
}

/// Where the source of one build is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Source {
    /// The Trivalent repository, as a browsable URL.
    pub repo_url: String,
    pub commit: String,
    /// Why `commit` may not be exactly this app's source, if it may not; the
    /// app then says it must not be distributed.
    pub not_for_distribution: Option<String>,
    pub chromium_version: String,
    /// Vanadium's commit, as `patches/macos/vanadium/README.md` records it.
    pub vanadium_commit: String,
}

/// What the repository was when `compile` last built the browser, as
/// `work/built-from.txt` records it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BuiltFrom {
    pub commit: String,
    /// The patches, crates or build settings had uncommitted changes.
    pub dirty: bool,
    pub chromium_version: String,
}

impl BuiltFrom {
    #[must_use]
    pub fn to_text(&self) -> String {
        format!("commit {}\ndirty {}\nchromium {}\n", self.commit, self.dirty, self.chromium_version)
    }

    /// The inverse of [`Self::to_text`].
    #[must_use]
    pub fn parse(text: &str) -> Option<Self> {
        let mut fields = BTreeMap::new();
        for line in text.lines() {
            let (k, v) = line.split_once(' ')?;
            if fields.insert(k, v).is_some() {
                return None;
            }
        }
        let commit = fields.remove("commit")?;
        let ok = commit.len() == 40 && commit.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b));
        let dirty = match fields.remove("dirty")? {
            "true" => true,
            "false" => false,
            _ => return None,
        };
        let chromium_version = fields.remove("chromium")?;
        (ok && fields.is_empty() && !chromium_version.is_empty()).then(|| Self {
            commit: commit.to_owned(),
            dirty,
            chromium_version: chromium_version.to_owned(),
        })
    }
}

/// The version `chrome/VERSION` describes (`MAJOR=…` to `PATCH=…`).
#[must_use]
pub fn chrome_version(text: &str) -> Option<String> {
    let fields: BTreeMap<&str, &str> = text.lines().filter_map(|l| l.trim().split_once('=')).collect();
    let parts: Option<Vec<&str>> = ["MAJOR", "MINOR", "BUILD", "PATCH"]
        .iter()
        .map(|k| fields.get(k).copied().filter(|v| !v.is_empty() && v.bytes().all(|b| b.is_ascii_digit())))
        .collect();
    parts.map(|p| p.join("."))
}

/// What `package` knows about where the build came from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Facts {
    pub built: BuiltFrom,
    /// The patches, crates or build settings now differ from `built.commit`
    /// (committed since, or uncommitted); the launcher is built from them now.
    pub inputs_changed: bool,
    /// Browsable URLs of the remotes with a branch that contains `built.commit`.
    pub remotes_with_commit: Vec<String>,
    /// Given by the person packaging, who vouches that it holds the commit.
    pub source_url: Option<String>,
    pub allow_dirty: bool,
}

/// The repository URL `SOURCE.txt` names, and why the app may not be
/// distributed, if it may not.
///
/// # Errors
/// Every reason the named commit might not be the app's source, unless
/// `allow_dirty`.
pub fn provenance(f: &Facts) -> Result<(String, Option<String>), String> {
    let mut why = Vec::new();
    if f.built.dirty {
        why.push("the browser was compiled with uncommitted changes".to_owned());
    }
    if f.inputs_changed {
        why.push(format!(
            "patches, crates or build settings changed after commit {} was compiled; run `compile` again",
            f.built.commit
        ));
    }
    let url = match (&f.source_url, f.remotes_with_commit.first()) {
        (Some(url), _) => url.clone(),
        (None, Some(url)) => url.clone(),
        (None, None) => {
            why.push(format!(
                "commit {} is on no remote branch, so nobody can fetch it; push it to a repository you \
                 control, or name one that has it with --source-url",
                f.built.commit
            ));
            // The project's home, never `origin`: in this fork `origin` is
            // Trivalent's repository, which does not hold Tantalum's source.
            tantalum_patchset::product::REPOSITORY.to_owned()
        }
    };
    if why.is_empty() {
        Ok((url, None))
    } else if f.allow_dirty {
        Ok((url, Some(why.join("; "))))
    } else {
        Err(format!("{}. Pass --allow-dirty for a local build that is not distributed.", why.join("; ")))
    }
}

/// A git remote URL as a browsable `https://` URL.
#[must_use]
pub fn browsable_url(remote: &str) -> String {
    let url = remote.trim();
    let url = url
        .strip_prefix("git@")
        .and_then(|rest| rest.split_once(':'))
        .map_or_else(|| url.to_owned(), |(host, path)| format!("https://{host}/{path}"));
    url.strip_suffix(".git").unwrap_or(&url).to_owned()
}

/// The Vanadium commit a README records as `commit <40 hex digits> (<date>)`,
/// when it records exactly one.
#[must_use]
pub fn recorded_commit(readme: &str) -> Option<&str> {
    let mut found = readme.match_indices("commit ").filter_map(|(at, _)| {
        let sha = readme.get(at + 7..at + 47)?;
        let rest = readme.get(at + 47..)?;
        (sha.bytes().all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase()) && rest.starts_with(" (")).then_some(sha)
    });
    let first = found.next()?;
    found.next().is_none().then_some(first)
}

/// The text of `SOURCE.txt`.
#[must_use]
pub fn source_text(s: &Source) -> String {
    let state = s.not_for_distribution.as_ref().map_or_else(String::new, |why| {
        format!("\nWARNING: that commit may not be exactly this app's source ({why}).\nDo not distribute this app.\n")
    });
    format!(
        "{name}\n\n\
         This app is Chromium {chromium}, changed by the patches of Trivalent\n\
         (secureblue's hardened Chromium, which {name} is a modified version of),\n\
         by patches from GrapheneOS's Vanadium, and by {name}'s own macOS\n\
         patches, with a launcher written in Rust. NOTICE says what {name}\n\
         changed and when.\n\n\
         Its complete corresponding source is:\n\n\
         * {name}: {repo}\n  at commit {commit}\n  ({repo}/tree/{commit}),\n  \
         which holds every patch, build setting and build tool used.\n\
         * Chromium {chromium}:\n  https://chromium.googlesource.com/chromium/src/+/refs/tags/{chromium}\n\
         * Trivalent, whose patches {name} carries:\n  {upstream}\n\
         * Vanadium, the release the patches were copied from:\n  \
         https://github.com/GrapheneOS/Vanadium/tree/{vanadium}\n{state}\n\
         Licences: Trivalent/LICENSE and Vanadium/LICENSE in this folder (GPL-2.0\n\
         only, with the exceptions in the notes beside them), which cover {name}\n\
         as a whole; the crates linked into the launcher in THIRD_PARTY_RUST.txt;\n\
         and Chromium's own components at chrome://credits in the browser.\n",
        name = tantalum_patchset::product::NAME,
        upstream = tantalum_patchset::product::UPSTREAM_REPOSITORY,
        chromium = s.chromium_version,
        repo = s.repo_url,
        commit = s.commit,
        vanadium = s.vanadium_commit,
    )
}

/// Copies `LICENSE` and every `LICENSE.*` file in `from` into `to`.
fn copy_licenses(from: &Path, to: &Path) -> Result<(), LicenseError> {
    fs::create_dir_all(to).map_err(|e| LicenseError::Io(to.to_path_buf(), e))?;
    for (name, path) in read_dir_sorted(from)? {
        if (name == "LICENSE" || name.starts_with("LICENSE.")) && path.is_file() {
            let dst = to.join(&name);
            fs::copy(&path, &dst).map_err(|e| LicenseError::Io(dst, e))?;
        }
    }
    Ok(())
}

/// Writes the notices into `app` (a `.app` bundle) from the repository at
/// `repo`, then checks that every [`REQUIRED`] file is there.
///
/// # Errors
/// I/O errors, or a required file that ends up missing.
pub fn write_into_app(app: &Path, repo: &Path, rust_notices: &str, source: &Source) -> Result<(), LicenseError> {
    let dir = app.join(DIR_IN_APP);
    if dir.exists() {
        fs::remove_dir_all(&dir).map_err(|e| LicenseError::Io(dir.clone(), e))?;
    }
    copy_licenses(repo, &dir.join("Trivalent"))?;
    let notice_src = repo.join("NOTICE");
    let notice = dir.join("NOTICE");
    fs::copy(&notice_src, &notice).map_err(|e| LicenseError::Io(notice_src, e))?;
    copy_licenses(&repo.join("patches/third_party/vanadium"), &dir.join("Vanadium"))?;
    for (name, text) in [("THIRD_PARTY_RUST.txt", rust_notices.to_owned()), ("SOURCE.txt", source_text(source))] {
        let path = dir.join(name);
        fs::write(&path, text).map_err(|e| LicenseError::Io(path, e))?;
    }
    check_app(app)
}

/// Fails unless every [`REQUIRED`] notice is in `app`.
///
/// # Errors
/// [`LicenseError::Missing`] for the first one that is not.
pub fn check_app(app: &Path) -> Result<(), LicenseError> {
    let dir = app.join(DIR_IN_APP);
    for rel in REQUIRED {
        let path = dir.join(rel);
        if !path.is_file() {
            return Err(LicenseError::Missing(path));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    #[test]
    fn expressions_pass_when_some_choice_is_allowed() {
        for ok in [
            "MIT",
            "MIT OR Apache-2.0",
            "MIT/Apache-2.0",
            "Apache-2.0 WITH LLVM-exception OR Apache-2.0 OR MIT",
            "(MIT OR Apache-2.0) AND Unicode-3.0",
            "MIT OR Apache-2.0 OR LGPL-2.1-or-later",
            "Apache-2.0 OR GPL-2.0-only",
            "MIT or Apache-2.0",
        ] {
            assert!(allowed(ok).unwrap(), "{ok}");
        }
        for bad in [
            "GPL-3.0-only",
            "AGPL-3.0-or-later",
            "MIT AND GPL-3.0-only",
            "(MIT OR Apache-2.0) AND LGPL-3.0-only",
            "SSPL-1.0",
            "GPL-2.0-only WITH Classpath-exception-2.0",
            "LicenseRef-proprietary",
        ] {
            assert!(!allowed(bad).unwrap(), "{bad}");
        }
        for broken in ["", "(MIT", "MIT)", "MIT OR", "MIT WITH", "AND MIT"] {
            assert!(allowed(broken).is_err(), "{broken:?}");
        }
    }

    fn pkg(id: &str, license: Option<&str>, dir: &Path, proc_macro: bool) -> serde_json::Value {
        serde_json::json!({
            "id": id, "name": id, "version": "1.0.0", "license": license,
            "manifest_path": dir.join(id).join("Cargo.toml"),
            "targets": [{"kind": [if proc_macro { "proc-macro" } else { "lib" }]}],
        })
    }

    fn dep(pkg: &str, kind: Option<&str>) -> serde_json::Value {
        serde_json::json!({"pkg": pkg, "dep_kinds": [{"kind": kind, "target": null}]})
    }

    /// app → lib → leaf; app → derive (proc-macro) → only_macro;
    /// app → builder (build); app → tester (dev); app → ours (workspace) → ours_dep.
    fn graph(dir: &Path) -> String {
        serde_json::json!({
            "packages": [
                pkg("app", Some("Apache-2.0"), dir, false),
                pkg("lib", Some("MIT"), dir, false),
                pkg("leaf", Some("MIT OR Apache-2.0"), dir, false),
                pkg("derive", Some("MIT"), dir, true),
                pkg("only_macro", Some("GPL-3.0-only"), dir, false),
                pkg("builder", Some("MIT"), dir, false),
                pkg("tester", Some("MIT"), dir, false),
                pkg("ours", Some("Apache-2.0"), dir, false),
                pkg("ours_dep", Some("Zlib"), dir, false),
            ],
            "workspace_members": ["app", "ours"],
            "resolve": {"nodes": [
                {"id": "app", "deps": [
                    dep("lib", None), dep("derive", None), dep("builder", Some("build")),
                    dep("tester", Some("dev")), dep("ours", None),
                ]},
                {"id": "lib", "deps": [dep("leaf", None)]},
                {"id": "derive", "deps": [dep("only_macro", None)]},
                {"id": "ours", "deps": [dep("ours_dep", None)]},
            ]},
        })
        .to_string()
    }

    #[test]
    fn only_crates_linked_into_the_binary_are_listed() {
        let dir = tempfile::tempdir().unwrap();
        let names: Vec<String> =
            linked_crates(&graph(dir.path()), "app").unwrap().into_iter().map(|c| c.name).collect();
        assert_eq!(names, ["leaf", "lib", "ours_dep"]);
        assert!(matches!(linked_crates(&graph(dir.path()), "lib"), Err(LicenseError::NoRoot(_))));
        // The policy still sees everything, the proc-macro's GPL dependency included.
        let all = all_crates(&graph(dir.path())).unwrap();
        assert_eq!(all.len(), 7);
        assert!(matches!(check_policy(&all), Err(LicenseError::NotAllowed(n, ..)) if n == "only_macro"));
    }

    #[test]
    fn notices_reproduce_every_licence_file_and_refuse_a_crate_without_one() {
        let dir = tempfile::tempdir().unwrap();
        let json = graph(dir.path());
        for (name, files) in [
            ("lib", &[("LICENSE-MIT", "MIT text\nCopyright lib\n"), ("README.md", "not a licence")][..]),
            ("leaf", &[("LICENSE-APACHE", "Apache text"), ("COPYING", "copying text\n")][..]),
            ("ours_dep", &[][..]),
        ] {
            fs::create_dir_all(dir.path().join(name)).unwrap();
            for (f, text) in files {
                fs::write(dir.path().join(name).join(f), text).unwrap();
            }
        }
        let crates = linked_crates(&json, "app").unwrap();
        assert!(matches!(notices("app", &crates), Err(LicenseError::NoLicenseText(n, _)) if n == "ours_dep"));

        fs::write(dir.path().join("ours_dep/LICENSE"), "zlib text\n").unwrap();
        let text = notices("app", &crates).unwrap();
        for needle in [
            "leaf 1.0.0  (MIT OR Apache-2.0)",
            "--- COPYING ---\n\ncopying text\n",
            "--- LICENSE-APACHE ---\n\nApache text\n",
            "Copyright lib",
            "zlib text",
        ] {
            assert!(text.contains(needle), "{needle:?} missing from\n{text}");
        }
        assert!(!text.contains("not a licence"));
        assert!(text.find("leaf 1.0.0").unwrap() < text.find("lib 1.0.0").unwrap(), "sorted by name");

        let mut bad = crates.clone();
        bad[0].license = Some("GPL-3.0-only".into());
        assert!(matches!(notices("app", &bad), Err(LicenseError::NotAllowed(..))));
        bad[0].license = None;
        assert!(matches!(notices("app", &bad), Err(LicenseError::NoExpression(..))));
    }

    #[test]
    fn the_vanadium_commit_is_read_from_the_readme() {
        let sha = "112d89e35f651ac4d3b46d59cca592cb63f26e75";
        assert_eq!(recorded_commit(&format!("from Vanadium\ncommit {sha} (2026-12-17). Like")), Some(sha));
        assert_eq!(recorded_commit("no commit here"), None);
        assert_eq!(recorded_commit(&format!("commit {sha} (1) and commit {sha} (2)")), None, "two is ambiguous");
        assert_eq!(recorded_commit("commit 112D89E35F651AC4D3B46D59CCA592CB63F26E75 (x)"), None);
        let real = include_str!("../../../patches/macos/vanadium/README.md");
        assert!(recorded_commit(real).is_some(), "the real README must record one");
    }

    #[test]
    fn built_from_round_trips_and_rejects_anything_else() {
        let b = BuiltFrom { commit: "a".repeat(40), dirty: false, chromium_version: "159.0.8154.112".into() };
        assert_eq!(BuiltFrom::parse(&b.to_text()), Some(b.clone()));
        for bad in [
            "".to_owned(),
            b.to_text().replace("false", "no"),
            b.to_text().replace(&"a".repeat(40), &"A".repeat(40)),
            b.to_text() + "commit x\n",
            b.to_text() + "extra 1\n",
            b.to_text().replace("chromium 159.0.8154.112\n", ""),
        ] {
            assert_eq!(BuiltFrom::parse(&bad), None, "{bad:?}");
        }
        assert_eq!(chrome_version("MAJOR=159\nMINOR=0\nBUILD=8154\nPATCH=112\n").as_deref(), Some("159.0.8154.112"));
        assert_eq!(chrome_version("MAJOR=159\nMINOR=0\nBUILD=8154\n"), None);
        assert_eq!(chrome_version("MAJOR=159\nMINOR=0\nBUILD=8154\nPATCH=1x\n"), None);
    }

    fn facts() -> Facts {
        Facts {
            built: BuiltFrom { commit: "c".repeat(40), dirty: false, chromium_version: "159.0.8154.112".into() },
            inputs_changed: false,
            remotes_with_commit: vec!["https://github.com/me/Tantalum".into()],
            source_url: None,
            allow_dirty: false,
        }
    }

    #[test]
    fn source_txt_names_a_commit_only_when_it_is_the_fetchable_source() {
        // Clean, compiled from the commit, and on a remote: that remote is named.
        assert_eq!(provenance(&facts()), Ok(("https://github.com/me/Tantalum".into(), None)));

        // Each way the named commit could be wrong is refused.
        let mut dirty = facts();
        dirty.built.dirty = true;
        let mut changed = facts();
        changed.inputs_changed = true;
        let mut unpushed = facts();
        unpushed.remotes_with_commit.clear();
        for (f, needle) in [(&dirty, "uncommitted"), (&changed, "compile` again"), (&unpushed, "on no remote")] {
            let err = provenance(f).unwrap_err();
            assert!(err.contains(needle) && err.contains("--allow-dirty"), "{err}");
            // --allow-dirty packages it, marked not for distribution.
            let mut allowed = f.clone();
            allowed.allow_dirty = true;
            let (_, why) = provenance(&allowed).unwrap();
            assert!(why.unwrap().contains(needle));
        }
        let mut both = unpushed.clone();
        both.inputs_changed = true;
        both.allow_dirty = true;
        let (url, why) = provenance(&both).unwrap();
        assert_eq!(url, tantalum_patchset::product::REPOSITORY, "falls back to the project's home, not origin");
        assert_ne!(url, tantalum_patchset::product::UPSTREAM_REPOSITORY);
        assert!(why.unwrap().contains("; "), "every reason is given");

        // --source-url vouches for a remote git cannot see.
        let mut named = unpushed;
        named.source_url = Some("https://example.org/Tantalum".into());
        assert_eq!(provenance(&named), Ok(("https://example.org/Tantalum".into(), None)));
    }

    #[test]
    fn remote_urls_become_browsable() {
        assert_eq!(
            browsable_url("git@github.com:secureblue/Trivalent.git\n"),
            "https://github.com/secureblue/Trivalent"
        );
        assert_eq!(
            browsable_url("https://github.com/secureblue/Trivalent.git"),
            "https://github.com/secureblue/Trivalent"
        );
        assert_eq!(browsable_url("https://github.com/secureblue/Trivalent"), "https://github.com/secureblue/Trivalent");
    }

    fn source(dirty: bool) -> Source {
        Source {
            repo_url: "https://github.com/cameronaaron/Tantalum".into(),
            commit: "0123456789abcdef0123456789abcdef01234567".into(),
            not_for_distribution: dirty.then(|| "compiled with uncommitted changes".to_owned()),
            chromium_version: "159.0.8154.112".into(),
            vanadium_commit: "112d89e35f651ac4d3b46d59cca592cb63f26e75".into(),
        }
    }

    #[test]
    fn the_app_gets_every_licence_and_the_source_pointer() {
        let root = tempfile::tempdir().unwrap();
        let repo = root.path().join("repo");
        let vanadium = repo.join("patches/third_party/vanadium");
        fs::create_dir_all(&vanadium).unwrap();
        for (dir, names) in [
            (
                &repo,
                &[
                    "LICENSE",
                    "LICENSE.GPL-2.0",
                    "LICENSE.Apache-2.0-note",
                    "LICENSE.FTL-note",
                    "LICENSE.Webview-note",
                    "NOTICE",
                    "README.md",
                ][..],
            ),
            (
                &vanadium,
                &[
                    "LICENSE",
                    "LICENSE.GPL-2.0",
                    "LICENSE.Apache-2.0-note",
                    "LICENSE.FTL-note",
                    "LICENSE.WebView-note",
                    "0001-x.patch",
                ][..],
            ),
        ] {
            for name in names {
                fs::write(dir.join(name), format!("{name} of {}", dir.display())).unwrap();
            }
        }
        let app = root.path().join("Tantalum.app");
        fs::create_dir_all(app.join(DIR_IN_APP).join("stale")).unwrap();
        write_into_app(&app, &repo, "rust notices", &source(false)).unwrap();

        let dir = app.join(DIR_IN_APP);
        assert_eq!(
            fs::read(dir.join("Trivalent/LICENSE.Apache-2.0-note")).unwrap(),
            fs::read(repo.join("LICENSE.Apache-2.0-note")).unwrap()
        );
        assert_eq!(
            fs::read(dir.join("Vanadium/LICENSE.WebView-note")).unwrap(),
            fs::read(vanadium.join("LICENSE.WebView-note")).unwrap()
        );
        assert!(!dir.join("Trivalent/README.md").exists() && !dir.join("Vanadium/0001-x.patch").exists());
        assert!(!dir.join("stale").exists(), "an old Licenses folder is replaced, not merged");
        assert_eq!(fs::read_to_string(dir.join("THIRD_PARTY_RUST.txt")).unwrap(), "rust notices");
        assert_eq!(fs::read(dir.join("NOTICE")).unwrap(), fs::read(repo.join("NOTICE")).unwrap());
        let src = fs::read_to_string(dir.join("SOURCE.txt")).unwrap();
        for needle in [
            "https://github.com/cameronaaron/Tantalum/tree/0123456789abcdef0123456789abcdef01234567",
            // The project it is a modified version of is credited and linked.
            "modified version of",
            "https://github.com/secureblue/Trivalent\n",
            "https://chromium.googlesource.com/chromium/src/+/refs/tags/159.0.8154.112",
            "https://github.com/GrapheneOS/Vanadium/tree/112d89e35f651ac4d3b46d59cca592cb63f26e75",
            "chrome://credits",
        ] {
            assert!(src.contains(needle), "{needle} missing from\n{src}");
        }
        assert!(!src.contains("WARNING"));
        let warned = source_text(&source(true));
        assert!(
            warned.contains("Do not distribute") && warned.contains("compiled with uncommitted changes"),
            "{warned}"
        );

        fs::remove_file(dir.join("Vanadium/LICENSE.GPL-2.0")).unwrap();
        assert!(matches!(check_app(&app), Err(LicenseError::Missing(p)) if p.ends_with("Vanadium/LICENSE.GPL-2.0")));
        fs::remove_file(repo.join("NOTICE")).unwrap();
        assert!(write_into_app(&app, &repo, "", &source(false)).is_err(), "NOTICE is required");
        fs::write(repo.join("NOTICE"), "notice").unwrap();
        fs::remove_file(repo.join("LICENSE.GPL-2.0")).unwrap();
        assert!(matches!(write_into_app(&app, &repo, "", &source(false)), Err(LicenseError::Missing(_))));
    }
}
