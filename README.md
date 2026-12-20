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

How to build it, what each part does, and what is not verified yet:
[docs/MACOS.md](docs/MACOS.md). Licences and credits: [NOTICE](NOTICE).
`docs/README.md` is Trivalent's own README.
