# Vanadium patches for the macOS build only

Patches from [GrapheneOS/Vanadium](https://github.com/GrapheneOS/Vanadium)
that Trivalent does not carry in `patches/third_party/vanadium`. Only
`tantalum-build` applies them, after every Trivalent patch; the Linux RPM
build never sees this directory.

The files are copied unchanged, author and subject included, from Vanadium
commit 112d89e35f651ac4d3b46d59cca592cb63f26e75 (2026-12-17). Like the rest
of Vanadium they are copyright GrapheneOS and GPL-2.0-only, with the
exceptions in Vanadium's licence notes. The licence files sit beside the other
Vanadium patches, as byte-for-byte copies of Vanadium's:

- `../../third_party/vanadium/LICENSE`: the copyright line and terms
- `../../third_party/vanadium/LICENSE.GPL-2.0`
- `../../third_party/vanadium/LICENSE.Apache-2.0-note`
- `../../third_party/vanadium/LICENSE.FTL-note`
- `../../third_party/vanadium/LICENSE.WebView-note`

| Patch                                                             | What it stops                                                                                   |
| ----------------------------------------------------------------- | ----------------------------------------------------------------------------------------------- |
| `0121-disable-network-time-tracker-by-default.patch`              | Network time queries to Google's time service, which desktop Chromium sends to check the clock. |
| `0169-Add-missing-null-check-for-password-manager-autofill.patch` | A renderer crash: password autofill calls the autofill agent without checking it exists.        |
| `0303-Disable-Aim3pEntrypoint-by-default.patch`                   | The AI Mode entry point offered next to third-party search engines in the omnibox.              |
| `0305-Return-empty-string-for-device-form-factor-in-compon.patch` | The device form factor sent with every component-update check.                                  |

`args.gn` is Vanadium's build arguments file from the same commit. The
build does not read it; `crates/macos/src/gn.rs` has a test that fails
unless every argument in it is set for macOS or skipped with a reason.
`tantalum-build vanadium --write` refreshes it together with the patches
and the commit above.

If Trivalent later imports one of these into `third_party/vanadium`, delete
the copy here: `real_patches.rs` fails while both exist.
