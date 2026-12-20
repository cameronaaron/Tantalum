//! Compiles and runs macos/tests/calculator_test.cc against the evaluator
//! that add-local-calculator-answers.patch creates, taken from the patch
//! itself, so the parser the address bar ships is the parser tested.
#![forbid(unsafe_code)]
#![allow(clippy::unwrap_used, clippy::expect_used)] // test-only crate

mod common;

#[test]
fn the_shipped_calculator_passes_its_test() {
    let header = common::build_and_run(
        "patches/macos/trivalent/add-local-calculator-answers.patch",
        "components/omnibox/browser/tantalum_calculator.h",
        "macos/tests/calculator_test.cc",
    );
    // The bounds on untrusted input are what the test exercises.
    assert!(header.contains("kMaxInputLength = 200") && header.contains("kMaxDepth = 32"), "{header}");
}
