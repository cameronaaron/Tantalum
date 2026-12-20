//! The user's choice of filter lists.
//!
//! The app ships every list plus rules compiled from the default ones. When
//! the user changes the selection, the launcher compiles it with the app's
//! own converter into the profile, under a version that alternates between
//! `<bundled>.1` and `<bundled>.2` so Chromium re-indexes. Going back to the
//! defaults deletes the profile copy.

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};

/// The lists' folder, inside the app's `Contents/Resources`.
pub const LISTS_DIR: &str = "FilterLists";
/// The index of the lists, inside [`LISTS_DIR`].
pub const INDEX_FILE: &str = "index.toml";
/// The converter, inside the framework's `Helpers`.
pub const CONVERTER: &str = "ruleset_converter";
/// Where Chromium keeps the ruleset component, relative to the user data
/// directory (and, for the bundled copy, to the framework's `Libraries`).
pub const COMPONENT_DIR: &str = "Subresource Filter/Unindexed Rules";
/// `kUnindexedRulesetDataFileName`.
pub const RULES_FILE: &str = "Filtering Rules";
/// `kUnindexedRulesetLicenseFileName`.
pub const LICENSE_FILE: &str = "LICENSE";
/// The component manifest.
pub const MANIFEST_FILE: &str = "manifest.json";
/// Marks a profile copy the launcher wrote, and records what it holds.
pub const STAMP_FILE: &str = "tantalum-selection.toml";
/// Chromium's lock while a browser process owns the user data directory.
pub const SINGLETON_LOCK: &str = "SingletonLock";
/// `kCurrentRulesetFormat`.
pub const RULESET_FORMAT: u32 = 1;
const TEMP_DIR: &str = ".tantalum-building";

/// Runs the converter on the inputs into the output file.
pub type Convert<'a> = &'a mut dyn FnMut(&[PathBuf], &Path) -> Result<(), String>;

/// What a list blocks, for grouping in Tantalum Control.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Category {
    Ads,
    Privacy,
    Security,
    Annoyances,
    Regional,
}

impl Category {
    pub const ALL: [Self; 5] = [Self::Ads, Self::Privacy, Self::Security, Self::Annoyances, Self::Regional];

    #[must_use]
    pub const fn title(self) -> &'static str {
        match self {
            Self::Ads => "Ads",
            Self::Privacy => "Trackers and privacy",
            Self::Security => "Malware and phishing",
            Self::Annoyances => "Annoyances",
            Self::Regional => "Regional ads",
        }
    }
}

/// Whether `id` can name a list: 1 to 40 of `a-z`, `0-9` and `-`, starting
/// with a letter or digit. Ids become file names, so nothing else is allowed.
#[must_use]
pub fn valid_id(id: &str) -> bool {
    (1..=40).contains(&id.len())
        && id.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        && !id.starts_with('-')
}

/// One list the app carries.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BundledList {
    pub id: String,
    pub name: String,
    pub category: Category,
    /// On unless the user switches it off.
    pub default: bool,
    pub license: String,
    /// Where the list is published.
    pub source: String,
    /// SHA-256 of the prepared text in `<id>.txt`.
    pub sha256: String,
}

impl BundledList {
    /// The list's file name inside [`LISTS_DIR`].
    #[must_use]
    pub fn file(&self) -> String {
        format!("{}.txt", self.id)
    }
}

/// `Contents/Resources/FilterLists/index.toml`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BundledIndex {
    /// The bundled component's version.
    pub version: String,
    #[serde(rename = "list")]
    pub lists: Vec<BundledList>,
}

/// Whether `v` is a version `base::Version` accepts: dot-separated numbers.
#[must_use]
pub fn valid_version(v: &str) -> bool {
    !v.is_empty() && v.split('.').all(|c| !c.is_empty() && c.len() <= 9 && c.bytes().all(|b| b.is_ascii_digit()))
}

