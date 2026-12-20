#![forbid(unsafe_code)]
#![cfg(target_os = "macos")]
#![allow(clippy::unwrap_used, clippy::expect_used)] // test-only crate

//! Launches the real GPUI app and waits for its first frame. Needs a logged-in window
//! server session, so it is opt-in: `cargo test -p tantalum-control -- --ignored`.

use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use tantalum_patchset::{Catalog, EMBEDDED_CATALOG, FeatureKind};

#[test]
#[ignore = "needs a window server session"]
fn window_opens_and_renders_the_catalog_with_text() {
    let mut child =
        Command::new(env!("CARGO_BIN_EXE_tantalum-control")).arg("--smoke").stdout(Stdio::piped()).spawn().unwrap();
    let deadline = Instant::now() + Duration::from_secs(60);
    let status = loop {
        if let Some(s) = child.try_wait().unwrap() {
            break s;
        }
        if Instant::now() > deadline {
            child.kill().unwrap();
            panic!("no frame within 60 s");
        }
        std::thread::sleep(Duration::from_millis(100));
    };
    let out = std::io::read_to_string(child.stdout.take().unwrap()).unwrap();
    assert!(status.success(), "{status}: {out}");
    let catalog = Catalog::parse(EMBEDDED_CATALOG).unwrap();
    let introduced = catalog.features.iter().filter(|f| f.kind == FeatureKind::Introduced).count();
    assert!(introduced > 0);
    assert!(out.contains(&format!("rendered {introduced} settings")), "{out}");
    let fonts: usize = out.rsplit("with ").next().and_then(|t| t.split_whitespace().next()?.parse().ok()).unwrap();
    assert!(fonts > 0, "GPUI has no text system, so the window shows no text: {out}");
}
