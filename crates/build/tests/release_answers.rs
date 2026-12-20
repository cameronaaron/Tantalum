#![forbid(unsafe_code)]
#![allow(clippy::unwrap_used, clippy::expect_used)] // test-only crate

//! The version parsers against real answers from the two release services,
//! saved on 2026-12-18 (`tests/fixtures/`).

use tantalum_build::fetch::{Source, parse_copr, parse_latest};

const COPR: &str = include_str!("fixtures/copr-clean-source.json");
const MAC_STABLE: &str = include_str!("fixtures/mac-stable.json");

#[test]
fn the_real_copr_answer_names_the_linux_build_version() {
    assert_eq!(parse_copr(COPR).unwrap(), "159.0.8154.112");
    assert_eq!(Source::Trivalent.resolve(Some(COPR)).unwrap(), "159.0.8154.112");
}

#[test]
fn the_real_release_api_answer_names_mac_stable() {
    assert_eq!(parse_latest(MAC_STABLE).unwrap(), "160.0.8195.45");
}

#[test]
fn on_that_day_mac_stable_was_a_major_version_ahead() {
    // Why `trivalent`, not `mac-stable`, is the default.
    let major = |v: String| v.split('.').next().unwrap().parse::<u32>().unwrap();
    assert!(major(parse_latest(MAC_STABLE).unwrap()) > major(parse_copr(COPR).unwrap()));
}

/// The series' own version record, which `fetch`, `refresh`, `preview` and
/// `vanadium` default to, must parse; CI's `refresh --check` then applies
/// the series to exactly that version.
#[test]
fn the_checked_in_series_version_is_a_version() {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../macos/chromium-version.txt");
    let text = std::fs::read_to_string(&path).unwrap();
    let v = tantalum_build::fetch::Source::Series.resolve(Some(&text)).unwrap();
    assert_eq!(text, format!("{v}\n"), "one version and a newline");
}
