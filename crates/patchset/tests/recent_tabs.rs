//! Compiles and runs macos/tests/recent_tabs_test.cc against the order
//! Control-Tab walks, taken from
//! walk-back-through-recent-tabs-with-control-tab.patch itself, so the
//! code the browser ships is the code tested.
#![forbid(unsafe_code)]
#![allow(clippy::unwrap_used, clippy::expect_used)] // test-only crate

mod common;

#[test]
fn the_shipped_recent_tab_order_passes_its_test() {
    let header = common::build_and_run(
        "patches/macos/trivalent/walk-back-through-recent-tabs-with-control-tab.patch",
        "chrome/browser/ui/tantalum_recent_tabs.h",
        "macos/tests/recent_tabs_test.cc",
    );
    // The header must stay free of Chromium types to build here.
    assert!(!header.contains("#include \"base/") && !header.contains("#include \"chrome/"), "{header}");
}
