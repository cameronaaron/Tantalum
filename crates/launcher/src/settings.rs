//! The user's settings: switches for the features our patches add, and which
//! filter lists are on. The Settings page and Tantalum Control both go
//! through here, so the rules about what may change live in one place.

use std::fs;
use std::io::Write as _;
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};

use crate::config::{self, Ownership, SYSTEM_DIR, USER_FILE, UserSettings};
use crate::filters::{BundledIndex, Category, INDEX_FILE, LISTS_DIR};
use crate::labels::{Labels, SECTIONS};
use serde_json::{Value, json};
use tantalum_patchset::{Catalog, FeatureDefault, FeatureKind, MacStatus, Manifest};

/// A user-switchable feature.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Knob {
    pub name: String,
    pub description: Option<String>,
    pub patch: String,
    /// Trivalent's default; `None` when it differs by platform.
    pub default_on: Option<bool>,
    /// The user's choice; `None` follows the default.
    pub setting: Option<bool>,
}

impl Knob {
    /// The state the browser will run with; `None` = platform default.
    #[must_use]
    pub fn effective(&self) -> Option<bool> {
        self.setting.or(self.default_on)
    }
}

/// A filter list the installed app carries.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FilterChoice {
    pub id: String,
    pub name: String,
    pub category: Category,
    pub license: String,
    pub source: String,
    /// On unless the user switches it off.
    pub default_on: bool,
    /// The user's choice; `None` follows the default.
    pub setting: Option<bool>,
}

impl FilterChoice {
    #[must_use]
    pub fn effective(&self) -> bool {
        self.setting.unwrap_or(self.default_on)
    }
}

/// A baseline change, for display.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Baseline {
    pub name: String,
    pub upstream: FeatureDefault,
    pub trivalent: FeatureDefault,
    pub patch: String,
}

/// A manifest row, for display.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PortRow {
    pub path: String,
    pub status: MacStatus,
    pub note: String,
    pub macos_equivalent: Option<String>,
}

/// Everything the window shows.
#[derive(Debug, Clone)]
pub struct Model {
    pub knobs: Vec<Knob>,
    pub baseline: Vec<Baseline>,
    pub port: Vec<PortRow>,
    pub settings_path: PathBuf,
    /// Settings kept as loaded but not editable here (log level).
    pub log_level: Option<u8>,
    /// The lists the installed app carries, in its order; empty when no app
    /// with lists is installed.
    pub filters: Vec<FilterChoice>,
    /// The user's filter switches as loaded, kept as they are when there is
    /// no app to check them against.
    pub filter_lists: std::collections::BTreeMap<String, bool>,
    pub system_files: Vec<PathBuf>,
    pub warnings: Vec<String>,
    pub dirty: bool,
    pub status: String,
}

const fn as_bool(d: FeatureDefault) -> Option<bool> {
    match d {
        FeatureDefault::Enabled => Some(true),
        FeatureDefault::Disabled => Some(false),
        FeatureDefault::Conditional => None,
    }
}

impl Model {
    /// Builds the model from the embedded catalog and manifest, the user's
    /// settings under `home`, the system configuration in `system_dir`, and
    /// the filter lists of the installed app, if any.
    #[must_use]
    pub fn load(home: &Path, system_dir: &Path) -> Self {
        Self::load_with_app(home, system_dir, find_app(home).as_deref())
    }