impl BundledIndex {
    /// Parses and checks an index.
    ///
    /// # Errors
    /// Malformed TOML, a bad id or version, a repeated id, or no default list.
    pub fn parse(text: &str) -> Result<Self, String> {
        let index: Self = toml::from_str(text).map_err(|e| e.to_string())?;
        if !valid_version(&index.version) {
            return Err(format!("version {:?} is not a valid version", index.version));
        }
        let mut seen = BTreeSet::new();
        for l in &index.lists {
            if !valid_id(&l.id) {
                return Err(format!("{:?} is not a valid list id", l.id));
            }
            if !seen.insert(l.id.as_str()) {
                return Err(format!("{} is listed twice", l.id));
            }
            if l.sha256.len() != 64 || !l.sha256.bytes().all(|b| b.is_ascii_hexdigit()) {
                return Err(format!("{}: sha256 is not a SHA-256", l.id));
            }
        }
        if !index.lists.iter().any(|l| l.default) {
            return Err("no list is on by default".into());
        }
        Ok(index)
    }

    /// The index as TOML.
    ///
    /// # Errors
    /// Never for these types; mirrors `toml`'s API.
    pub fn to_toml(&self) -> Result<String, String> {
        toml::to_string(self).map_err(|e| e.to_string())
    }

    #[must_use]
    pub fn get(&self, id: &str) -> Option<&BundledList> {
        self.lists.iter().find(|l| l.id == id)
    }

    /// The lists that are on, in index order, given the user's switches,
    /// and a warning for each switch that names no list. Only ids are read
    /// from the settings, never paths or URLs.
    #[must_use]
    pub fn choose(&self, switches: &BTreeMap<String, bool>) -> (Vec<&BundledList>, Vec<String>) {
        let warnings = switches
            .keys()
            .filter(|id| self.get(id).is_none())
            .map(|id| format!("filter_lists.{id}: this app carries no such list"))
            .collect();
        let on = self.lists.iter().filter(|l| switches.get(&l.id).copied().unwrap_or(l.default)).collect();
        (on, warnings)
    }

    /// Whether `chosen` is exactly the default selection.
    #[must_use]
    pub fn is_default(&self, chosen: &[&BundledList]) -> bool {
        let ids: BTreeSet<&str> = chosen.iter().map(|l| l.id.as_str()).collect();
        ids == self.lists.iter().filter(|l| l.default).map(|l| l.id.as_str()).collect()
    }
}

/// What a profile copy holds: the bundled version it was built against and
/// the lists compiled into it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Stamp {
    pub bundled: String,
    pub lists: Vec<String>,
}

/// What to do with the profile's copy.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Action {
    /// The defaults apply: delete these copies the launcher wrote earlier.
    Bundled { remove: Vec<PathBuf> },
    /// The profile copy already holds this choice.
    Keep,
    /// Compile the choice as `version` into `dir`, then delete `remove`.
    Build { version: String, dir: PathBuf, stamp: Stamp, remove: Vec<PathBuf> },
}

/// The copies in `root` that the launcher wrote (they carry a stamp), with
/// their stamps where readable.
fn ours(root: &Path) -> Vec<(PathBuf, Option<Stamp>)> {
    let Ok(entries) = fs::read_dir(root) else { return Vec::new() };
    let mut v: Vec<(PathBuf, Option<Stamp>)> = entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.join(STAMP_FILE).is_file() || p.file_name().is_some_and(|n| n == TEMP_DIR))
        .map(|p| {
            let stamp = fs::read_to_string(p.join(STAMP_FILE)).ok().and_then(|t| toml::from_str(&t).ok());
            (p, stamp)
        })
        .collect();
    v.sort_by(|a, b| a.0.cmp(&b.0));
    v
}

