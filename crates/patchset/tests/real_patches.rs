//! Checks the real `patches/` tree, `macos/patches.toml` and
//! `macos/features.toml` against each other.
#![forbid(unsafe_code)]
#![allow(clippy::unwrap_used, clippy::expect_used)] // test-only crate

use std::path::PathBuf;

use tantalum_patchset::manifest::is_linux_only_source;
use tantalum_patchset::{
    Catalog, EMBEDDED_CATALOG, EMBEDDED_MANIFEST, FeatureDefault, FeatureKind, MacStatus, Manifest, Origin, Series,
};

fn patches_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../patches")
}

#[test]
fn every_patch_in_the_series_parses_strictly() {
    let patches = tantalum_patchset::load(&patches_dir()).unwrap();
    assert!(patches.len() > 100, "series unexpectedly small: {}", patches.len());
    for p in &patches {
        assert!(!p.files.is_empty(), "{} has no file diffs", p.entry.path);
    }
}

#[test]
fn series_order_and_numbering_match_the_rpm_spec() {
    let series = Series::discover(&patches_dir()).unwrap();
    let e = &series.entries;
    let first_trivalent = e.iter().position(|e| e.origin == Origin::Trivalent).unwrap();
    let first_macos = e.iter().position(|e| e.origin == Origin::MacosVanadium).unwrap();
    let first_macos_own = e.iter().position(|e| e.origin == Origin::MacosTrivalent).unwrap();
    assert!(e[..first_trivalent].iter().all(|e| e.origin == Origin::Vanadium));
    assert!(e[first_trivalent..first_macos].iter().all(|e| e.origin == Origin::Trivalent));
    assert!(e[first_macos..first_macos_own].iter().all(|e| e.origin == Origin::MacosVanadium));
    assert!(e[first_macos_own..].iter().all(|e| e.origin == Origin::MacosTrivalent));
    for (i, e) in e[..first_trivalent].iter().enumerate() {
        assert_eq!(e.rpm_number, Some(2000 + u32::try_from(i).unwrap()));
    }
    for (i, e) in e[first_trivalent..first_macos].iter().enumerate() {
        assert_eq!(e.rpm_number, Some(3000 + u32::try_from(i).unwrap()));
    }
    // The RPM build never applies the macOS-only group.
    assert!(e[first_macos..].iter().all(|e| e.rpm_number.is_none()));
}

/// A Vanadium patch kept for macOS only must not also be in Trivalent's
/// Vanadium set, or the macOS build would apply it twice.
#[test]
fn macos_only_vanadium_patches_are_not_already_carried() {
    let patches = tantalum_patchset::load(&patches_dir()).unwrap();
    let subject = |p: &tantalum_patchset::LoadedPatch| -> String {
        let text = std::fs::read_to_string(patches_dir().join(&p.entry.path)).unwrap();
        let line = text.lines().find_map(|l| l.strip_prefix("Subject: ")).unwrap_or_default();
        line.trim_start_matches("[PATCH] ").to_lowercase()
    };
    let carried: Vec<String> = patches.iter().filter(|p| p.entry.origin == Origin::Vanadium).map(subject).collect();
    let macos: Vec<_> = patches.iter().filter(|p| p.entry.origin == Origin::MacosVanadium).collect();
    assert!(!macos.is_empty());
    for p in macos {
        let s = subject(p);
        assert!(!s.is_empty(), "{} has no Subject: line", p.entry.path);
        assert!(!carried.contains(&s), "{} is already in third_party/vanadium; delete the macOS copy", p.entry.path);
    }
}

