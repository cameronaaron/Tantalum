//! How Tantalum's Settings page presents each switchable feature, from
//! `macos/settings.toml`: a section, a label and a one-line summary, or the
//! reason it is hidden. [`Labels::check`] requires an entry for every
//! feature the catalog lets a user change, so none reaches the page with a
//! developer's description, or not at all.

use std::collections::BTreeMap;

use serde::Deserialize;
use tantalum_patchset::{Catalog, FeatureKind};

/// The labels built into this launcher.
pub const EMBEDDED_LABELS: &str = include_str!("../../../macos/settings.toml");

/// Settings page sections, in the order they are shown.
pub const SECTIONS: [(&str, &str); 5] =
    [("privacy", "Privacy"), ("security", "Security"), ("browsing", "Browsing"), ("tabs", "Tabs"), ("look", "Look")];

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Entry {
    pub name: String,
    pub section: Option<String>,
    pub label: Option<String>,
    pub summary: Option<String>,
    /// Why the feature is not offered, if it is not.
    pub hidden: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct File {
    feature: Vec<Entry>,
}

/// A shown feature's text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Shown {
    pub section: String,
    pub label: String,
    pub summary: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Labels {
    shown: BTreeMap<String, Shown>,
    hidden: BTreeMap<String, String>,
}

impl Labels {
    /// Parses a labels file.
    ///
    /// # Errors
    /// Invalid TOML, a name listed twice, an entry both shown and hidden, a
    /// shown entry missing its text, or an unknown section.
    pub fn parse(text: &str) -> Result<Self, String> {
        let file: File = toml::from_str(text).map_err(|e| e.to_string())?;
        let mut labels = Self::default();
        for e in file.feature {
            let name = e.name.clone();
            if labels.shown.contains_key(&name) || labels.hidden.contains_key(&name) {
                return Err(format!("{name}: listed twice"));
            }
            match (e.hidden, e.section, e.label, e.summary) {
                (Some(reason), None, None, None) if !reason.trim().is_empty() => {
                    labels.hidden.insert(name, reason);
                }
                (None, Some(section), Some(label), Some(summary)) => {
                    if !SECTIONS.iter().any(|(id, _)| *id == section) {
                        return Err(format!("{name}: unknown section {section:?}"));
                    }
                    if label.trim().is_empty() || summary.trim().is_empty() {
                        return Err(format!("{name}: empty label or summary"));
                    }
                    labels.shown.insert(name, Shown { section, label, summary });
                }
                _ => {
                    return Err(format!(
                        "{name}: needs either `hidden` with a reason, or `section`, `label` and `summary`"
                    ));
                }
            }
        }
        Ok(labels)
    }

    /// The labels built into this launcher.
    ///
    /// # Errors
    /// As [`Labels::parse`]; the embedded file is tested, so only a broken
    /// build fails here.
    pub fn embedded() -> Result<Self, String> {
        Self::parse(EMBEDDED_LABELS).map_err(|e| format!("macos/settings.toml: {e}"))
    }

    /// Every feature a user may change has exactly one entry, and every
    /// entry names such a feature.
    ///
    /// # Errors
    /// The problems found, one per line.
    pub fn check(&self, catalog: &Catalog) -> Result<(), String> {
        let mut problems = Vec::new();
        let introduced: Vec<&str> =
            catalog.features.iter().filter(|f| f.kind == FeatureKind::Introduced).map(|f| f.name.as_str()).collect();
        for name in &introduced {
            if !self.shown.contains_key(*name) && !self.hidden.contains_key(*name) {
                problems.push(format!("{name}: no entry in macos/settings.toml"));
            }
        }
        for name in self.shown.keys().chain(self.hidden.keys()) {
            if !introduced.contains(&name.as_str()) {
                problems.push(format!("{name}: not a feature users may change"));
            }
        }
        if problems.is_empty() { Ok(()) } else { Err(problems.join("\n")) }
    }

    #[must_use]
    pub fn shown(&self, name: &str) -> Option<&Shown> {
        self.shown.get(name)
    }

    #[must_use]
    pub fn is_hidden(&self, name: &str) -> bool {
        self.hidden.contains_key(name)
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;
    use tantalum_patchset::EMBEDDED_CATALOG;

    #[test]
    fn every_switchable_feature_is_labelled_or_hidden() {
        let catalog = Catalog::parse(EMBEDDED_CATALOG).unwrap();
        Labels::embedded().unwrap().check(&catalog).unwrap();
    }

    #[test]
    fn a_missing_or_stray_entry_is_caught() {
        let catalog = Catalog::parse(EMBEDDED_CATALOG).unwrap();
        let without_one = EMBEDDED_LABELS.replacen("name = \"HideProfileIcon\"", "name = \"NotAFeature\"", 1);
        let err = Labels::parse(&without_one).unwrap().check(&catalog).unwrap_err();
        assert!(err.contains("HideProfileIcon: no entry"), "{err}");
        assert!(err.contains("NotAFeature: not a feature"), "{err}");
    }

    #[test]
    fn half_written_entries_are_refused() {
        for bad in [
            "[[feature]]\nname = \"A\"\nsection = \"look\"\nlabel = \"x\"\n",
            "[[feature]]\nname = \"A\"\nhidden = \"why\"\nlabel = \"x\"\n",
            "[[feature]]\nname = \"A\"\nhidden = \" \"\n",
            "[[feature]]\nname = \"A\"\nsection = \"nowhere\"\nlabel = \"x\"\nsummary = \"y\"\n",
            "[[feature]]\nname = \"A\"\nhidden = \"a\"\n[[feature]]\nname = \"A\"\nhidden = \"b\"\n",
        ] {
            assert!(Labels::parse(bad).is_err(), "{bad}");
        }
    }
}
