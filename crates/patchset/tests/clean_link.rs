//! Compiles and runs macos/tests/clean_link_test.cc against the header that
//! copy-links-without-tracking-parameters.patch creates, taken from the
//! patch itself, so the rule the browser ships is the rule tested.
#![forbid(unsafe_code)]
#![allow(clippy::unwrap_used, clippy::expect_used)] // test-only crate

mod common;

#[test]
fn the_shipped_link_cleaning_rule_passes_its_test() {
    let header = common::build_and_run(
        "patches/macos/trivalent/copy-links-without-tracking-parameters.patch",
        "chrome/common/tantalum/clean_link.h",
        "macos/tests/clean_link_test.cc",
    );
    assert!(header.contains("CleanQuery") && header.contains("utm_"), "{header}");
}
