//! Compiles and runs macos/tests/tab_tidy_test.cc against the tidying
//! decisions that use-tidying-tools-in-the-tab-menu.patch creates and
//! use-tidying-tools-on-a-timer.patch extends, rebuilt from the patches,
//! so the commands the browser ships are the ones tested.
#![forbid(unsafe_code)]
#![allow(clippy::unwrap_used, clippy::expect_used)] // test-only crate

mod common;

#[test]
fn the_shipped_tab_tidying_decisions_pass_their_test() {
    let header = common::build_and_run_series(
        &[
            "patches/macos/trivalent/use-tidying-tools-in-the-tab-menu.patch",
            "patches/macos/trivalent/use-tidying-tools-on-a-timer.patch",
        ],
        "chrome/browser/ui/tantalum_tab_tidy.h",
        "macos/tests/tab_tidy_test.cc",
    );
    // The header must stay free of Chromium types to build here.
    assert!(!header.contains("#include \"base/") && !header.contains("#include \"chrome/"), "{header}");
}