/// Decides what to do for `chosen` given the profile's component folder
/// `root`. Reads `root`, writes nothing.
#[must_use]
pub fn decide(index: &BundledIndex, chosen: &[&BundledList], root: &Path) -> Action {
    let ours = ours(root);
    let paths = || ours.iter().map(|(p, _)| p.clone()).collect::<Vec<_>>();
    if index.is_default(chosen) {
        return Action::Bundled { remove: paths() };
    }
    let stamp = Stamp { bundled: index.version.clone(), lists: chosen.iter().map(|l| l.id.clone()).collect() };
    let name = |p: &Path| p.file_name().and_then(|n| n.to_str()).unwrap_or_default().to_owned();
    if let [(dir, Some(s))] = ours.as_slice() {
        let n = name(dir);
        let current = [format!("{}.1", index.version), format!("{}.2", index.version)];
        if *s == stamp && current.contains(&n) && dir.join(RULES_FILE).is_file() {
            return Action::Keep;
        }
    }
    let next = if ours.iter().any(|(p, _)| name(p) == format!("{}.1", index.version)) { 2 } else { 1 };
    let version = format!("{}.{next}", index.version);
    Action::Build { dir: root.join(&version), version, stamp, remove: paths() }
}

/// The component manifest Chromium reads.
#[must_use]
pub fn manifest(version: &str) -> String {
    format!(
        "{{\"manifest_version\":2,\"name\":\"Subresource Filtering Rules\",\"ruleset_format\":{RULESET_FORMAT},\"version\":\"{version}\"}}"
    )
}

/// The licence notices for a ruleset compiled from `chosen`.
#[must_use]
pub fn notices(version: &str, chosen: &[&BundledList]) -> String {
    let mut s = String::new();
    let _ = writeln!(s, "Tantalum's ad and tracker blocking rules, version {version}, compiled on");
    let _ = writeln!(s, "this Mac from the filter lists below, as chosen in Tantalum Control.");
    let _ = writeln!(s, "Their texts, as compiled, are in Tantalum.app/Contents/Resources/{LISTS_DIR}.");
    for (i, l) in chosen.iter().enumerate() {
        let _ = writeln!(s);
        let _ = writeln!(s, "{}. {}", i + 1, l.name);
        let _ = writeln!(s, "   Source:  {}", l.source);
        let _ = writeln!(s, "   SHA-256: {} ({})", l.sha256, l.file());
        let _ = writeln!(s, "   Licence: {}", l.license);
    }
    s
}

/// Compiles `chosen` per `action` (which must be [`Action::Build`]).
/// `lists_dir` holds the bundled texts; `convert` runs the converter on the
/// inputs into the output file. Each text is checked against its digest
/// first. Writes into a temporary folder and renames it into place, so a
/// failure leaves the previous copy as it was.
///
/// # Errors
/// A text that is missing or altered, a converter failure, empty rules, or a
/// filesystem error.
pub fn build(
    chosen: &[&BundledList],
    lists_dir: &Path,
    root: &Path,
    action: &Action,
    convert: Convert<'_>,
) -> Result<(), String> {
    let Action::Build { version, dir, stamp, remove } = action else {
        return Err("nothing to build".into());
    };
    let io = |p: &Path, e: std::io::Error| format!("{}: {e}", p.display());
    let mut inputs = Vec::new();
    for l in chosen {
        let p = lists_dir.join(l.file());
        let bytes = fs::read(&p).map_err(|e| io(&p, e))?;
        let digest = Sha256::digest(&bytes).iter().fold(String::new(), |mut s, b| {
            let _ = write!(s, "{b:02x}");
            s
        });
        if digest != l.sha256 {
            return Err(format!("{} does not match the app's index; reinstall Tantalum", p.display()));
        }
        inputs.push(p);
    }
    fs::create_dir_all(root).map_err(|e| io(root, e))?;
    let tmp = root.join(TEMP_DIR);
    if tmp.exists() {
        fs::remove_dir_all(&tmp).map_err(|e| io(&tmp, e))?;
    }
    fs::create_dir(&tmp).map_err(|e| io(&tmp, e))?;
    let rules = tmp.join(RULES_FILE);
    let built = convert(&inputs, &rules).and_then(|()| match fs::metadata(&rules) {
        Ok(m) if m.len() > 0 => Ok(()),
        _ => Err("the converter wrote no rules".into()),
    });
    if let Err(e) = built {
        let _ = fs::remove_dir_all(&tmp);
        return Err(e);
    }
    let stamp_text = toml::to_string(stamp).map_err(|e| e.to_string())?;
    for (name, text) in
        [(MANIFEST_FILE, manifest(version)), (LICENSE_FILE, notices(version, chosen)), (STAMP_FILE, stamp_text)]
    {
        let p = tmp.join(name);
        fs::write(&p, text).map_err(|e| io(&p, e))?;
    }
    if dir.exists() {
        fs::remove_dir_all(dir).map_err(|e| io(dir, e))?;
    }
    fs::rename(&tmp, dir).map_err(|e| io(dir, e))?;
    for p in remove.iter().filter(|p| *p != dir && p.exists()) {
        fs::remove_dir_all(p).map_err(|e| io(p, e))?;
    }
    Ok(())
}

