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
  code, and new browser pieces (such as the mouse-gesture reader) in safe
  Rust behind a single cxx bridge.

## Try it

Tantalum is an early test build. It runs on Macs with Apple silicon and
macOS 13 or later.

1. Download the `.dmg` from the latest
   [release](https://github.com/cameronaaron/Tantalum/releases/latest), open
   it, and drag Tantalum to Applications.
2. Open Tantalum. macOS will refuse the first time (see below). Click
   **Done**, open System Settings > Privacy & Security, scroll down to the
   message about Tantalum and click **Open Anyway**, then confirm with your
   password or Touch ID. You only do this once: updates install without it.
3. To bring your bookmarks and tabs along, use Settings > Tantalum >
   Move in from another browser.

### Why macOS warns about it

Apps from outside the App Store normally carry two things from Apple: a
Developer ID signature, which says which paid Apple developer account
made the app, and notarization, which means Apple scanned that copy for
known malware. Tantalum has neither yet, because both need a paid Apple
Developer membership. So the first time you open it, macOS says it can't
verify that Tantalum is free of malware and offers only **Done** or **Move
to Trash**. That message means Apple hasn't checked this app; it is not a
sign that anything harmful was found.

What you can check instead:

- The source is all here. Each release has a signed tag at the commit it
  was built from, and `Tantalum.app/Contents/Resources/Licenses/SOURCE.txt`
  names that commit too.
- Each release's files are listed with their SHA-512 in `SHA512SUMS`, which
  is signed twice, with ML-DSA-87 and SLH-DSA-SHAKE-256s. A GitHub workflow
  re-checks every published release.
- You can build Tantalum yourself from this repository instead.

If you would rather not use Open Anyway, this Terminal command clears the
download flag on the copy in Applications, which has the same effect:

```sh
xattr -dr com.apple.quarantine /Applications/Tantalum.app
```

Once Tantalum has a Developer ID and notarization, these steps go away.

### Updates and checking a download

Versions follow Vanadium's: Chromium's version plus a Tantalum revision, so
`159.0.8154.112.1` is the second Tantalum release on Chromium
159.0.8154.112. Tantalum updates itself from this repository's releases. It
installs a build only when both of its post-quantum signatures check out
and the app inside matches the signed manifest; see
[Updates](docs/MACOS.md#updates).

To check a download yourself, put the release's files in one folder. Check
the files against the list:

```sh
shasum -a 512 -c SHA512SUMS
```

Then check the list's two signatures with OpenSSL 3.5 or later
(`brew install openssl@3`; macOS's own `openssl` is too old), using the
keys in [macos/update-keys](macos/update-keys):

```sh
openssl=$(brew --prefix openssl@3)/bin/openssl
keys=path/to/Tantalum/macos/update-keys
while read -r scheme signature; do
  echo "$signature" | base64 -d > "$scheme.sig"
  "$openssl" pkeyutl -verify -rawin -pubin -inkey "$keys/$scheme.pem" \
    -in SHA512SUMS -sigfile "$scheme.sig" \
    -pkeyopt context-string:tantalum-release-checksums-v1
done < SHA512SUMS.sig
```

Both lines must say `Signature Verified Successfully`. From a clone,
`cargo run -p tantalum-build -- release verify <folder>` runs every check
the app runs. Build 1 predates `SHA512SUMS`; its `manifest.json` is signed
the same way, under the context `tantalum-update-manifest-v1`.

Bugs and ideas: [issues](https://github.com/cameronaaron/Tantalum/issues).

## More

How to build it, what each part does, and what is not verified yet:
[docs/MACOS.md](docs/MACOS.md). Licences and credits: [NOTICE](NOTICE).
`docs/README.md` is Trivalent's own README.
