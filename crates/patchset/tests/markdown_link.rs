//! Compiles and runs macos/tests/markdown_link_test.cc against the header
//! that work-with-page-addresses-and-windows-from-menus.patch creates, taken
//! from the patch itself, so the writer the browser ships is the one tested.
#![forbid(unsafe_code)]
#![allow(clippy::unwrap_used, clippy::expect_used)] // test-only crate

mod common;

#[test]
fn the_shipped_markdown_link_writer_passes_its_test() {
    let header = common::build_and_run(
        "patches/macos/trivalent/work-with-page-addresses-and-windows-from-menus.patch",
        "chrome/common/tantalum/markdown_link.h",
        "macos/tests/markdown_link_test.cc",
    );
    assert!(header.contains("MarkdownLink"), "{header}");
}
