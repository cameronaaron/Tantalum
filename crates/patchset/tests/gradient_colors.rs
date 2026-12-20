//! Compiles and runs macos/tests/gradient_colors_test.cc against the colour
//! maths that paint-profile-gradient-themes.patch creates, taken from the
//! patch itself, so the gradient the browser paints is the one tested.
#![forbid(unsafe_code)]
#![allow(clippy::unwrap_used, clippy::expect_used)] // test-only crate

mod common;

#[test]
fn the_shipped_gradient_colours_pass_their_test() {
    let header = common::build_and_run(
        "patches/macos/trivalent/paint-profile-gradient-themes.patch",
        "chrome/browser/ui/views/frame/tantalum_gradient_colors.h",
        "macos/tests/gradient_colors_test.cc",
    );
    assert!(header.contains("StopsFor") && header.contains("kHueTurnDegrees"), "{header}");
}