/// Deletes the copies an [`Action::Bundled`] names.
///
/// # Errors
/// A filesystem error.
pub fn remove_copies(action: &Action) -> Result<(), String> {
    if let Action::Bundled { remove } = action {
        for p in remove.iter().filter(|p| p.exists()) {
            fs::remove_dir_all(p).map_err(|e| format!("{}: {e}", p.display()))?;
        }
    }
    Ok(())
}

/// The converter inside an app's `Contents`: the framework's `Helpers`.
#[must_use]
pub fn converter_path(contents: &Path) -> Option<PathBuf> {
    let frameworks = fs::read_dir(contents.join("Frameworks")).ok()?;
    let mut found = frameworks
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.ends_with(" Framework.framework")))
        .map(|fw| fw.join("Versions/Current/Helpers").join(CONVERTER))
        .filter(|p| p.is_file());
    let one = found.next()?;
    found.next().is_none().then_some(one)
}

/// The user data directory Chromium will use: the last `--user-data-dir=`
/// among `args`, else `default`.
#[must_use]
pub fn user_data_dir(args: &[std::ffi::OsString], default: &Path) -> PathBuf {
    args.iter()
        .filter_map(|a| a.to_str()?.strip_prefix("--user-data-dir="))
        .next_back()
        .filter(|d| !d.is_empty())
        .map_or_else(|| default.to_path_buf(), PathBuf::from)
}

/// Runs `converter` on `inputs` into `output`, keeping its per-rule
/// complaints (one for every rule it drops) out of the terminal unless it
/// fails.
///
/// # Errors
/// A comma in a path (the converter splits its inputs at commas), or the
/// converter failing.
pub fn run_converter(converter: &Path, inputs: &[PathBuf], output: &Path) -> Result<(), String> {
    let mut list = std::ffi::OsString::from("--input_files=");
    for (i, p) in inputs.iter().enumerate() {
        if p.as_os_str().to_string_lossy().contains(',') {
            return Err(format!("{}: the converter cannot read a path with a comma", p.display()));
        }
        if i > 0 {
            list.push(",");
        }
        list.push(p);
    }
    let mut out = std::ffi::OsString::from("--output_file=");
    out.push(output);
    let result = std::process::Command::new(converter)
        .args(["--input_format=filter-list", "--output_format=unindexed-ruleset"])
        .arg(list)
        .arg(out)
        .env_clear()
        .stdin(std::process::Stdio::null())
        .output()
        .map_err(|e| format!("{}: {e}", converter.display()))?;
    if result.status.success() {
        return Ok(());
    }
    let err = String::from_utf8_lossy(&result.stderr);
    let tail: Vec<&str> = err.lines().rev().take(5).collect();
    Err(format!(
        "{} failed ({}): {}",
        converter.display(),
        result.status,
        tail.into_iter().rev().collect::<Vec<_>>().join(" | ")
    ))
}

/// Whether a browser already owns `user_data_dir`: its lock is there. The
/// launcher then leaves the rules alone, since the running browser holds
/// them and a second start only opens a window in it.
#[must_use]
pub fn browser_running(user_data_dir: &Path) -> bool {
    fs::symlink_metadata(user_data_dir.join(SINGLETON_LOCK)).is_ok()
}

