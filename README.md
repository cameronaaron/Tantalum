# Tantalum

Tantalum is a hardened Chromium-based browser for macOS. It is a modified
version of [Trivalent](https://github.com/secureblue/Trivalent), secureblue's
hardened Chromium for Linux, which carries patches from GrapheneOS's
[Vanadium](https://github.com/GrapheneOS/Vanadium). It is not endorsed by
either project.

What it adds on macOS:

- the Trivalent and Vanadium patch series, applied with exact context, plus
  macOS patches of its own (`patches/macos/`);
- Chromium built with stronger compiler protections, the hardened runtime and
  per-process entitlements, and Apple's Enhanced Security where the hardware
  has it;
- no AI features, telemetry or Google services that run without an account;
  security updates (CRLSet, certificate data) only, over HTTPS, through
  GrapheneOS's Vanadium proxies; DuckDuckGo as the default search engine;
- 71 bundled ad, tracker and annoyance filter lists, each switchable in
  Tantalum Control;
- build, packaging and settings tools written in Rust that forbid `unsafe`
  code.

## Try it

Tantalum is an early test build. It runs on Macs with Apple silicon and
macOS 13 or later.

1. Download the `.dmg` from the latest
   [release](https://github.com/cameronaaron/Tantalum/releases/latest), open
   it, and drag Tantalum to Applications.
2. The app is not notarized by Apple yet, so macOS blocks it the first time.
   Try to open it once, then go to System Settings > Privacy & Security and
   click **Open Anyway** next to the Tantalum message.
3. To bring your bookmarks and tabs along, use Settings > Tantalum >
   Move in from another browser.

Tantalum updates itself from this repository's releases. It installs a
build only when both of its post-quantum signatures check out and the app
inside matches the signed manifest; see [Updates](docs/MACOS.md#updates).
To check a download yourself before opening it, put the release's `.dmg`,
`manifest.json` and `manifest.json.sig` in one folder and run
`cargo run -p tantalum-build -- release verify <folder>` from a clone of
this repository.

Bugs and ideas: [issues](https://github.com/cameronaaron/Tantalum/issues).

## More

How to build it, what each part does, and what is not verified yet:
[docs/MACOS.md](docs/MACOS.md). Licences and credits: [NOTICE](NOTICE).
`docs/README.md` is Trivalent's own README.
