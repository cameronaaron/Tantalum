//! macOS-specific build knowledge for Trivalent.
//!
//! * [`gn`]: `args.gn`, from the RPM spec's GN defines.
//! * [`entitlements`]: hardened-runtime entitlements for each executable.
//! * [`bundle`]: launcher installation, `Info.plist` fixes and code signing.
//! * [`toolchain`]: a stand-in for Xcode built from the Command Line Tools.
#![forbid(unsafe_code)]

pub mod bundle;
pub mod entitlements;
pub mod gn;
pub mod toolchain;

/// The bundle ID, shared with the branding step that writes it into the source.
pub use tantalum_branding::macos::BUNDLE_ID;