    /// As [`Self::load`], with the app given.
    #[must_use]
    pub fn load_with_app(home: &Path, system_dir: &Path, app: Option<&Path>) -> Self {
        let mut warnings = Vec::new();
        let catalog = Catalog::parse(tantalum_patchset::EMBEDDED_CATALOG).unwrap_or_else(|e| {
            warnings.push(format!("embedded feature catalog: {e}"));
            Catalog::default()
        });
        let manifest = Manifest::parse(tantalum_patchset::EMBEDDED_MANIFEST).unwrap_or_else(|e| {
            warnings.push(e.to_string());
            Manifest::default()
        });
        let settings_path = home.join(USER_FILE);
        let (user, user_warning) = config::load_user(&settings_path);
        warnings.extend(user_warning);
        let (_, rejected) = user.checked_features(&catalog);
        warnings.extend(rejected.into_iter().map(|r| format!("the launcher ignores {r}")));

        let knobs = catalog
            .features
            .iter()
            .filter(|f| f.kind == FeatureKind::Introduced)
            .map(|f| Knob {
                name: f.name.clone(),
                description: f.description.clone(),
                patch: f.patch.clone(),
                default_on: as_bool(f.default),
                setting: user.features.get(&f.name).copied(),
            })
            .collect();
        let baseline = catalog
            .features
            .iter()
            .filter(|f| f.kind == FeatureKind::DefaultChanged)
            .map(|f| Baseline {
                name: f.name.clone(),
                upstream: f.upstream_default.unwrap_or(FeatureDefault::Conditional),
                trivalent: f.default,
                patch: f.patch.clone(),
            })
            .collect();
        let port = manifest
            .patches
            .into_iter()
            .map(|e| PortRow { path: e.path, status: e.status, note: e.note, macos_equivalent: e.macos_equivalent })
            .collect();
        let (system_files, sys_warnings) = config::system_files(system_dir, &|p| Ownership::of(p));
        warnings.extend(sys_warnings);
        let filters = app.map_or_else(Vec::new, |app| {
            let path = app.join("Contents/Resources").join(LISTS_DIR).join(INDEX_FILE);
            match fs::read_to_string(&path).map_err(|e| e.to_string()).and_then(|t| BundledIndex::parse(&t)) {
                Ok(index) => {
                    let (_, unknown) = index.choose(&user.filter_lists);
                    warnings.extend(unknown.into_iter().map(|w| format!("the launcher ignores {w}")));
                    index
                        .lists
                        .into_iter()
                        .map(|l| FilterChoice {
                            setting: user.filter_lists.get(&l.id).copied(),
                            id: l.id,
                            name: l.name,
                            category: l.category,
                            license: l.license,
                            source: l.source,
                            default_on: l.default,
                        })
                        .collect()
                }
                Err(e) => {
                    warnings.push(format!("{}: {e}", path.display()));
                    Vec::new()
                }
            }
        });

        Self {
            knobs,
            baseline,
            port,
            settings_path,
            log_level: user.log_level,
            filters,
            filter_lists: user.filter_lists.clone(),
            system_files,
            warnings,
            dirty: false,
            status: String::new(),
        }
    }

    /// Loads from the real locations.
    #[must_use]
    pub fn load_default() -> Self {
        let home = std::env::var_os("HOME").map(PathBuf::from).unwrap_or_default();
        Self::load(&home, Path::new(SYSTEM_DIR))
    }

    /// Flips a knob to the opposite of what the browser would run with.
    pub fn toggle(&mut self, name: &str) {
        if let Some(k) = self.knobs.iter_mut().find(|k| k.name == name) {
            k.setting = Some(!k.effective().unwrap_or(false));
            self.dirty = true;
        }
    }

    /// Returns a knob to Trivalent's default.
    pub fn reset(&mut self, name: &str) {
        if let Some(k) = self.knobs.iter_mut().find(|k| k.name == name)
            && k.setting.take().is_some()
        {
            self.dirty = true;
        }
    }

    /// Flips a filter list.
    pub fn toggle_filter(&mut self, id: &str) {
        if let Some(f) = self.filters.iter_mut().find(|f| f.id == id) {
            f.setting = Some(!f.effective());
            self.dirty = true;
        }
    }

    /// Returns every filter list to the app's default.
    pub fn reset_filters(&mut self) {
        for f in &mut self.filters {
            if f.setting.take().is_some() {
                self.dirty = true;
            }
        }
    }

    /// How many lists are on, of how many the app carries.
    #[must_use]
    pub fn filters_on(&self) -> (usize, usize) {
        (self.filters.iter().filter(|f| f.effective()).count(), self.filters.len())
    }

