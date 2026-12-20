//! Compiles and runs macos/tests/gesture_strokes_test.cc against the
//! gesture reader taken from run-commands-with-mouse-gestures.patch
//! itself, so the code the browser ships is the code tested.
#![forbid(unsafe_code)]
#![allow(clippy::unwrap_used, clippy::expect_used)] // test-only crate

mod common;

#[test]
fn the_shipped_gesture_reader_passes_its_test() {
    let header = common::build_and_run(
        "patches/macos/trivalent/run-commands-with-mouse-gestures.patch",
        "chrome/browser/ui/tabs/tantalum_gesture_strokes.h",
        "macos/tests/gesture_strokes_test.cc",
    );
    // The header must stay free of Chromium types to build here.
    assert!(!header.contains("#include \"base/") && !header.contains("#include \"chrome/"), "{header}");
}
