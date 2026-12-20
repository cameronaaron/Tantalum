//! Compiles and runs macos/tests/tab_contact_test.cc against the rule that
//! group-tabs-dropped-onto-each-other.patch creates in
//! tantalum_tab_contact.h, rebuilt from the patch, so the rule the browser
//! ships is the one tested.
#![forbid(unsafe_code)]
#![allow(clippy::unwrap_used, clippy::expect_used)] // test-only crate

mod common;

#[test]
fn the_shipped_tab_contact_rule_passes_its_test() {
    let header = common::build_and_run_series(
        &["patches/macos/trivalent/group-tabs-dropped-onto-each-other.patch"],
        "chrome/browser/ui/views/tabs/common/tantalum_tab_contact.h",
        "macos/tests/tab_contact_test.cc",
    );
    // The header must stay free of Chromium types to build here.
    assert!(!header.contains("#include"), "{header}");
}