/// Brings the profile's rules in line with `switches`. `convert` runs the
/// app's converter. Returns messages for the user.
///
/// # Errors
/// What went wrong; the browser should still start, with the rules it had.
pub fn apply(
    index: &BundledIndex,
    lists_dir: &Path,
    user_data_dir: &Path,
    switches: &BTreeMap<String, bool>,
    convert: Convert<'_>,
) -> Result<Vec<String>, String> {
    let (chosen, mut messages) = index.choose(switches);
    let root = user_data_dir.join(COMPONENT_DIR);
    let action = decide(index, &chosen, &root);
    if action == Action::Keep || action == (Action::Bundled { remove: Vec::new() }) {
        return Ok(messages);
    }
    if browser_running(user_data_dir) {
        messages.push("Tantalum is running; filter list changes apply after it restarts".into());
        return Ok(messages);
    }
    match &action {
        Action::Bundled { .. } => {
            remove_copies(&action)?;
            messages.push("filter lists: back to the defaults".into());
        }
        Action::Build { version, .. } => {
            build(&chosen, lists_dir, &root, &action, convert)?;
            messages.push(format!("filter lists: compiled {} lists as version {version}", chosen.len()));
        }
        Action::Keep => {}
    }
    Ok(messages)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]
    use super::*;

    fn digest(b: &[u8]) -> String {
        Sha256::digest(b).iter().map(|b| format!("{b:02x}")).collect()
    }

    fn list(id: &str, default: bool) -> BundledList {
        BundledList {
            id: id.into(),
            name: format!("List {id}"),
            category: Category::Ads,
            default,
            license: "GPL-3.0".into(),
            source: format!("https://lists.example/{id}.txt"),
            sha256: digest(format!("||{id}.example^\n").as_bytes()),
        }
    }

    fn index() -> BundledIndex {
        BundledIndex { version: "449409".into(), lists: vec![list("a", true), list("b", true), list("c", false)] }
    }

    /// The app's lists folder, with texts matching [`index`].
    fn lists_dir(root: &Path) -> PathBuf {
        let d = root.join("FilterLists");
        fs::create_dir_all(&d).unwrap();
        for id in ["a", "b", "c"] {
            fs::write(d.join(format!("{id}.txt")), format!("||{id}.example^\n")).unwrap();
        }
        d
    }

    /// A stand-in for ruleset_converter: concatenates its inputs.
    fn fake_converter(calls: &mut usize) -> impl FnMut(&[PathBuf], &Path) -> Result<(), String> + '_ {
        move |inputs, out| {
            *calls += 1;
            let mut all = Vec::new();
            for i in inputs {
                all.extend(fs::read(i).unwrap());
            }
            fs::write(out, all).map_err(|e| e.to_string())
        }
    }

    fn switches(pairs: &[(&str, bool)]) -> BTreeMap<String, bool> {
        pairs.iter().map(|(k, v)| ((*k).to_owned(), *v)).collect()
    }

    fn versions(root: &Path) -> Vec<String> {
        let mut v: Vec<String> = fs::read_dir(root)
            .map(|r| r.flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect())
            .unwrap_or_default();
        v.sort();
        v
    }

    #[test]
    fn ids_are_safe_file_names() {
        for ok in ["easylist", "ag-base", "0-day", "a"] {
            assert!(valid_id(ok), "{ok}");
        }
        for bad in ["", "-x", "Easy", "a/b", "../a", "a.b", "a b", &"x".repeat(41)] {
            assert!(!valid_id(bad), "{bad}");
        }
    }

    #[test]
    fn the_index_round_trips_and_is_checked() {
        let i = index();
        assert_eq!(BundledIndex::parse(&i.to_toml().unwrap()).unwrap(), i);
        let mut twice = index();
        twice.lists.push(list("a", false));
        assert!(BundledIndex::parse(&twice.to_toml().unwrap()).is_err());
        let mut none_on = index();
        none_on.lists.iter_mut().for_each(|l| l.default = false);
        assert!(BundledIndex::parse(&none_on.to_toml().unwrap()).is_err());
        let mut bad_version = index();
        bad_version.version = "1.x".into();
        assert!(BundledIndex::parse(&bad_version.to_toml().unwrap()).is_err());
    }

    #[test]
    fn switches_change_the_defaults_and_unknown_ids_are_only_warned_about() {
        let i = index();
        let (on, w) = i.choose(&switches(&[("b", false), ("c", true), ("../../etc/passwd", true)]));
        assert_eq!(on.iter().map(|l| l.id.as_str()).collect::<Vec<_>>(), ["a", "c"]);
        assert_eq!(w.len(), 1);
        assert!(!i.is_default(&on));
        let (on, _) = i.choose(&switches(&[("c", false)]));
        assert!(i.is_default(&on), "switching a list to its default is the default");
    }

    #[test]
    fn a_choice_compiles_into_the_profile_and_is_kept_until_it_changes() {
        let dir = tempfile::tempdir().unwrap();
        let (lists, udd) = (lists_dir(dir.path()), dir.path().join("profile"));
        let root = udd.join(COMPONENT_DIR);
        let mut calls = 0;
        let mut convert = fake_converter(&mut calls);
        let i = index();
        apply(&i, &lists, &udd, &switches(&[("c", true)]), &mut convert).unwrap();
        assert_eq!(versions(&root), ["449409.1"]);
        let copy = root.join("449409.1");
        assert_eq!(fs::read_to_string(copy.join(RULES_FILE)).unwrap(), "||a.example^\n||b.example^\n||c.example^\n");
        assert!(fs::read_to_string(copy.join(MANIFEST_FILE)).unwrap().contains("\"version\":\"449409.1\""));
        assert!(fs::read_to_string(copy.join(LICENSE_FILE)).unwrap().contains("https://lists.example/c.txt"));

        apply(&i, &lists, &udd, &switches(&[("c", true)]), &mut convert).unwrap();
        assert_eq!(versions(&root), ["449409.1"], "same choice, nothing rebuilt");

        apply(&i, &lists, &udd, &switches(&[("c", true), ("a", false)]), &mut convert).unwrap();
        assert_eq!(versions(&root), ["449409.2"], "a change gets the other version, so Chromium re-indexes");
        apply(&i, &lists, &udd, &switches(&[("b", false)]), &mut convert).unwrap();
        assert_eq!(versions(&root), ["449409.1"]);
        drop(convert);
        assert_eq!(calls, 3);
    }

    #[test]
    fn back_on_the_defaults_the_copy_is_deleted_but_nothing_else() {
        let dir = tempfile::tempdir().unwrap();
        let (lists, udd) = (lists_dir(dir.path()), dir.path().join("profile"));
        let root = udd.join(COMPONENT_DIR);
        fs::create_dir_all(root.join("7")).unwrap(); // a copy Chromium downloaded: not ours
        let mut calls = 0;
        let mut convert = fake_converter(&mut calls);
        apply(&index(), &lists, &udd, &switches(&[("a", false)]), &mut convert).unwrap();
        assert_eq!(versions(&root), ["449409.1", "7"]);
        apply(&index(), &lists, &udd, &BTreeMap::new(), &mut convert).unwrap();
        assert_eq!(versions(&root), ["7"]);
    }

    #[test]
    fn an_app_update_compiles_the_choice_again_from_the_new_lists() {
        let dir = tempfile::tempdir().unwrap();
        let (lists, udd) = (lists_dir(dir.path()), dir.path().join("profile"));
        let root = udd.join(COMPONENT_DIR);
        let mut calls = 0;
        let mut convert = fake_converter(&mut calls);
        apply(&index(), &lists, &udd, &switches(&[("c", true)]), &mut convert).unwrap();
        let mut newer = index();
        newer.version = "449500".into();
        apply(&newer, &lists, &udd, &switches(&[("c", true)]), &mut convert).unwrap();
        assert_eq!(versions(&root), ["449500.1"]);
        let stamp: Stamp =
            toml::from_str(&fs::read_to_string(root.join("449500.1").join(STAMP_FILE)).unwrap()).unwrap();
        assert_eq!(stamp, Stamp { bundled: "449500".into(), lists: vec!["a".into(), "b".into(), "c".into()] });
    }

    #[test]
    fn the_version_never_says_which_lists_were_chosen() {
        let dir = tempfile::tempdir().unwrap();
        let (lists, udd) = (lists_dir(dir.path()), dir.path().join("profile"));
        let mut seen = BTreeSet::new();
        for choice in [&[("c", true)][..], &[("a", false)], &[("b", false), ("c", true)], &[("a", false), ("c", true)]]
        {
            let mut calls = 0;
            apply(&index(), &lists, &udd, &switches(choice), &mut fake_converter(&mut calls)).unwrap();
            seen.extend(versions(&udd.join(COMPONENT_DIR)));
        }
        assert_eq!(seen, ["449409.1", "449409.2"].map(String::from).into_iter().collect());
    }

    #[test]
    fn an_altered_text_or_a_failed_conversion_leaves_the_old_copy() {
        let dir = tempfile::tempdir().unwrap();
        let (lists, udd) = (lists_dir(dir.path()), dir.path().join("profile"));
        let root = udd.join(COMPONENT_DIR);
        let mut calls = 0;
        apply(&index(), &lists, &udd, &switches(&[("c", true)]), &mut fake_converter(&mut calls)).unwrap();
        let mut failing = |_: &[PathBuf], _: &Path| Err::<(), String>("converter crashed".into());
        assert!(apply(&index(), &lists, &udd, &switches(&[("a", false)]), &mut failing).is_err());
        assert_eq!(versions(&root), ["449409.1"], "old copy kept, temporary folder gone");
        fs::write(lists.join("a.txt"), "||tampered.example^\n").unwrap();
        let err = apply(&index(), &lists, &udd, &switches(&[("b", false)]), &mut fake_converter(&mut calls));
        assert!(err.unwrap_err().contains("does not match"));
        assert_eq!(versions(&root), ["449409.1"]);
    }

    #[test]
    fn the_user_data_dir_follows_the_last_switch() {
        let def = Path::new("/home/Library/Application Support/Tantalum");
        let args: Vec<std::ffi::OsString> =
            ["--user-data-dir=/a", "https://x.example", "--user-data-dir=/b"].iter().map(Into::into).collect();
        assert_eq!(user_data_dir(&args, def), Path::new("/b"));
        assert_eq!(user_data_dir(&[], def), def);
        assert_eq!(user_data_dir(&["--user-data-dir=".into()], def), def);
    }

    #[test]
    fn the_converter_is_found_in_the_one_framework() {
        let dir = tempfile::tempdir().unwrap();
        let contents = dir.path().join("Contents");
        assert_eq!(converter_path(&contents), None);
        let helpers = contents.join("Frameworks/Tantalum Framework.framework/Versions/159.0/Helpers");
        fs::create_dir_all(&helpers).unwrap();
        std::os::unix::fs::symlink("159.0", contents.join("Frameworks/Tantalum Framework.framework/Versions/Current"))
            .unwrap();
        fs::write(helpers.join(CONVERTER), b"").unwrap();
        assert_eq!(
            converter_path(&contents),
            Some(contents.join("Frameworks/Tantalum Framework.framework/Versions/Current/Helpers").join(CONVERTER))
        );
    }

    #[test]
    fn a_comma_in_a_path_is_refused_before_running_anything() {
        let err =
            run_converter(Path::new("/nonexistent"), &[PathBuf::from("/a,b.txt")], Path::new("/out")).unwrap_err();
        assert!(err.contains("comma"), "{err}");
    }

    #[test]
    fn nothing_is_touched_while_the_browser_runs() {
        let dir = tempfile::tempdir().unwrap();
        let (lists, udd) = (lists_dir(dir.path()), dir.path().join("profile"));
        fs::create_dir_all(&udd).unwrap();
        std::os::unix::fs::symlink("host-123", udd.join(SINGLETON_LOCK)).unwrap();
        let mut calls = 0;
        let msgs = apply(&index(), &lists, &udd, &switches(&[("c", true)]), &mut fake_converter(&mut calls)).unwrap();
        assert!(msgs.iter().any(|m| m.contains("after it restarts")));
        assert!(!udd.join(COMPONENT_DIR).exists());
    }
}
