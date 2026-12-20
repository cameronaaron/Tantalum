//! Compiles and runs macos/tests/tidy_pins_test.cc against the Tidy Pinned
//! Tabs decisions that zip-more-commands-into-the-menus.patch adds to
//! tantalum_tab_tidy.h, rebuilt from the patches, so the command the browser
//! ships is the one tested.
#![forbid(unsafe_code)]
#![allow(clippy::unwrap_used, clippy::expect_used)] // test-only crate

mod common;

#[test]
fn the_shipped_tidy_pins_decisions_pass_their_test() {
    common::build_and_run_series(
        &[
            "patches/macos/trivalent/use-tidying-tools-in-the-tab-menu.patch",
            "patches/macos/trivalent/use-tidying-tools-on-a-timer.patch",
            "patches/macos/trivalent/zip-more-commands-into-the-menus.patch",
        ],
        "chrome/browser/ui/tantalum_tab_tidy.h",
        "macos/tests/tidy_pins_test.cc",
    );
}
