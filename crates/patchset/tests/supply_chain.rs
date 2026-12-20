//! Keeps the Rust toolchain pinned and the accepted dependency advisories
//! explained, and checks that CI uses both.
#![forbid(unsafe_code)]
#![allow(clippy::unwrap_used, clippy::expect_used)] // test-only crate

use std::fs;
use std::path::PathBuf;

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn read(rel: &str) -> String {
    fs::read_to_string(root().join(rel)).unwrap_or_else(|e| panic!("{rel}: {e}"))
}

#[test]
fn the_rust_toolchain_is_pinned_to_an_exact_release() {
    let doc: toml::Table = toml::from_str(&read("rust-toolchain.toml")).unwrap();
    let tc = doc["toolchain"].as_table().unwrap();
    let channel = tc["channel"].as_str().unwrap();
    let parts: Vec<&str> = channel.split('.').collect();
    assert!(
        parts.len() == 3 && parts.iter().all(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit())),
        "channel {channel:?} must be an exact release like 1.100.1, not stable, beta or nightly"
    );
    let components: Vec<&str> = tc["components"].as_array().unwrap().iter().map(|c| c.as_str().unwrap()).collect();
    for needed in ["clippy", "rustfmt"] {
        assert!(components.contains(&needed), "{needed} missing from {components:?}");
    }
}

#[test]
fn every_accepted_advisory_has_a_reason_and_an_expiry() {
    let doc: toml::Table = toml::from_str(&read("osv-scanner.toml")).unwrap();
    let ignored = doc.get("IgnoredVulns").and_then(toml::Value::as_array).cloned().unwrap_or_default();
    for v in &ignored {
        let id = v.get("id").and_then(toml::Value::as_str).unwrap_or_default();
        assert!(id.starts_with("RUSTSEC-") || id.starts_with("GHSA-"), "unexpected id {id:?}");
        let reason = v.get("reason").and_then(toml::Value::as_str).unwrap_or_default();
        assert!(reason.len() >= 80, "{id}: the reason must say why it is accepted and when to drop it");
        let until = v.get("ignoreUntil").and_then(toml::Value::as_datetime);
        assert!(until.is_some_and(|d| d.date.is_some()), "{id}: ignoreUntil must be a date, so it is looked at again");
    }
}

#[test]
fn ci_uses_the_pinned_toolchain_and_scans_the_lockfile() {
    let wf = read(".github/workflows/macos.yml");
    assert!(!wf.contains("toolchain install stable"), "CI must use rust-toolchain.toml, not the day's stable");
    assert!(
        wf.contains("--config=osv-scanner.toml") && wf.contains("--lockfile=Cargo.lock"),
        "CI must scan Cargo.lock"
    );
}
