# Vanadium Patches

Patches sourced from Vanadium, usually for hardening and security improvements. To compare them with Vanadium, run `tantalum-build vanadium` from the repository root (`cargo run -p tantalum-build -- vanadium`); add `--write` to pull the updates. It uses Vanadium's release tag for the Chromium version the series targets (`macos/chromium-version.txt`) by default; `--rev main` uses Vanadium's latest work instead. See `docs/MACOS.md`, "Keeping up with Vanadium".

A file named `modified-…` is a Vanadium patch that Trivalent changed: what it adds or removes differs from Vanadium's. Those changed for the macOS port also say in their message what changed and when, as GPL-2.0 section 2(a) asks. The sync leaves these files alone. A patch only re-fitted to a newer Chromium (context, positions, index lines) keeps its name.