/// `copr_script.sh` orders patches with a shell glob, so the order depends on
/// the locale: under UTF-8 `modified-block-playing-...` sorts before
/// `modified-Restriction-of-...`, under the C locale after. That is harmless
/// only if every pair whose order depends on the collation touches disjoint files.
#[test]
fn locale_dependent_patch_order_cannot_change_the_result() {
    use std::collections::BTreeSet;
    let patches = tantalum_patchset::load(&patches_dir()).unwrap();
    let collation_key = |path: &str| {
        let name = path.rsplit('/').next().unwrap_or("");
        name.to_lowercase().chars().filter(char::is_ascii_alphanumeric).collect::<String>()
    };
    let mut swapped_pairs = 0;
    for origin in [Origin::Vanadium, Origin::Trivalent, Origin::MacosVanadium, Origin::MacosTrivalent] {
        let group: Vec<_> = patches.iter().filter(|p| p.entry.origin == origin).collect();
        for (i, a) in group.iter().enumerate() {
            for b in &group[i + 1..] {
                // `a` precedes `b` in byte order; does natural collation reverse them?
                if collation_key(&a.entry.path) <= collation_key(&b.entry.path) {
                    continue;
                }
                swapped_pairs += 1;
                let files_a: BTreeSet<&str> = a.files.iter().map(|f| f.path()).collect();
                let shared: Vec<&str> = b.files.iter().map(|f| f.path()).filter(|f| files_a.contains(f)).collect();
                assert!(
                    shared.is_empty(),
                    "{} and {} apply in a locale-dependent order and both touch {shared:?}",
                    a.entry.path,
                    b.entry.path
                );
            }
        }
    }
    // Known today: the two `modified-*` vanadium patches. Seeing zero would
    // mean the collation model above broke, not that the risk went away.
    assert!(swapped_pairs >= 1, "expected at least the known modified-* pair");
}

#[test]
fn the_macos_manifest_matches_the_series() {
    let series = Series::discover(&patches_dir()).unwrap();
    let manifest = Manifest::parse(EMBEDDED_MANIFEST).unwrap();
    manifest.validate(&series).unwrap();
}

#[test]
fn every_patch_that_only_touches_linux_sources_is_classified() {
    let manifest = Manifest::parse(EMBEDDED_MANIFEST).unwrap();
    for p in tantalum_patchset::load(&patches_dir()).unwrap() {
        if p.files.iter().all(|f| is_linux_only_source(f.path())) {
            let entry = manifest.entry(&p.entry.path);
            assert!(
                entry.is_some_and(|e| e.status != MacStatus::Partial),
                "{} touches only Linux sources; list it in macos/patches.toml as linux-only or skip",
                p.entry.path
            );
        }
    }
}

/// A patch left out of the macOS series must be a Fedora build fix, or a
/// Linux-group patch whose entry says what covers the same ground on macOS,
/// so no security patch is dropped from the Mac build unreviewed.
#[test]
fn only_build_fixes_and_covered_linux_patches_are_skipped_on_macos() {
    let manifest = Manifest::parse(EMBEDDED_MANIFEST).unwrap();
    for e in manifest.patches.iter().filter(|e| e.status == MacStatus::Skip) {
        let build_fix = e.path.starts_with("trivalent/fixes/");
        let covered_linux = e.path.starts_with("trivalent/linux/")
            && e.macos_equivalent.as_deref().is_some_and(|m| !m.trim().is_empty());
        assert!(
            build_fix || covered_linux,
            "{} is skipped on macOS but is neither a build fix nor a Linux patch with a macos_equivalent",
            e.path
        );
    }
}

#[test]
fn the_checked_in_feature_catalog_is_current() {
    let generated = Catalog::from_patches(&tantalum_patchset::load(&patches_dir()).unwrap()).to_toml();
    assert!(
        generated == EMBEDDED_CATALOG,
        "macos/features.toml is stale; run `cargo run -p tantalum-build -- catalog` and commit the result"
    );
}

#[test]
fn the_catalog_records_known_changes_correctly() {
    let catalog = Catalog::parse(EMBEDDED_CATALOG).unwrap();
    let puny = catalog.get("ShowPunycodeDomains").unwrap();
    assert_eq!((puny.kind, puny.default), (FeatureKind::Introduced, FeatureDefault::Disabled));
    let shader = catalog.get("GpuShaderDiskCache").unwrap();
    assert_eq!(
        (shader.kind, shader.default, shader.upstream_default),
        (FeatureKind::DefaultChanged, FeatureDefault::Disabled, Some(FeatureDefault::Enabled))
    );
    // Declared with omnibox_features.cc's short form, `enable_if(!IS_IOS)`.
    let starter = catalog.get("StarterPackExpansion").unwrap();
    assert_eq!(
        (starter.kind, starter.default, starter.upstream_default),
        (FeatureKind::DefaultChanged, FeatureDefault::Disabled, Some(FeatureDefault::Conditional))
    );
    let oac = catalog.get("OriginKeyedProcessesByDefault").unwrap();
    assert_eq!(oac.default, FeatureDefault::Enabled);
    // A changed default always records what it changed from.
    for f in &catalog.features {
        assert_eq!(f.kind == FeatureKind::DefaultChanged, f.upstream_default.is_some(), "{}", f.name);
        assert!(!f.name.is_empty() && !f.name.contains(char::is_whitespace), "{:?}", f.name);
    }
}