    /// The settings file content for the current state. Only explicit
    /// choices are written, so a later change to a default still applies.
    /// A choice equal to the default is not a choice. Filter switches are
    /// rewritten from the app's lists when an app is installed (dropping
    /// ids it does not carry) and kept as loaded otherwise.
    #[must_use]
    pub fn settings(&self) -> UserSettings {
        let filter_lists = if self.filters.is_empty() {
            self.filter_lists.clone()
        } else {
            self.filters
                .iter()
                .filter_map(|f| f.setting.filter(|&s| s != f.default_on).map(|s| (f.id.clone(), s)))
                .collect()
        };
        UserSettings {
            log_level: self.log_level,
            features: self.knobs.iter().filter_map(|k| k.setting.map(|s| (k.name.clone(), s))).collect(),
            filter_lists,
        }
    }

    /// Writes the settings file atomically with mode 0600.
    ///
    /// # Errors
    /// I/O or serialisation errors, as text for the status line.
    pub fn save(&mut self) -> Result<(), String> {
        let text = self.settings().to_toml().map_err(|e| e.to_string())?;
        let dir = self.settings_path.parent().ok_or("settings path has no parent")?;
        fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        let tmp = self.settings_path.with_extension("toml.tmp");
        let mut f = fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(&tmp)
            .map_err(|e| format!("{}: {e}", tmp.display()))?;
        f.write_all(text.as_bytes()).map_err(|e| format!("{}: {e}", tmp.display()))?;
        f.sync_all().map_err(|e| format!("{}: {e}", tmp.display()))?;
        fs::set_permissions(&tmp, fs::Permissions::from_mode(0o600)).map_err(|e| e.to_string())?;
        fs::rename(&tmp, &self.settings_path).map_err(|e| format!("{}: {e}", self.settings_path.display()))?;
        self.dirty = false;
        self.status = format!("Saved. Restart Tantalum to apply. ({})", self.settings_path.display());
        Ok(())
    }
}

impl Model {
    /// What Tantalum's Settings page shows: the shown features by section,
    /// with labels from [`Labels`], and the bundled filter lists by
    /// category. Hidden features are left out.
    #[must_use]
    pub fn browser_view(&self, labels: &Labels) -> Value {
        let sections: Vec<Value> = SECTIONS
            .iter()
            .filter_map(|(id, title)| {
                let features: Vec<Value> = self
                    .knobs
                    .iter()
                    .filter_map(|k| {
                        let shown = labels.shown(&k.name).filter(|s| s.section == *id)?;
                        Some(json!({
                            "name": k.name,
                            "label": shown.label,
                            "summary": shown.summary,
                            "on": k.effective().unwrap_or(false),
                            "default": k.default_on,
                            "changed": k.setting.is_some_and(|s| Some(s) != k.default_on),
                        }))
                    })
                    .collect();
                (!features.is_empty()).then(|| json!({ "id": id, "title": title, "features": features }))
            })
            .collect();
        let categories: Vec<Value> = Category::ALL
            .iter()
            .filter_map(|c| {
                let lists: Vec<Value> = self
                    .filters
                    .iter()
                    .filter(|f| f.category == *c)
                    .map(|f| {
                        json!({
                            "id": f.id,
                            "name": f.name,
                            "on": f.effective(),
                            "default": f.default_on,
                            "source": f.source,
                            "license": f.license,
                        })
                    })
                    .collect();
                (!lists.is_empty()).then(|| {
                    json!({
                        "id": serde_json::to_value(c).unwrap_or(Value::Null),
                        "title": c.title(),
                        "lists": lists,
                    })
                })
            })
            .collect();
        let (on, total) = self.filters_on();
        json!({
            "sections": sections,
            "filter_categories": categories,
            "filters_on": on,
            "filters_total": total,
            "warnings": self.warnings,
        })
    }

