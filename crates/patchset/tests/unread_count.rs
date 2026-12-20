//! Compiles and runs macos/tests/unread_count_test.cc against the title
//! parser that show-unread-counts-on-pinned-tabs.patch creates, taken from
//! the patch itself, so the badge the browser draws comes from the parser
//! tested.
#![forbid(unsafe_code)]
#![allow(clippy::unwrap_used, clippy::expect_used)] // test-only crate

mod common;

#[test]
fn the_shipped_unread_count_parser_passes_its_test() {
    let header = common::build_and_run(
        "patches/macos/trivalent/show-unread-counts-on-pinned-tabs.patch",
        "chrome/browser/ui/views/tabs/tab/tantalum_unread_count.h",
        "macos/tests/unread_count_test.cc",
    );
    // Page titles are untrusted; the bounds are what the test exercises.
    assert!(header.contains("kMaxDigits = 5") && header.contains("kMaxPrefix = 24"), "{header}");
}