/// The macOS build parses hostile input with Chromium's Rust parsers. Each
/// must be switched on by the port's own patch, and only for macOS: the
/// Linux series must leave Chromium's default alone.
///
/// Expected to fail past Chromium 160, where upstream turns the CBOR pair on
/// and `rebase` drops `enable-rust-cbor-by-default.patch`. Then remove the CBOR
/// names here. That failure is not a regression.
#[test]
fn the_macos_build_switches_on_chromiums_rust_parsers() {
    const RUST_PARSERS: [&str; 6] = [
        "RustyJpegFeature",
        "RustyIcoFeature",
        "HttpChunkedDecoderInRust",
        "SafeBrowsingRustDmgParser",
        "UseRustCborParser",
        "UseRustCborWriter",
    ];
    let catalog = Catalog::from_patches(&tantalum_patchset::load(&patches_dir()).unwrap());
    for name in RUST_PARSERS {
        let f = catalog.get(name).unwrap_or_else(|| panic!("{name} is not switched by any patch"));
        assert_eq!(
            (f.kind, f.default, f.upstream_default),
            (FeatureKind::DefaultChanged, FeatureDefault::Enabled, Some(FeatureDefault::Disabled)),
            "{name}"
        );
        let entry = Series::discover(&patches_dir()).unwrap().get(&f.patch).cloned().unwrap();
        assert_eq!(entry.origin, Origin::MacosTrivalent, "{name} must be enabled by a macOS-only patch");
    }
}

/// The README of each macOS-only patch directory names the licence files
/// that cover its patches; a renamed or deleted licence file breaks that.
#[test]
fn the_macos_patch_readmes_name_licence_files_that_exist() {
    let macos = patches_dir().join("macos");
    let mut named = Vec::new();
    for group in ["vanadium", "trivalent"] {
        let dir = macos.join(group);
        let text = std::fs::read_to_string(dir.join("README.md")).unwrap();
        for (i, token) in text.split('`').enumerate() {
            if i % 2 == 1 && token.contains("LICENSE") {
                assert!(dir.join(token).is_file(), "{group}/README.md names {token}, which does not exist");
                named.push(format!("{group}:{token}"));
            }
        }
    }
    // Vanadium's LICENSE carries GrapheneOS's copyright line and points at
    // its exceptions; the GPL text alone is not enough.
    assert!(named.contains(&"vanadium:../../third_party/vanadium/LICENSE".to_owned()), "{named:?}");
}