    /// Applies the changes Tantalum's Settings page sends:
    /// `{"features": {name: bool|null}, "filter_lists": {id: bool|null}}`,
    /// where `null` returns to the default. Only shown features and the
    /// app's own lists may change; anything else refuses the whole change,
    /// so nothing is half applied. A choice equal to the default is stored
    /// as no choice, so a later change of default still reaches the user.
    ///
    /// # Errors
    /// What was refused, for the page to show.
    pub fn apply_browser_changes(&mut self, labels: &Labels, changes: &Value) -> Result<(), String> {
        let obj = changes.as_object().ok_or("changes must be an object")?;
        if let Some(key) = obj.keys().find(|k| *k != "features" && *k != "filter_lists") {
            return Err(format!("unknown setting group {key:?}"));
        }
        let entries = |key: &str| -> Result<Vec<(String, Option<bool>)>, String> {
            let Some(group) = obj.get(key) else { return Ok(Vec::new()) };
            let group = group.as_object().ok_or_else(|| format!("{key} must be an object"))?;
            group
                .iter()
                .map(|(name, v)| match v {
                    Value::Bool(b) => Ok((name.clone(), Some(*b))),
                    Value::Null => Ok((name.clone(), None)),
                    _ => Err(format!("{key}.{name} must be true, false or null")),
                })
                .collect()
        };
        let features = entries("features")?;
        let lists = entries("filter_lists")?;
        for (name, _) in &features {
            if labels.shown(name).is_none() || !self.knobs.iter().any(|k| &k.name == name) {
                return Err(format!("{name} cannot be changed here"));
            }
        }
        for (id, _) in &lists {
            if !self.filters.iter().any(|f| &f.id == id) {
                return Err(format!("{id} is not one of Tantalum's filter lists"));
            }
        }
        for (name, value) in features {
            if let Some(k) = self.knobs.iter_mut().find(|k| k.name == name) {
                k.setting = value.filter(|v| Some(*v) != k.default_on);
                self.dirty = true;
            }
        }
        for (id, value) in lists {
            if let Some(f) = self.filters.iter_mut().find(|f| f.id == id) {
                f.setting = value.filter(|v| *v != f.default_on);
                self.dirty = true;
            }
        }
        Ok(())
    }
}

/// Where an installed Tantalum.app is, if anywhere.
#[must_use]
pub fn find_app(home: &Path) -> Option<PathBuf> {
    [PathBuf::from("/Applications/Tantalum.app"), home.join("Applications/Tantalum.app")]
        .into_iter()
        .find(|p| p.join("Contents/Info.plist").is_file())
}

/// Longest change set the Settings page may send: every switch and list at
/// once is a few kilobytes.
pub const MAX_CHANGES: usize = 64 << 10;

/// Reads a change set from the Settings page, refusing an oversized one
/// before parsing it.
pub fn parse_changes(input: &str) -> Result<Value, String> {
    if input.len() > MAX_CHANGES {
        return Err(format!("the changes are longer than {MAX_CHANGES} bytes"));
    }
    serde_json::from_str(input).map_err(|e| format!("the changes are not JSON: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn model(home: &Path) -> Model {
        Model::load_with_app(home, &home.join("no-system-config"), None)
    }

    /// An installed app carrying lists `a` (on by default) and `b` (off).
    fn app_with_lists(root: &Path) -> PathBuf {
        use crate::filters::BundledList;
        let app = root.join("Tantalum.app");
        let dir = app.join("Contents/Resources").join(LISTS_DIR);
        fs::create_dir_all(&dir).unwrap();
        let list = |id: &str, default: bool, category: Category| BundledList {
            id: id.into(),
            name: format!("List {id}"),
            category,
            default,
            license: "GPL-3.0".into(),
            source: format!("https://lists.example/{id}.txt"),
            sha256: "0".repeat(64),
        };
        let index = BundledIndex {
            version: "449409".into(),
            lists: vec![list("a", true, Category::Ads), list("b", false, Category::Security)],
        };
        fs::write(dir.join(INDEX_FILE), index.to_toml().unwrap()).unwrap();
        app
    }

    fn model_with_app(home: &Path) -> Model {
        let app = app_with_lists(home);
        Model::load_with_app(home, &home.join("no-system-config"), Some(&app))
    }

    fn labels() -> Labels {
        Labels::embedded().unwrap()
    }

    #[test]
    fn the_settings_page_sees_labelled_features_by_section_and_lists_by_category() {
        let home = tempfile::tempdir().unwrap();
        let view = model_with_app(home.path()).browser_view(&labels());
        let sections = view["sections"].as_array().unwrap();
        let names: Vec<&str> = sections
            .iter()
            .flat_map(|s| s["features"].as_array().unwrap())
            .map(|f| f["name"].as_str().unwrap())
            .collect();
        assert!(names.contains(&"TantalumLocalCalculator"));
        for hidden in ["MiddleClickCopyPaste", "NetworkServiceUnsandboxedFallback", "OptimizationGuideModelDownloading"]
        {
            assert!(!names.contains(&hidden), "{hidden} is hidden");
        }
        let browsing = sections.iter().find(|s| s["id"] == "browsing").unwrap();
        let calc =
            browsing["features"].as_array().unwrap().iter().find(|f| f["name"] == "TantalumLocalCalculator").unwrap();
        assert_eq!(calc["label"], "Answer sums in the address bar");
        assert_eq!(calc["on"], true);
        assert_eq!(calc["changed"], false);
        let cats: Vec<&str> =
            view["filter_categories"].as_array().unwrap().iter().map(|c| c["id"].as_str().unwrap()).collect();
        assert_eq!(cats, ["ads", "security"]);
        assert_eq!((view["filters_on"].as_u64(), view["filters_total"].as_u64()), (Some(1), Some(2)));
    }

    #[test]
    fn changes_from_the_settings_page_save_as_the_launcher_reads_them() {
        let home = tempfile::tempdir().unwrap();
        let mut m = model_with_app(home.path());
        m.apply_browser_changes(
            &labels(),
            &json!({"features": {"TantalumLocalCalculator": false, "ShowPunycodeDomains": false},
                    "filter_lists": {"a": false, "b": true}}),
        )
        .unwrap();
        m.save().unwrap();
        let (saved, _) = config::load_user(&home.path().join(USER_FILE));
        assert_eq!(saved.features.get("TantalumLocalCalculator"), Some(&false));
        assert!(!saved.features.contains_key("ShowPunycodeDomains"), "equal to its default: not a choice");
        assert_eq!(saved.filter_lists.get("a"), Some(&false));
        assert_eq!(saved.filter_lists.get("b"), Some(&true));

        let mut m = model_with_app(home.path());
        m.apply_browser_changes(&labels(), &json!({"features": {"TantalumLocalCalculator": null}})).unwrap();
        m.save().unwrap();
        let (saved, _) = config::load_user(&home.path().join(USER_FILE));
        assert!(!saved.features.contains_key("TantalumLocalCalculator"), "null returns to the default");
    }

    #[test]
    fn a_refused_change_applies_nothing() {
        let home = tempfile::tempdir().unwrap();
        for bad in [
            json!({"features": {"TantalumLocalCalculator": false, "NetworkServiceUnsandboxedFallback": true}}),
            json!({"features": {"TantalumLocalCalculator": false, "NotAFeature": true}}),
            json!({"features": {"TantalumLocalCalculator": false}, "filter_lists": {"../x": true}}),
            json!({"features": {"TantalumLocalCalculator": "off"}}),
            json!({"features": {"TantalumLocalCalculator": false}, "system": {"allow_unsafe_flags": true}}),
            json!([1, 2]),
        ] {
            let mut m = model_with_app(home.path());
            let before = m.settings();
            assert!(m.apply_browser_changes(&labels(), &bad).is_err(), "{bad}");
            assert_eq!(m.settings(), before, "{bad} changed something");
        }
    }

    #[test]
    fn filter_lists_come_from_the_app_and_save_as_the_launcher_reads_them() {
        let home = tempfile::tempdir().unwrap();
        let mut m = model_with_app(home.path());
        assert_eq!(
            m.filters.iter().map(|f| (f.id.as_str(), f.effective())).collect::<Vec<_>>(),
            [("a", true), ("b", false)]
        );
        assert_eq!(m.filters_on(), (1, 2));
        m.toggle_filter("b");
        m.toggle_filter("a");
        assert!(m.dirty);
        m.save().unwrap();
        let (settings, warning) = config::load_user(&home.path().join(USER_FILE));
        assert!(warning.is_none());
        assert_eq!(settings.filter_lists, [("a".to_owned(), false), ("b".to_owned(), true)].into_iter().collect());
        let again = model_with_app(home.path());
        assert_eq!(again.filters_on(), (1, 2));
        assert!(!again.filters[0].effective() && again.filters[1].effective());
    }

    #[test]
    fn returning_a_list_to_its_default_writes_nothing_for_it() {
        let home = tempfile::tempdir().unwrap();
        let mut m = model_with_app(home.path());
        m.toggle_filter("b");
        m.toggle_filter("b");
        assert!(m.settings().filter_lists.is_empty(), "toggled back: same as the default");
        m.toggle_filter("a");
        m.reset_filters();
        assert!(m.settings().filter_lists.is_empty());
    }

    #[test]
    fn unknown_list_ids_are_flagged_and_dropped_on_save_but_kept_without_an_app() {
        let home = tempfile::tempdir().unwrap();
        let path = home.path().join(USER_FILE);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, "[filter_lists]\ngone = true\nb = true\n").unwrap();
        let without_app = model(home.path());
        assert!(without_app.filters.is_empty());
        assert_eq!(without_app.settings().filter_lists.len(), 2, "nothing to check against: kept");
        let mut m = model_with_app(home.path());
        assert!(m.warnings.iter().any(|w| w.contains("gone")), "{:?}", m.warnings);
        m.save().unwrap();
        let text = fs::read_to_string(&path).unwrap();
        assert!(!text.contains("gone") && text.contains("b = true"), "{text}");
    }

    #[test]
    fn knobs_are_the_introduced_features_and_baseline_the_changed_ones() {
        let home = tempfile::tempdir().unwrap();
        let m = model(home.path());
        assert!(m.knobs.iter().any(|k| k.name == "ShowPunycodeDomains" && k.default_on == Some(false)));
        assert!(m.knobs.iter().all(|k| k.name != "StrictOriginIsolation"));
        assert!(m.baseline.iter().any(|b| b.name == "StrictOriginIsolation" && b.trivalent == FeatureDefault::Enabled));
        assert!(m.port.iter().any(|r| r.status == MacStatus::Skip));
        assert!(m.warnings.is_empty(), "{:?}", m.warnings);
    }

    #[test]
    fn toggling_saves_and_reloads() {
        let home = tempfile::tempdir().unwrap();
        let mut m = model(home.path());
        m.toggle("ShowPunycodeDomains");
        assert!(m.dirty);
        m.save().unwrap();
        assert!(!m.dirty);
        let mode = fs::metadata(&m.settings_path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
        let again = model(home.path());
        let k = again.knobs.iter().find(|k| k.name == "ShowPunycodeDomains").unwrap();
        assert_eq!(k.setting, Some(true));
        assert_eq!(k.effective(), Some(true));
    }

    #[test]
    fn the_saved_file_is_what_the_launcher_reads() {
        let home = tempfile::tempdir().unwrap();
        let mut m = model(home.path());
        m.toggle("ShowPunycodeDomains");
        m.save().unwrap();
        let (settings, warning) = config::load_user(&home.path().join(USER_FILE));
        assert!(warning.is_none());
        assert_eq!(settings.features.get("ShowPunycodeDomains"), Some(&true));
    }

    #[test]
    fn reset_writes_nothing_for_that_knob() {
        let home = tempfile::tempdir().unwrap();
        let mut m = model(home.path());
        m.toggle("PdfJavaScript");
        m.reset("PdfJavaScript");
        assert!(m.settings().features.is_empty());
    }

    #[test]
    fn baseline_overrides_in_the_user_file_are_flagged() {
        let home = tempfile::tempdir().unwrap();
        let path = home.path().join(USER_FILE);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, "[features]\nStrictOriginIsolation = false\n").unwrap();
        let m = model(home.path());
        assert!(m.warnings.iter().any(|w| w.contains("StrictOriginIsolation")), "{:?}", m.warnings);
        // Saving from the app drops the ineffective entry.
        let mut m = m;
        m.save().unwrap();
        assert!(!fs::read_to_string(&path).unwrap().contains("StrictOriginIsolation"));
    }

    #[test]
    fn an_oversized_or_malformed_change_set_is_refused() {
        let at_limit = format!("{{\"features\":{{}},\"pad\":\"{}\"}}", "a".repeat(MAX_CHANGES - 25));
        assert!(at_limit.len() <= MAX_CHANGES);
        assert!(parse_changes(&at_limit).is_ok());
        let over = format!("{{\"pad\":\"{}\"}}", "a".repeat(MAX_CHANGES));
        assert!(parse_changes(&over).unwrap_err().contains("longer than"));
        assert!(parse_changes("{features").unwrap_err().contains("not JSON"));
    }
}