/// Each macOS-only patch says in its group's README why it exists: a patch
/// with no row is unexplained, and a row with no patch is stale.
#[test]
fn every_macos_patch_has_a_readme_row_and_every_row_a_patch() {
    for group in ["vanadium", "trivalent"] {
        let dir = patches_dir().join("macos").join(group);
        let text = std::fs::read_to_string(dir.join("README.md")).unwrap();
        let mut rows: Vec<String> = text
            .lines()
            .filter_map(|l| l.strip_prefix("| `")?.split_once('`').map(|(name, _)| name.to_owned()))
            .filter(|name| name.ends_with(".patch"))
            .collect();
        let mut files: Vec<String> = std::fs::read_dir(&dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .filter(|n| n.ends_with(".patch"))
            .collect();
        rows.sort();
        files.sort();
        assert_eq!(rows, files, "{group}/README.md's table and the patch files disagree");
    }
}

/// Upstream turns these on by default on macOS but not on Linux, so
/// Trivalent's Linux patches never had to; a macOS-only patch must.
#[test]
fn the_macos_build_switches_off_gemini_in_chrome() {
    let catalog = Catalog::from_patches(&tantalum_patchset::load(&patches_dir()).unwrap());
    let series = Series::discover(&patches_dir()).unwrap();
    for name in ["Glic", "GlicWarming", "SkillsEnabled"] {
        let f = catalog.get(name).unwrap_or_else(|| panic!("{name} is not switched by any patch"));
        assert_eq!(
            (f.kind, f.default, f.upstream_default),
            (FeatureKind::DefaultChanged, FeatureDefault::Disabled, Some(FeatureDefault::Conditional)),
            "{name}"
        );
        assert_eq!(series.get(&f.patch).unwrap().origin, Origin::MacosTrivalent, "{name}");
    }
}

/// On macOS the network service is always sandboxed except after a failed
/// launch, when upstream falls back to no sandbox; the macOS build keeps
/// that fallback behind a feature that is off.
#[test]
fn the_macos_build_keeps_the_network_service_sandboxed_after_a_failed_launch() {
    let catalog = Catalog::from_patches(&tantalum_patchset::load(&patches_dir()).unwrap());
    let name = "NetworkServiceUnsandboxedFallback";
    let f = catalog.get(name).unwrap_or_else(|| panic!("{name} is not added by any patch"));
    assert_eq!((f.kind, f.default), (FeatureKind::Introduced, FeatureDefault::Disabled));
    let series = Series::discover(&patches_dir()).unwrap();
    assert_eq!(series.get(&f.patch).unwrap().origin, Origin::MacosTrivalent);
}

/// A fresh macOS profile sends nothing to Google but component updates (the
/// privacy audit in docs/MACOS.md). The switches below carry that claim; if a
/// rebase drops a patch or flips one, this fails.
#[test]
fn the_switches_the_privacy_audit_relies_on_are_all_off() {
    let catalog = Catalog::from_patches(&tantalum_patchset::load(&patches_dir()).unwrap());
    let series = Series::discover(&patches_dir()).unwrap();
    for name in [
        // AI
        "Glic",
        "GlicWarming",
        "SkillsEnabled",
        "ApiGlicPrivate",
        "AimEnabled",
        "Aim3pEntrypoint",
        "StarterPackExpansion",
        "LensOverlay",
        "LensStandalone",
        "OptimizationHints",
        "OptimizationGuideModelDownloading",
        // Google services that run without an account
        "AutofillServerCommunication",
        "InterestFeedV2",
        "MediaDrmPreprovisioning",
        "NetworkTimeServiceQuerying",
        // macOS and reporting
        "Handoff",
        "NetworkErrorLogging",
    ] {
        let f = catalog.get(name).unwrap_or_else(|| panic!("{name} is no longer switched by any patch"));
        assert_eq!(f.default, FeatureDefault::Disabled, "{name} is not off by default");
    }
    // Defaults that are preferences rather than features.
    for patch in [
        "trivalent/privacy/disable-metrics-reporting.patch",
        "trivalent/privacy/disable-ai-features-and-components-by-default.patch",
        "trivalent/privacy/disable-search-suggest-by-default.patch",
        "trivalent/privacy/disable-sync-by-default.patch",
        "trivalent/privacy/disable-gcm.patch",
        "trivalent/force-disable-safe-browsing.patch",
        "trivalent/disable-variations.patch",
        // Also gates the DNS probe to 8.8.8.8 and captive portal checks.
        "third_party/vanadium/0076-disable-navigation-error-correction-by-default.patch",
        "third_party/vanadium/0078-disable-network-prediction-by-default.patch",
        "third_party/vanadium/0097-disable-component-updater-pings-by-default.patch",
        "macos/trivalent/update-only-security-components.patch",
        "third_party/vanadium/0113-disable-trials-of-privacy-aware-analytics-advertisin.patch",
    ] {
        assert!(series.get(patch).is_some(), "{patch} is no longer in the series");
    }
}

/// Component updates go through GrapheneOS's Vanadium proxies by default,
/// and the rewrite sits where every downloader (on macOS, the background
/// downloader first) takes its URLs; Widevine stays on Google's hosts.
#[test]
fn component_updates_go_through_vanadium_proxies_except_widevine() {
    let patches = tantalum_patchset::load(&patches_dir()).unwrap();
    let catalog = Catalog::from_patches(&patches);
    let f = catalog.get("VanadiumComponentServers").unwrap();
    assert_eq!((f.kind, f.default), (FeatureKind::Introduced, FeatureDefault::Enabled));
    let text = std::fs::read_to_string(patches_dir().join(&f.patch)).unwrap();
    for needle in [
        // update checks
        "+  if (host == \"update.googleapis.com\") {\n+    vanadium.SetHostStr(\"update.vanadium.app\");",
        "+  std::ranges::transform(urls, urls.begin(), &update_client::ViaVanadiumServers);",
        // downloads, at the entry point every downloader shares
        "+    GURL via = ViaVanadiumServers(url);",
        "+  vanadium.SetHostStr(\"dl.vanadium.app\");",
        // Widevine is left alone
        "url.ExtractFileName().starts_with(\"oimompecagnajdejgnnjijobebaeigek\")",
    ] {
        assert!(text.contains(needle), "{} no longer contains {needle}", f.patch);
    }
    assert!(text.contains("+++ b/components/update_client/crx_downloader.cc"), "the rewrite left CrxDownloader");
}

/// Handoff is a Trivalent feature on macOS, off until the user turns it on;
/// the patch must also stop AppController from publishing while it is off.
#[test]
fn handoff_is_a_trivalent_feature_that_starts_off() {
    let patches = tantalum_patchset::load(&patches_dir()).unwrap();
    let catalog = Catalog::from_patches(&patches);
    let f = catalog.get("Handoff").unwrap();
    assert_eq!((f.kind, f.default), (FeatureKind::Introduced, FeatureDefault::Disabled));
    let p = patches.iter().find(|p| p.entry.path == f.patch).unwrap();
    assert_eq!(p.entry.origin, Origin::MacosTrivalent);
    let text = std::fs::read_to_string(patches_dir().join(&f.patch)).unwrap();
    assert!(
        text.contains("+  if (!base::FeatureList::IsEnabled(kHandoff))\n+    return NO;"),
        "the eligibility check is gone from {}",
        f.patch
    );
}

/// The macOS-only patches harden the compiler flags of every C and C++
/// target: the strong stack protector replaces the plain one in Apple
/// release builds, and signed overflow wraps.
#[test]
fn the_macos_build_compiles_with_the_strong_stack_protector_and_fwrapv() {
    use tantalum_patchset::diff::Line;
    let mut added = Vec::new();
    let mut removed = Vec::new();
    for p in tantalum_patchset::load(&patches_dir()).unwrap() {
        if p.entry.origin != Origin::MacosTrivalent {
            continue;
        }
        for f in p.files.iter().filter(|f| f.path() == "build/config/compiler/BUILD.gn") {
            for line in f.hunks.iter().flat_map(|h| &h.lines) {
                match line {
                    Line::Added(l) => added.push(l.trim().to_owned()),
                    Line::Removed(l) => removed.push(l.trim().to_owned()),
                    _ => {}
                }
            }
        }
    }
    assert!(removed.contains(&r#"cflags += [ "-fstack-protector" ]"#.to_owned()), "{removed:?}");
    assert!(!added.iter().any(|l| l.contains(r#""-fstack-protector" ]"#)), "{added:?}");
    assert!(added.contains(&r#"cflags += [ "-fstack-protector-strong" ]"#.to_owned()), "{added:?}");
    assert!(added.contains(&r#"cflags += [ "-fwrapv" ]"#.to_owned()), "{added:?}");
}

/// A feature the series introduced stays a user switch when a later patch
/// flips its default: upstream never had it, so it is not a baseline change.
#[test]
fn a_later_default_flip_keeps_a_series_feature_introduced() {
    let catalog = Catalog::from_patches(&tantalum_patchset::load(&patches_dir()).unwrap());
    let f = catalog.get("TantalumNewTabRowOnTop").unwrap();
    assert_eq!((f.kind, f.default), (FeatureKind::Introduced, FeatureDefault::Disabled));
    assert_eq!(f.upstream_default, None);
    assert!(f.patch.contains("move-new-tab-down"), "{}", f.patch);
    assert!(f.description.is_some(), "lost the description from the patch that added it");
    for f in &catalog.features {
        if f.kind == FeatureKind::DefaultChanged {
            assert!(!f.name.starts_with("Tantalum"), "{} is ours but listed as a baseline change", f.name);
        }
    }
}
