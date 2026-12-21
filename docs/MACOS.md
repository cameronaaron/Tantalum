# Tantalum: Trivalent on macOS

Tantalum is the macOS port of Trivalent, secureblue's hardened Chromium for
Linux, under its own name. It is a modified version of Trivalent (see
`NOTICE`): the app is called Tantalum, with its own bundle ID
(`io.github.cameronaaron.Tantalum`), Keychain item, profile directory and
icon, so it is not mistaken for Trivalent or Chromium; Trivalent's patches,
their directory names and the Linux RPM build keep Trivalent's names, so
Trivalent's own changes keep merging. All of the names live in
`crates/patchset/src/product.rs`, and `package` refuses an app in which a
name or bundle ID is still Chromium's or Trivalent's.

Trivalent is a series of patches on Chromium. The browser stays Chromium,
patched the same way as on Linux. What changes on macOS is everything around
the patches: fetching the source, applying the series, branding, GN arguments,
signing, packaging, the launcher and its configuration. On Linux those are an
RPM spec, a shell launcher and SELinux policy. On macOS they are Rust crates in
this repository, and every one of them forbids `unsafe` code.

## The crates

| Crate               | Replaces on Linux                              | Does                                                                                                                                                                                                                                                 |
| ------------------- | ---------------------------------------------- | ---------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `tantalum-patchset` | the spec's `%autopatch` ordering               | Finds the series in the order the Linux build applies it (then the two macOS-only groups), parses every patch strictly, applies it (refusing ambiguous hunks), reads `macos/patches.toml`, and derives the feature catalog in `macos/features.toml`. |
| `tantalum-build`    | `trivalent.spec`, `copr_script.sh`             | The pipeline: `doctor`, `fetch`, `patch`, `brand`, `gn`, `compile`, `package`, `catalog`, plus `preview`, `rebase`, `refresh`, `vanadium`, `mac-features` and `components` for following Chromium and Vanadium.                                      |
| `tantalum-branding` | the spec's `%prep` `sed` rules and logo copies | String rebranding (same rules, same exclusions), the macOS bundle ID and Keychain names, the `.icns` icon.                                                                                                                                           |
| `tantalum-macos`    | the spec's `gn gen` arguments, `.desktop` file | GN arguments for macOS, per-helper entitlements, `Info.plist` edits, signing order and `codesign` arguments.                                                                                                                                         |
| `tantalum-launcher` | `trivalent.sh`, `trivalent.conf`               | The `Trivalent` executable inside the app: filters switches, cleans the environment, merges features, then runs the real browser binary.                                                                                                             |
| `tantalum-control`  | (new)                                          | A GPUI app for the per-user settings the launcher honours, the hardened baseline, and the port's status.                                                                                                                                             |

## Building

Building Chromium on macOS needs Apple's macOS SDK and a few of Apple's
developer tools, and a lot of disk. The Command Line Tools
(`xcode-select --install`) are enough; full Xcode is optional (see "Without
Xcode" below). `tantalum-build` asks for 150 GiB free in
the work directory. That figure is an estimate (Chromium's own guide says
"over 100 GB" for a checkout and a build); it has not been measured for this
configuration yet.

```sh
cargo build --release -p tantalum-build -p tantalum-launcher
B=target/release/tantalum-build

$B doctor                 # developer tools and SDK, free disk, git, python3, depot_tools
$B fetch                  # depot_tools + gclient checkout of the tag the series targets
$B patch                  # apply the series; resumable after a failure
$B brand                  # strings, bundle ID, Keychain names, icons
$B gn                     # write out/Trivalent/args.gn and run gn gen
$B compile                # autoninja -C out/Trivalent chrome ruleset_converter
$B filters                # download the filter lists, compile the blocking rules
$B package                # copy, install launcher and rules, sign, verify, run --version, make a .dmg
```

Everything goes under `work/` in the repository (ignored by git):
`work/depot_tools`, `work/chromium/src`, `work/dist/Tantalum.app` and
`work/dist/Tantalum.dmg`.

Useful options:

- `fetch` checks out, by default (`--version series`), the Chromium version
  the patch series targets, recorded in `macos/chromium-version.txt`.
  `refresh`, `preview --from` and `vanadium` default to it too, so a branch
  whose series moved ahead is checked against its own version.
  `--version trivalent` takes the version of the newest
  `trivalent-chromium-clean-source` build in Trivalent's COPR, which the
  Linux build uses. `--version mac-stable` takes the newest macOS stable
  release instead, which can be ahead: on 2026-12-18 it was 160.0.8195.45
  while Trivalent was on 159.0.8154.112. `--version mac-beta` takes the
  newest beta. `--version 159.0.8154.112` pins one. To build stable or beta
  with patches that were written for an older version, see the next section.
- `fetch` and `compile` stop if free space in the work directory falls below
  20 GiB (`--min-free-gib`), and can be run again to continue.
- `patch` only adds patches at the end of the series to a patched tree. When
  a patch is added or changed anywhere else, it refuses; `patch --reapply`
  then undoes the recorded series from the images `patch` saved, applies the
  current one, runs `brand`, and gives every file whose bytes came out the
  same its old mtime back, so the next `compile` rebuilds only what changed.
  `patch --reset` only undoes.
- `compile --keep-going` builds past failures, so one run lists every
  independent compile error.
- `gn --experimental-cfi` turns on Clang CFI. Upstream supports CFI only on
  Linux x64 and ChromeOS, so on macOS this is an experiment.
- `gn --no-proprietary-codecs` and `gn --debug-symbols`.
- `gn --toolchain auto|xcode|command-line-tools` picks Apple's tools. `auto`,
  the default, uses Xcode when `xcode-select -p` points at an Xcode app and
  the Command Line Tools otherwise.
- `package --identity "Developer ID Application: …"` signs with a real
  identity; the default `-` signs ad hoc.
- `package --renderer-jit forbid` removes `allow-jit` from the renderer
  helper too (see the section on JIT below).
- `package --memory-tagging off|soft|enforce` (default `soft`) and
  `package --mach-ipc-restrictions` choose Apple's Enhanced Security options
  (see "Enhanced Security" below).
- `package --dist DIR` writes `Tantalum.app` (and the `.dmg`) into `DIR`
  instead of `work/dist`. `package` refuses to write over an app that is
  running, since that would replace its files under it; while someone uses
  `work/dist/Tantalum.app`, package a test build elsewhere
  (`--dist work/test-build`) and make the test copy from it
  (`sh macos/tests/test_copy.sh work/test-build/Tantalum.app`).
- `compile` records the commit it built, whether the patches, crates or build
  files had uncommitted changes, and the Chromium version, in
  `work/built-from.txt`. `package` names that commit as the app's source (see
  "Licences" below). It refuses if:
  - the browser was compiled with uncommitted changes;
  - those files changed after compiling;
  - no remote branch contains the commit.

  `--source-url` names a repository that holds the commit when git cannot
  see one. `--allow-dirty` packages anyway for local use, and the app then
  says why it must not be distributed.

### Without Xcode

Chromium's macOS build downloads its own clang and lld. From Apple it needs
the macOS SDK and ten tools (`libtool`, `mig` with `migcom`, `gperf`, `nm`,
`otool`, `strip`, `size`, `dsymutil`, `lipo`, `install_name_tool`), and the
Command Line Tools have all of them. `ibtool`, `actool` and the Metal
compiler, which only Xcode has, are used by iOS targets only. Xcode is
otherwise needed only for two checks: `sdk_info.py` runs
`xcodebuild -version`, and `find_sdk.py` expects Xcode's folder layout.

With `use_system_xcode = false`, Chromium reads a self-contained Xcode at
`src/build/mac_files/xcode_binaries` instead (Google's own bots download one
there). `tantalum-build gn` builds that folder out of links into the
Command Line Tools: a `version.plist` taken from the SDK, the SDK under the
name `mac_sdk.gni` looks for, and the tools folder. It then sets
`use_system_xcode = false`, `mac_sdk_official_version` and
`mac_sdk_official_build_version` to the Command Line Tools' SDK (27.3,
26C57 on this Mac), and `use_clang_modules = false`, because Chromium's
prebuilt module maps are made for its own pinned SDK. A marker file means
`gn` only ever replaces a folder it made.

Checked on macOS 27.4 with Command Line Tools 27.3: Chromium 159's
`sdk_info.py` reads the folder as Xcode 27.3, and Chromium's own clang 24 and
lld compiled, linked and ran an AppKit program through it.
`crates/macos/tests/command_line_tools.rs` repeats that with the system
compiler on every test run. `xcrun` does not accept the folder as a
developer directory, but only Chromium's iOS wrapper calls it that way.
Whether a full `gn gen` and compile succeed is not known until the source
download is complete.

### Applying the series

The Linux build applies the patches with GNU `patch` and fuzz 2.
`tantalum-build patch` applies them in Rust (`crates/patchset/src/apply.rs`),
with the same search, exact context by default, and three differences:

- A hunk whose text, after any fuzz, occurs in more than one place after the
  previous hunk is refused. `patch` takes the occurrence nearest the line
  the header names and says nothing.
- Every hunk that needed fuzz is listed, with its file, line and offset.
  BSD `patch` only says so with `--verbose`.
- A patch that fails in any file writes nothing. `patch` writes the files
  that applied and leaves `.rej` files for the rest.

Paths that are absolute or contain `..` are refused before anything is read.
`--max-fuzz 2` allows the Linux build's fuzz, and lists every hunk that used
it.

When Trivalent changes a patch, or the Linux version moves, some hunks may
only fit with fuzz. `tantalum-build refresh` finds them on the files the
series touches (fetched like `preview` does, no checkout needed), and with
`--write` rewrites just those hunks: the stale context lines are replaced
by the file's own and the `@@` line numbers corrected. Everything else in
the patch file stays byte for byte, and it checks afterwards that the
series applies with no fuzz.

Measured on 2026-12-18, on the real files of Chromium 159.0.8154.112 that the
series touches: the Rust applier and `/usr/bin/patch -F 2` give the same
bytes for every one of the 528 hunks. 371 hunks match exactly where their
header says, 136 match exactly at an offset (up to 505 lines), and 21 hunks
in 14 patches need fuzz, all because upstream changed a line of their
context. Every one of the 21 matched in only one place, so none was placed
by guesswork, and each was read in the patched file: every one changes the
feature, pref, list or function its patch is about. The series that `preview` writes for 160 and 161 is generated
from the images, and it applies with no fuzz and no offset (526 and 522
hunks).

`refresh --write` then rewrote those 21 hunks in the 14 patches (52 lines
changed in all). The patched tree is byte for byte the one fuzz gave, and
`/usr/bin/patch -F 0` now applies all 126 patches too, so the Linux build
gets the same result without relying on fuzz.

Progress is recorded in `src/.trivalent-applied`: one line per applied patch,
holding its SHA-256 and path. A rerun continues after the last recorded patch.
If the series changed under an applied prefix, the run stops instead.

`crates/build/tests/bsd_patch.rs` applies all 126 patches of the macOS series
to synthetic files built from each patch's own context, once with the Rust
applier at fuzz 0 and once with `/usr/bin/patch`. A patch that only GNU
`patch` accepts fails in `cargo test` instead of during a Chromium build, and
so does a moved series that plain `patch` cannot apply.

## Following new Chromium releases (stable and beta)

The patches are maintained against the version the Linux build uses. macOS
stable and beta run ahead of it (on 2026-12-18: Trivalent 159.0.8154.112,
macOS stable 160.0.8195.45). To build those, the series is moved forward the
way Vanadium, GrapheneOS's Chromium, moves its patches to each release.
Vanadium keeps the patches as git commits and rebases them onto every new
tag. Each patch is replayed as a three-way merge, so it survives upstream
edits nearby, and only real conflicts need a person.

Trivalent's patches also touch files in dependencies that gclient checks out
as separate repositories (`v8`, `third_party/search_engines_data`), so
`tantalum-build` does the three-way merge per file rather than with
`git rebase`:

- `patch` records, for every patch, each touched file just before and just
  after it (`work/snapshots/<version>`, a few MB).
- For patch _i_ and file _f_ on the new version, the base is _f_ before patch
  _i_, theirs is _f_ after patch _i_, and ours is _f_ on the new version with
  patches before _i_ already moved. `git merge-file` merges them.
- The change from ours to the result is patch _i_ of the moved series. It
  keeps the original's path and description. A patch whose change upstream
  already contains comes out empty and is dropped.

### See it first: `preview`

```sh
$B preview --to mac-stable     # or --to mac-beta, or --to 161.0.1234.5
```

`preview` needs no checkout. It fetches only the files the series touches,
at both versions, from Chromium's gitiles server: 220 files, about 20 MB per
version, cached in `work/gitiles/<version>`. It applies the series to the
base version's files with the real `patch`, then moves it. It does not stop at
conflicts: it settles each one in the patch's favour so later patches can
still be judged, and lists every patch that needs a person. The moved series
is in `work/preview/<from>-to-<to>/patches`. A conflicted patch there is a
starting point to check, not a result.

On 2026-12-18, moving the series from 159.0.8154.112 to macOS stable
160.0.8195.45 went like this. All 126 patches applied to 159's own files, with
the Rust applier and with macOS's BSD `patch` alike. On 160, 36 applied unchanged, 75 merged around upstream
edits, one was dropped because upstream made the same change
(`enable-rust-cbor-by-default.patch`), and 14 conflicted. The conflicts checked were real overlaps; for
example, upstream deleted the lines next to which
`add-feature-to-disable-pdf-javascript.patch` inserts its declaration. Moving to
the macOS beta, 161.0.8219.4, two major versions ahead: 21 unchanged, 85
merged and 20 conflicted: all 14 of stable's plus five more, in the
variations header, Lens and screen-AI features, a settings pref list and a
settings page, and `enable-rust-cbor-by-default.patch`. Two of the 20 need
no work: `linux-gpu-sandbox-seccomp-adjustments.patch` changes only Linux
code and has since been left out of the macOS series with
`linux-gpu-sandbox.patch`, which does not compile for macOS (see
`macos/patches.toml`), and the CBOR patch is already upstream there (the rebase sees a
conflict only because upstream also rewrote the lines around it), so it is
dropped.

### Then do it: `rebase`

```sh
$B fetch && $B patch                  # the Linux version, recording images
$B rebase --to mac-beta               # restore, sync to the beta, move the series
#   ...stops at a conflict, with markers in the files it lists...
$B rebase --continue                  # after editing those files
$B brand && $B gn && $B compile && $B package
```

`rebase` puts the touched files back to their unpatched content, moves the
checkout with `gclient sync --reset` (which also discards `brand`'s edits), and
replays the series. At a conflict it stops the way `git rebase` does, leaving
conflict markers in the files it names. `--continue` takes what you left in
those files as that patch's result. `--abort` puts them back to the new
version's own content. It records images on the new version too, so the
next `rebase --to` can start from there (159 → 160 → 161 beta → …). The
moved series is written to `work/rebase/<version>/patches`, ready to review
or to propose upstream. To adopt it, copy it into `patches/` and set
`macos/chromium-version.txt` to the new version in the same commit.
`vanadium --write` refuses any revision but Vanadium's release for that
version (`--any-version` overrides): Vanadium tags only the versions it
ships, so on a series moved past them a write would put each hand-moved
Vanadium patch back to its text for an older Chromium.

The rebase is tested end to end in `crates/build/tests/rebase.rs` on a
miniature tree. Applying the moved series with plain `patch` to a fresh copy
of the new version must give exactly the rebased tree.

## What changes on macOS

`macos/patches.toml` lists every patch whose effect on macOS differs from its
effect on Linux. A patch not listed there is applied unchanged. 126 of the 128
patches are applied: 121 of the Linux build's 123, plus three Vanadium patches
only the macOS build carries (see "How close to Vanadium" below) and two of
the port's own (see "Rust parsers" below). The tests check the file against `patches/`: every listed
path must exist, and every patch that touches only Linux sources must be
listed.

| Linux mechanism                                                           | macOS equivalent                                                                                                                  |
| ------------------------------------------------------------------------- | --------------------------------------------------------------------------------------------------------------------------------- |
| seccomp-bpf restriction of dynamic code (Vanadium 0233 and its follow-up) | Hardened runtime entitlements per helper: no `allow-jit` for the GPU helper; the renderer keeps it unless `--renderer-jit forbid` |
| GPU seccomp policy patches                                                | Chromium's own Seatbelt profile for the GPU process                                                                               |
| `~/.config/trivalent` profile dir                                         | `CrProductDirName=Trivalent` in `Info.plist`, so the profile is `~/Library/Application Support/Tantalum`                          |
| `/etc/trivalent` policies                                                 | Managed preferences for the bundle ID `io.github.cameronaaron.Tantalum`                                                           |
| `trivalent.sh` + `/etc/trivalent/trivalent.conf`                          | `tantalum-launcher` + `/Library/Application Support/Tantalum/tantalum.toml`                                                       |
| SELinux policy                                                            | Hardened runtime, Seatbelt sandbox, code signing                                                                                  |
| RPM GPG signature                                                         | `codesign` with a Developer ID, then notarization (not automated yet)                                                             |
| `.desktop` file                                                           | `Info.plist`                                                                                                                      |

### Features upstream turns on only for macOS

Trivalent's patches were written for Linux, so a feature upstream enables on
macOS but not on Linux was never in their way. `tantalum-build mac-features`
finds them in the checkout. It evaluates the `#if` chain inside every
`BASE_FEATURE(...)` definition once with macOS's platform flags and once with
Linux's. Then it fails unless each feature it finds is reviewed in
`macos/mac-only-features.toml`, and unless every one marked `off` is turned
off by a macOS patch. Run it after every move to a new Chromium version.

On 159 (2026-12-18) it read 292 conditional definitions across Chromium's
sources, without tests and without `third_party` apart from Blink, and found
34:

- **Off, by `disable-gemini-in-chrome-by-default.patch`:** `Glic` (Gemini in
  Chrome), `GlicWarming` (loads it in the background before use) and
  `SkillsEnabled` (Gemini skills). Trivalent's default Gemini policy setting
  already kept Glic off; the patch also takes it out of the default build,
  the state upstream ships on Linux. It also turns off `ApiGlicPrivate`,
  which upstream enables everywhere: it loaded Gemini's component extension,
  whose service worker ran in every profile. A fresh profile now loads only
  the PDF viewer.
- **Kept, because they add protection:** `AudioServiceSandbox`, Device Bound
  Session Credentials and the Google-account token and cookie binding (keys
  in the Secure Enclave), and the key service behind them.
- **Kept, the other 25:** interface, graphics, allocator and scheduler tuning,
  Keychain housekeeping, local-only metrics, `SecurePaymentConfirmation` (a web
  API that acts only when a site asks and the user confirms), and features
  that do nothing while Glic or Google sign-in is off. The file gives the
  reason for each.

Limits:

- Only platform flags differ between the two evaluations. Other build flags
  count as on for both, and `defined(...)` as undefined unless it names an
  arm64 CPU property.
- A feature defined inside a macOS-only block, or turned on by a server-side
  field trial, is not seen. Trivalent turns field trials off.
- A test checks the checked-in list without a checkout. The scan itself needs
  one, so CI does not run it.

The first version of this sweep, a substring match in a throwaway script,
reported four features that are actually off on macOS. It also missed 11
written with `);` at the end of each `#if` branch. The command's tests cover
both forms.

### JIT and the hardened runtime

On Linux, Vanadium's seccomp patches stop sandboxed processes from creating
executable memory. macOS has no seccomp. The hardened runtime does the same
job: a process signed with `--options runtime` cannot map writable and
executable memory, and cannot use `MAP_JIT`, unless it carries
`com.apple.security.cs.allow-jit`.

Upstream Chromium gives `allow-jit` to the renderer and GPU helpers.
`tantalum-build package` signs them like this:

| Executable                  | JIT and device entitlements                                                                                            |
| --------------------------- | ---------------------------------------------------------------------------------------------------------------------- |
| Browser (main app)          | Upstream's device and personal-information list, no JIT                                                                |
| Renderer                    | `allow-jit` by default (Trivalent's per-site JIT toggle needs V8 to be able to JIT); none with `--renderer-jit forbid` |
| GPU                         | none (Trivalent builds without SwiftShader, the GPU process's only JIT user)                                           |
| Other helpers, crashpad     | none                                                                                                                   |
| Libraries and the framework | no entitlements at all (entitlements apply only to executables)                                                        |

Every executable also gets the Enhanced Security keys described next.

No executable ever gets `allow-unsigned-executable-memory`,
`disable-executable-page-protection`, `allow-dyld-environment-variables`,
`get-task-allow`, `hardened-process.no-guard-objects`, or any
`com.apple.developer.` key. `disable-library-validation` is refused too,
except on an ad hoc signature (`--identity -`, local use only): library
validation compares Team IDs and an ad hoc signature has none, so under the
hardened runtime macOS refuses to load Chromium's own libraries (the first
159 package stopped in dyld on `libaperitif.dylib`). Ad hoc executables
therefore carry it, with a warning; a Developer ID signature has a Team ID
and keeps library validation. After signing, `package` reads back each
binary's entitlements with `codesign` and fails if they differ from its
profile in any key, type or value; whether the key is allowed follows the
signature as signed, not the command line.

### Enhanced Security

macOS 26 added Enhanced Security entitlements, the nearest macOS has to
Vanadium's hardened allocator and memory tagging (Vanadium 0129 enables MTE
in every process). The key names and value types below are Apple's
documented ones. Apple's own binaries on macOS 27.4 use the same spellings,
with one difference: they write the Mach restrictions key as
`platform-restrictions` with an integer, where the documentation gives
`platform-restrictions-string` with a string. This port follows the
documentation.

| Key (`com.apple.security.hardened-process` …)                  | Who gets it                                              | Effect                                                                               |
| -------------------------------------------------------------- | -------------------------------------------------------- | ------------------------------------------------------------------------------------ |
| (the key itself) and `.enhanced-security-version-string = "2"` | every executable                                         | Turns Enhanced Security on; version 2 adds guard objects over freed memory           |
| `.dyld-ro`                                                     | every executable                                         | The dynamic loader's own state is read-only                                          |
| `.checked-allocations`                                         | every executable                                         | Hardware memory tagging (Apple M5 and later; no effect on earlier chips)             |
| `.checked-allocations.soft-mode`                               | every executable, with `--memory-tagging soft` (default) | A tag mismatch writes a simulated crash report instead of killing the process        |
| `.checked-allocations.no-tagged-receive`                       | renderer, GPU                                            | Refuses tagged memory from other processes, as WebKit's content and GPU processes do |
| `.platform-restrictions-string = "2"`                          | only with `--mach-ipc-restrictions`                      | Mach IPC and dynamic-loader restrictions                                             |

Why these defaults:

- **Soft-mode tagging.** Safari ships with tagging in soft mode. Tagging can
  only be tried on M5 hardware, and this port has not run there, so
  `enforce` is a choice to make after soft mode has run clean.
- **Tagging covers less than on Vanadium.** Chromium routes `malloc` into
  PartitionAlloc, and PartitionAlloc's own memory tagging is built only for
  Linux and Android (`has_memory_tagging` in `partition_alloc.gni` at 159).
  On macOS, tagging therefore covers only memory that still comes from the
  system allocator.
- **Mach IPC restrictions stay off: today they kill every helper.**
  Measured on 2026-12-21 with build 3 packaged `--mach-ipc-restrictions`:
  the browser starts, but the kernel kills each child the moment it runs
  (signal 9, `EXC_GUARD` on a Mach port), so no page ever loads. The same
  build without the key starts clean. The kernel log names two causes:
  - flavor `0x20`, moving an immovable port: every child sends its own task
    port to the browser (`GetTaskPort` in `content/child/child_thread_impl.cc`),
    which the browser uses for memory figures and process priority. Under
    the restrictions a task port cannot leave its process;
  - flavor `0x6`, exception behaviour: the crash handler registers with
    `EXCEPTION_STATE_IDENTITY` (`crashpad_client_mac.cc`), which the
    restrictions forbid; they accept only identity-protected or state-only
    handlers.
- **No `com.apple.developer.hardened-process`.** Measured on this Mac:
  next to `com.apple.security.hardened-process`, it gets an ad hoc signed
  process refused at launch, ten times out of ten, because it needs a
  provisioning profile.

`crates/build/tests/codesign.rs` signs a miniature bundle under several
policies and launches every signed executable, so a key the kernel refuses
fails the test. A control in the same file signs a copy with the developer
key and checks that the launch is refused, so the test can tell.

### Plan: turning Mach IPC restrictions on

To do, in this order, before the key becomes the default:

1. **No task ports leave a child.** Behind a feature, children stop
   answering `GetTaskPort`. The browser reads each child's memory figures by
   process ID with `proc_pid_rusage`, which needs no task port, and asks the
   child over Mojo to set its own priority instead of setting it from
   outside.
2. **An exception handler the restrictions accept.** Register crashpad with
   `EXCEPTION_IDENTITY_PROTECTED`, or start it without per-process
   handlers when the restrictions are on; Tantalum uploads no crash
   reports, so local reports are all that is lost.
3. **The new logic in the in-browser Rust crate.** The system calls stay in
   C++ behind the cxx bridge, as the crate's rules require, but the code that
   reads what comes back (the `rusage` figures, the priority requests a child
   sends, the process IDs it reports) is written in safe Rust in
   `chrome/browser/tantalum_rust`, with its tests in `in_browser_rust.rs`.
4. **Measure, then flip the default.** Package with
   `--mach-ipc-restrictions`, run every check in `macos/tests`, and watch the
   kernel log for `EXC_GUARD`. Only a clean run makes it the default.

## How close to Vanadium

Vanadium is GrapheneOS's hardened Chromium for Android. Of its 313 patches
at its 159.0.8154.112.0 release (commit 112d89e, 2026-12-17), 50 are carried
as copies and one as a modified copy; of the 262 left, 152 change only
Android code and 110 do not. Four that
change desktop behaviour were missing from Trivalent, so the macOS build
carries them in `patches/macos/vanadium`. That group is applied after
Trivalent's patches, and the Linux build never sees it:

- 0121: no network time queries to Google's time service.
- 0169: a null check that stops a renderer crash in password autofill.
- 0303: no AI Mode entry point for third-party search engines.
- 0305: no device form factor in component-update checks.

The 110 were reviewed on 2026-12-18 for anything that matters on a desktop.
Most are Vanadium's own build plumbing, rebranding, Android settings screens
or its config app. The rest:

| Vanadium patch                                   | On macOS                                                                                                                                                       |
| ------------------------------------------------ | -------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| 0010 strong stack protector, 0011 `-fwrapv`      | Same effect, reimplemented: Vanadium's 0010 edits a branch macOS never takes and 0011 a file only Vanadium has (`use-stack-protector-strong`, `enable-fwrapv`) |
| 0123 Glic off                                    | Vanadium only turns it off on Android. Upstream turns it on for macOS, so `disable-gemini-in-chrome-by-default` turns it off (see below)                       |
| 0091 translate, 0109 WebRTC IP, 0126 HTTPS-only  | Trivalent sets the same defaults (`set-browser-defaults.patch`)                                                                                                |
| 0107 local new tab page                          | Trivalent's own new tab page (`force-third-party-ntp.patch`)                                                                                                   |
| 0072 seed-based field trials                     | Trivalent turns variations off (`disable-variations.patch`)                                                                                                    |
| 0085 ask before protected media                  | Trivalent blocks it, which is stricter (`modified-block-playing-protected-media-by-default.patch`)                                                             |
| 0210 WebAssembly when JIT is off                 | Trivalent's `adjust-jit-controls.patch` passes `--wasm_jitless` too                                                                                            |
| 0246 password leak detection                     | Trivalent's `disable-password-manager-prompt-by-default.patch` and Vanadium 0247                                                                               |
| 0175 cross-origin referrer setting               | Not carried: the network plumbing has no desktop settings screen to use it                                                                                     |
| 0214, 0215, 0217 connectivity checks             | Not carried: they read GrapheneOS's Android connectivity-check setting                                                                                         |
| 0077, 0103, 0297                                 | Not carried: the code they change only runs on Android                                                                                                         |
| 0237 Safety Hub, 0278 search engine choice, 0292 | Not carried: temporary Android workarounds or UI choices, not hardening                                                                                        |

`real_patches.rs` fails if Trivalent later imports one of them into
`third_party/vanadium`, so the macOS build never applies one twice.

Build arguments: a copy of Vanadium's `args.gn` is kept in
`patches/macos/vanadium`, and a test fails unless each argument in it is
either set by `gn.rs` or listed in `VANADIUM_SKIPPED` with a reason. The one added from it is `v8_drumbrake_bounds_checks = true`, bounds
checks in the WebAssembly interpreter that runs when JIT is off for a site.

### Keeping up with Vanadium: `vanadium`

```sh
$B vanadium              # compare with Vanadium's tag for Trivalent's Chromium
$B vanadium --rev main   # or Vanadium's tip, which may target a newer Chromium
$B vanadium --write      # apply the updates and removals it listed
```

It fetches one Vanadium revision, shallowly, into `work/vanadium`. By
default that is Vanadium's release tag for the Chromium version the Linux
build uses (`159.0.8154.112.0` now), because Vanadium's tip is often already
rebased onto a newer Chromium. It then compares both directories of Vanadium
patches with it. It replaces `update-vanadium-patches.sh`, which refreshed
`third_party/vanadium` from Vanadium's tip, and matches patches the same
way: by name without the number, leaving `modified-*` patches alone, and
removing a patch Vanadium dropped. On top of what the script did, it:

- covers `macos/vanadium` and its `args.gn`;
- keeps Vanadium's licence files (`LICENSE`, `LICENSE.GPL-2.0` and the
  notes) in `third_party/vanadium` byte-for-byte identical to Vanadium's;
- says whether a changed patch makes different changes, or only moved
  (index hashes and hunk line numbers);
- lists the Vanadium patches neither directory carries, those that only
  change Android code apart from the rest;
- with `--write`, renames renumbered paths in `macos/patches.toml` and
  records the Vanadium commit in `macos/vanadium/README.md`;
- writes nothing without `--write`.

Afterwards `tantalum-build catalog` and `cargo test` check the result: the
`args.gn` test, the manifest test and the catalog test fail on anything the
sync changed that the port has not caught up with.

On 2026-12-18 against Vanadium's `159.0.8154.112.0` (commit 112d89e): 43
patches unchanged, 6 in `third_party/vanadium` only moved (Trivalent's copies
come from an earlier Vanadium build of 159), and of the 263 Vanadium patches
not carried, 152 change only Android code and 111 need a person, which is
the same split as the review behind `macos/vanadium`. With `--write` in a
scratch copy of the repository, all tests still passed and `preview` was
unchanged. The six moved patches were then synced, and the patched Chromium
files came out byte for byte the same; so were the three licence files that
differed (the copyright year and final newlines).

Not covered: Vanadium's `subprojects_patches` (two V8 patches that add
Android to DrumBrake's platforms and drop 32-bit builds, and three for the
search engine list, which Trivalent configures with its own patch).

Compiler hardening that Vanadium relies on, as it stands on macOS:

| Hardening                              | macOS                                                                                                           |
| -------------------------------------- | --------------------------------------------------------------------------------------------------------------- |
| Stack clash protection (Vanadium 0009) | Already there: Apple's arm64 clang emits `___chkstk_darwin` probes for large frames without any flag (measured) |
| Strong stack protector (Vanadium 0010) | `use-stack-protector-strong.patch`; upstream uses plain `-fstack-protector` in Apple release builds             |
| `-fwrapv` (Vanadium 0011)              | `enable-fwrapv.patch`, in Chromium's compiler config                                                            |
| Zero-initialised stack variables       | On in official builds (`init_stack_vars_zero = is_official_build`)                                              |
| libc++ hardening                       | `_LIBCPP_HARDENING_MODE_EXTENSIVE` (`enable_safe_libcxx = true` in `build_overrides/build.gni`)                 |
| Clang CFI (`is_cfi`)                   | Upstream only for Linux x64 and ChromeOS; `gn --experimental-cfi` tries it on macOS                             |
| Memory tagging in every process        | Enhanced Security `checked-allocations` (above), system allocator only                                          |
| Hardened allocator                     | Guard objects from Enhanced Security version 2; PartitionAlloc otherwise unchanged                              |

### Bundle ID, Keychain and profile

Unbranded Chromium uses the bundle ID `org.chromium.Chromium`, the Keychain
item `Chromium Safe Storage`, and the profile folder `Chromium`. Trivalent
sharing any of them with a Chromium build on the same Mac would mean sharing
its policies, its cookie encryption key, or its profile. `tantalum-build`
changes all three:

- `MAC_BUNDLE_ID=io.github.cameronaaron.Tantalum` in `chrome/app/theme/chromium/BRANDING`;
- `Tantalum Safe Storage` and `Trivalent` in
  `components/os_crypt/common/keychain_password_mac.mm`;
- `CrProductDirName=Trivalent` in `Info.plist`.

Each edit must match exactly once, or `brand` stops.

## The launcher and its configuration

`Tantalum.app/Contents/MacOS/Trivalent` is `tantalum-launcher`. The Chromium
binary next to it is renamed `Tantalum Browser`. The launcher:

- refuses to run as root;
- keeps only the command-line switches `trivalent.sh` allows (the Linux list
  without the Ozone and window-class switches), unless the system configuration
  sets `allow_unsafe_flags = true`;
- passes on only a fixed list of environment variables, with `PATH` set to
  `/usr/bin:/bin`;
- merges feature settings into one `--enable-features` and one
  `--disable-features`;
- pipes the browser's stdout and stderr through `/bin/cat`, as `trivalent.sh`
  does to work around crbug.com/376567.

The system configuration is
`/Library/Application Support/Tantalum/tantalum.toml` plus
`tantalum.toml.d/*.toml`. The launcher reads a file only if the file and
every directory above it are owned by root and not writable by group or
others. Otherwise it ignores the file and prints a warning.

```toml
log_level = 0                  # 0 quiet, 1 Chromium's default, 2 verbose
allow_unsafe_flags = false
flags = ["--incognito"]
enable_features = []
disable_features = []
```

Per-user settings are in
`~/Library/Application Support/Tantalum/launcher-settings.toml`, written by
Tantalum Control. They can only switch features that Trivalent introduced.
Upstream features whose defaults Trivalent hardened can only be changed by the
root-owned system configuration. Where both set the same feature, the system
configuration wins.

## Tantalum Control

`cargo run --release -p tantalum-control` opens a GPUI window with three
sections:

- **Your settings**: the features Trivalent introduces, each with its
  default, and the user's own choice and a way to reset it.
- **Hardened baseline**: the upstream defaults Trivalent changes, shown as
  upstream → Trivalent. Read-only.
- **macOS port**: every row of `macos/patches.toml`.
- **Ad and tracker blocking**: every filter list the app ships, by
  category, each with its licence, its source and a switch, and a button
  that goes back to the default lists. See
  [Choosing lists](#choosing-lists).

The app also shows which system configuration files are in effect and any
warnings about them, and it can open Tantalum.app if it is installed.

`tantalum-control --smoke` opens the window, prints what the first frame
rendered and quits. `cargo test -p tantalum-control -- --ignored` runs that
check; it needs a logged-in window server session. The check fails if the
app finds no fonts: GPUI built without its `font-kit` feature lays text
out but draws none, and says so only in a log line. Control showed empty
panels that way until the feature was turned on.

### Rust parsers

Chromium compiles memory-safe Rust versions of several parsers that read
hostile input into the desktop browser, but leaves most of them off. Neither
Vanadium nor Trivalent turns them on. The macOS build does, with two patches
in `patches/macos/trivalent`:

| Feature                                  | Parses                                | Upstream default |
| ---------------------------------------- | ------------------------------------- | ---------------- |
| `RustyJpegFeature`                       | JPEG (Blink decoding, `ui/gfx` codec) | off in 159–161   |
| `RustyIcoFeature`                        | ICO (Blink)                           | off in 159–161   |
| `HttpChunkedDecoderInRust`               | HTTP/1.1 chunked transfer encoding    | off in 159–161   |
| `SafeBrowsingRustDmgParser`              | DMG and Mach-O (download checks)      | off in 159–161   |
| `UseRustCborParser`, `UseRustCborWriter` | CBOR (WebAuthn, CTAP)                 | on from 160      |

Already on upstream, so not patched: structured HTTP headers
(`StructuredHeadersInRust`), OpenH264 encoding (`RustOpenH264Encoding`) and
PDFium's PNG decoder. Left off: the Rust child-process security policy
(`ChildProcessSecurityPolicyRust`), which is an experiment in a security
boundary rather than a parser.

The DMG parser only runs when Safe Browsing checks a download. Trivalent
turns those checks off by default (Vanadium 0094), but a policy can turn them
on, and every downloaded DMG is hostile input, so it is switched as well.

Each C++ implementation stays in the binary, so `--disable-features=<name>`
switches back if a page breaks. A test in `real_patches.rs` fails if any of
the six stops being enabled by a macOS-only patch. After the series moves
past Chromium 160 the CBOR patch is dropped and that test fails as expected:
remove the two CBOR names from it then.

## Look and features

Tantalum puts the tabs and the address bar in a sidebar, draws the page as
a card on one surface, and adds tab tidying, split view shortcuts and a
command bar, all inside Chromium's own UI. Ad blocking stays with
Chromium's subresource filter, and there is no second engine.

| Feature                               | Tantalum                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                     |
| ------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------ |
| Tabs in a sidebar                     | Chromium's vertical tabs, on by default (`default-to-sidebar-tabs-and-slate-colours.patch`)                                                                                                                                                                                                                                                                                                                                                                                                                                                                  |
| Address bar in the sidebar            | Back, forward and reload beside the window buttons, the address bar on its own row above the tabs; while idle it shows the site's host, trimmed from the left so the domain stays visible (`put-toolbar-in-vertical-tab-strip.patch`)                                                                                                                                                                                                                                                                                                                        |
| Its own colours                       | Colours generated from Tantalum's slate (`default-to-sidebar-tabs-and-slate-colours.patch`); Customize Chrome picks others, per profile                                                                                                                                                                                                                                                                                                                                                                                                                      |
| Split view                            | Chromium's own: drag a tab onto the page, the tab menu, or Command-Option-click a link; Option-Shift-click opens a link beside the page (`open-links-in-split-view-with-option-shift-click.patch`); holding a tab over another can split the two instead of grouping them (Settings > Tantalum, `split-tabs-held-over-each-other.patch`)                                                                                                                                                                                                                     |
| More split commands                   | Tab > Add Tab to New Split Below opens a split with the pages one above the other; Move Page Up and Move Page Down reorder them (`zzzzzzzz-add-tab-and-split-commands.patch`); checked by hand                                                                                                                                                                                                                                                                                                                                                               |
| Clean Up Tabs                         | Tab > Clean Up Tabs, Option-Command-K: closes tabs unused for 12 hours into Recently Closed (`add-tidy-tabs-command.patch`)                                                                                                                                                                                                                                                                                                                                                                                                                                  |
| Clear, duplicates, sort, group        | Tab > Clear Unpinned Tabs (Shift-Command-K), Close Duplicate Tabs, Sort Tabs by Site or Title, Group Tabs by Site; pinned tabs, groups and split views keep their places (`use-tidying-tools-in-the-tab-menu.patch`)                                                                                                                                                                                                                                                                                                                                         |
| Close all, undo clear                 | Tab > Close All Tabs closes every tab, pinned ones too, leaving a new tab; Tab > Undo Clear Tabs reopens, where they were, the tabs the last Clear Unpinned Tabs or Close All Tabs closed (`zzzzzzzzz-add-profile-and-closed-tab-commands.patch`); checked by hand                                                                                                                                                                                                                                                                                           |
| Tidy on their own                     | Settings > Tantalum (on by default): Clean Up Tabs every ten minutes, Group Tabs by Site every thirty seconds; grouping adds a new tab to the group already named for its site (`use-tidying-tools-on-a-timer.patch`)                                                                                                                                                                                                                                                                                                                                        |
| Back to the last tab on close         | Closing the active tab shows the tab used just before it; Settings > Tantalum, on by default (`return-to-the-most-recent-tab-on-close.patch`)                                                                                                                                                                                                                                                                                                                                                                                                                |
| Command-Z reopens a closed tab        | On a page with no text field focused, Command-Z reopens the tab closed last; while typing it undoes text (`reopen-closed-tab-with-undo-outside-text-fields.patch`)                                                                                                                                                                                                                                                                                                                                                                                           |
| Reopen a closed window                | File > Reopen Closed Window brings back the window closed last, with its tabs (`zzzzzzzzz-add-profile-and-closed-tab-commands.patch`); checked by hand                                                                                                                                                                                                                                                                                                                                                                                                       |
| Control-Tab by recent use             | On by default (Settings > Appearance); while Control stays down each press goes one tab further back, with no switcher panel (`walk-back-through-recent-tabs-with-control-tab.patch`)                                                                                                                                                                                                                                                                                                                                                                        |
| Pop-ups as tabs                       | Settings > Tantalum (on by default): an allowed pop-up opens as a tab beside its page; Trivalent still blocks every pop-up until you allow the site (`open-pop-ups-as-tabs.patch`)                                                                                                                                                                                                                                                                                                                                                                           |
| Adaptive dark mode                    | Settings > Tantalum (on by default): light sites are darkened while Tantalum is dark; sites with their own dark scheme keep it (`darken-light-sites-in-dark-mode.patch`)                                                                                                                                                                                                                                                                                                                                                                                     |
| Darken This Site                      | View > Darken This Site turns adaptive dark mode off, or back on, for the site you're on; checked by `node macos/tests/page_switches.mjs` (`zzzzzzzz-add-tab-and-split-commands.patch`)                                                                                                                                                                                                                                                                                                                                                                      |
| Middle-click autoscroll               | Settings > Tantalum (on by default), as on Windows (`scroll-with-the-middle-mouse-button.patch`)                                                                                                                                                                                                                                                                                                                                                                                                                                                             |
| Mouse gestures                        | Settings > Tantalum (on by default): hold the right button and drag left to go back, right to go forward, up then down to reload, down for a new tab, down then right to close the tab; the page's menu then opens on button-up. Checked by `node macos/tests/mouse_gestures.mjs` (`run-commands-with-mouse-gestures.patch`)                                                                                                                                                                                                                                 |
| Hide Element                          | Right-click part of a web page and choose Hide Element to hide it on that site from now on; Show Hidden Elements in the same menu brings everything back. Only the page itself, not frames inside it. Checked by `node macos/tests/hidden_elements.mjs` (`zzzzzzz-hide-elements-of-a-page.patch`); choosing the menu item is checked by hand                                                                                                                                                                                                                 |
| Copy a page as an image               | File > Copy Visible Page as Image copies what is on screen; File > Copy Whole Page as Image copies all of the page, scrolled-out parts too, up to 16384 points each way (`zzzzzzzzzz-copy-the-whole-page-as-an-image.patch`); checked by hand                                                                                                                                                                                                                                                                                                                |
| Keyboard shortcuts                    | Help > Keyboard Shortcuts lists every menu item that has a shortcut, read from the menu bar each time it opens (`zzzzzzzzzzz-list-keyboard-shortcuts.patch`); checked by hand                                                                                                                                                                                                                                                                                                                                                                                |
| Block autoplay                        | Settings > Tantalum (on by default): sound plays only after a click or key press on the media, on every site; checked by `node macos/tests/autoplay.mjs` (`block-autoplay-with-sound-everywhere.patch`)                                                                                                                                                                                                                                                                                                                                                      |
| Naps (background tabs sleep)          | Memory Saver at Maximum, so background tabs sleep after 30 minutes (`sleep-background-tabs-and-float-videos.patch`)                                                                                                                                                                                                                                                                                                                                                                                                                                          |
| Sleep a tab                           | Sleep in the tab's context menu and Tab > Sleep Tab discard the selected tabs to free memory; each loads again when shown (`yield-memory-by-sleeping-tabs-from-menus.patch`)                                                                                                                                                                                                                                                                                                                                                                                 |
| Rename a tab, back to the pinned page | Tab > Rename Tab gives a tab its own title (leave it empty to use the page's again); Tab > Go Back to Pinned Page returns a pinned tab to the page it was pinned on. Both are kept when Tantalum restores the session (`zzzzzzzz-add-tab-and-split-commands.patch`); checked by hand                                                                                                                                                                                                                                                                         |
| A tab's own icon                      | Tab > Change Tab Icon shows an emoji of your choice on the tab instead of the site's icon; leave it empty to go back. Kept with the session (`zzzzzzzzzzzz-give-a-tab-its-own-icon.patch`); checked by hand                                                                                                                                                                                                                                                                                                                                                  |
| Fold pinned tabs                      | Tab > Fold Pinned Tabs hides the sidebar's pinned tabs and gives their room to the rest; choose it again to bring them back. Each window starts unfolded (`zzzzzzzzzzzzz-fold-pinned-tabs-away.patch`); checked by hand                                                                                                                                                                                                                                                                                                                                      |
| Find and replace                      | Edit > Find > Find and Replace replaces text in the field you're typing in, or in every editable text field on the page when none is focused. Read-only, disabled and password fields are left alone (`zzzzzzzzzzzzzz-find-and-replace-in-text-fields.patch`); `find_replace.mjs`                                                                                                                                                                                                                                                                            |
| Links from other apps                 | A link clicked in another app opens in a little window of its own; Window > Show as Tab moves it into the main window (`zzzzzzzzzzzzzzz-open-links-from-other-apps-in-little-windows.patch`); `little_window_links.mjs`                                                                                                                                                                                                                                                                                                                                      |
| Little window from any app            | Option-Shift-Command-N opens a little window while another app is in front, through a Carbon hot key that needs no Accessibility permission (same patch); checked by hand                                                                                                                                                                                                                                                                                                                                                                                    |
| Compact toolbar                       | A Settings switch, off by default, shrinks the toolbar's buttons and address bar from 34 to 28 points (`zzzzzzzzzzzzzzzz-compact-toolbar.patch`); `compact_toolbar.mjs`                                                                                                                                                                                                                                                                                                                                                                                      |
| Freeze report                         | Help > Copy Freeze Report copies when the browser last froze for over a second, and for how long, after the browser and system versions (`zzzzzzzzzzzzzzzzz-copy-a-freeze-report.patch`); checked by hand                                                                                                                                                                                                                                                                                                                                                    |
| Setup page and tour                   | The first run opens chrome://tantalum-welcome: setup steps and an animated tour of the window. Help > Set Up Tantalum and Help > Tour of the Window open it again (`zzzzzzzzzzzzzzzzzz-set-up-and-tour-page.patch`); `faq_page.mjs`                                                                                                                                                                                                                                                                                                                          |
| Minimal window                        | A Settings switch, off by default, hides the sidebar's address bar row until Command-L or a new tab (`zzzzzzzzzzzzzzzzzzz-minimal-window.patch`); `minimal_mode.mjs`                                                                                                                                                                                                                                                                                                                                                                                         |
| Clean sidebar                         | The sidebar's top row shows only the window controls, the address bar and contextual buttons such as downloads; the menu bar, shortcuts, swipes and gestures cover the rest. On by default (`zzzzzzzzzzzzzzzzzzzzzzz-clean-sidebar.patch`); `toolbar_row.mjs`                                                                                                                                                                                                                                                                                                |
| Quiet address bar                     | The bookmark star shows only on pages you've bookmarked, and the JIT-off icon is gone since JIT is off by default. ⌘D still bookmarks, and site info still turns JIT on for a site.                                                                                                                                                                                                                                                                                                                                                                          |
| Folders                               | File > New Tab Group starts a group, which in the sidebar folds like a folder and keeps its name and colour (`zzzzzzzzzzzzzzzzzzzz-new-tab-group-menu-item.patch`); `omnibox_commands.mjs`                                                                                                                                                                                                                                                                                                                                                                   |
| Move tabs to another profile          | Move to Profile in the tab's context menu reopens the selected tabs in that profile's window and closes them here, into Recently Closed; pages reload with that profile's sign-ins and back history stays behind (`yield-tabs-to-other-profiles-from-menus.patch`)                                                                                                                                                                                                                                                                                           |
| New Tab row at the top                | Settings > Tantalum (off by default): the sidebar's New Tab row sits above the tabs (`use-new-tab-row-above-tabs.patch`); otherwise it is a filled row at the foot of the sidebar                                                                                                                                                                                                                                                                                                                                                                            |
| Keep tabs unloaded at launch          | Settings > Tantalum (on by default): restored tabs other than the one in front load only when shown; checked by `node macos/tests/restored_tabs_unloaded.mjs` (`keep-restored-tabs-unloaded-until-shown.patch`)                                                                                                                                                                                                                                                                                                                                              |
| Video floats when its tab is left     | Automatic picture-in-picture, allowed by default (same patch)                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                |
| Little window                         | File > New Little Window, Option-Shift-Command-N: a small window with no tabs; Window > Show as Tab moves the page into the main window (`show-pages-in-a-little-window.patch`)                                                                                                                                                                                                                                                                                                                                                                              |
| Clean links on copy                   | Copy Link Address, copying from the address bar and Copy URL (Shift-Command-C) drop tracking parameters (`copy-links-without-tracking-parameters.patch`)                                                                                                                                                                                                                                                                                                                                                                                                     |
| Copy as Markdown, merge, keep on top  | Edit > Copy URL and Copy URL as Markdown (Option-Shift-Command-C); Tab > Copy Addresses of Selected Tabs (Option: as Markdown); Window > Merge All Windows and Keep Window on Top (`work-with-page-addresses-and-windows-from-menus.patch`)                                                                                                                                                                                                                                                                                                                  |
| Groups on contact                     | Holding a tab over the middle of another and dropping it groups them, named after the site; the top and bottom quarter still reorder, measured from the dragged tab's centre (`group-tabs-dropped-onto-each-other.patch`)                                                                                                                                                                                                                                                                                                                                    |
| Sums in the command bar               | Typing a sum in the address bar suggests "2+2 = 4", worked out on the Mac; checked by `node macos/tests/omnibox_calculator.mjs` (`add-local-calculator-answers.patch`)                                                                                                                                                                                                                                                                                                                                                                                       |
| Commands in the command bar           | Typing `>` and a command's menu name (`>clean`, `>sle ta`) offers the enabled menu commands first, and Return runs one; without `>`, three letters or more offer up to two below the search. Nothing typed leaves the Mac to find them; checked by `node macos/tests/omnibox_commands.mjs` (`run-browser-commands-from-the-address-bar.patch`)                                                                                                                                                                                                               |
| Updates itself                        | Signed updates from the project's releases (below)                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                           |
| Gradient themes per profile           | Settings > Appearance > Gradient theme (on by default; off brings back macOS glass): the sidebar and window frame become a diagonal three-stop OKLab gradient of the profile's colour, with optional grain; Gradient colours (close together, contrasting, three-way) and Gradient intensity (subtle, medium, vivid) tune it; glass is off for those windows (`paint-profile-gradient-themes.patch`)                                                                                                                                                         |
| Site colour in the window             | With a gradient theme, "Tint with the site's colour" (on by default) uses the active site's theme colour; the frame keeps its lightness, so text stays readable (`tint-gradient-themes-with-the-site-colour.patch`)                                                                                                                                                                                                                                                                                                                                          |
| Swipe the sidebar to switch profiles  | A two-finger horizontal swipe across the sidebar brings the next or previous profile's window forward (`swipe-sidebar-between-profiles.patch`)                                                                                                                                                                                                                                                                                                                                                                                                               |
| Next and previous profile             | Window > Next Profile and Previous Profile do what the sidebar swipe does, in the profile menu's order (`zzzzzzzzz-add-profile-and-closed-tab-commands.patch`); checked by hand                                                                                                                                                                                                                                                                                                                                                                              |
| Importing from other browsers         | Settings > Tantalum > Move in: one click imports another browser's bookmarks, and where it keeps them, pinned tiles and open tabs; `tantalum-import` does the same from the command line (below)                                                                                                                                                                                                                                                                                                                                                             |
| Swipe between tabs                    | The same swipe can move between tabs instead, in Settings > Tantalum (`swipe-sidebar-between-tabs.patch`)                                                                                                                                                                                                                                                                                                                                                                                                                                                    |
| Peek                                  | Right-click a link > Open Link in Little Window (`use-the-little-window-to-peek-at-links.patch`)                                                                                                                                                                                                                                                                                                                                                                                                                                                             |
| Freeze all but the latest five        | Background tabs beyond the five most recently used are frozen, woken briefly each minute; tabs playing sound or sharing the screen keep running (`freeze-tabs-beyond-the-latest-five.patch`)                                                                                                                                                                                                                                                                                                                                                                 |
| Picks up where you left off           | Tabs reopen at launch by default, so there is no "Continue where you left off" bar (`restore-tabs-on-startup.patch`)                                                                                                                                                                                                                                                                                                                                                                                                                                         |
| Welcome and FAQ                       | chrome://tantalum-faq opens on first run: where the settings are, the first-open warning, blocking, extensions, JavaScript optimization, protected media, translation, what reaches Google and a few shortcuts; checked by `node macos/tests/faq_page.mjs` (`show-tantalum-faq-page.patch`)                                                                                                                                                                                                                                                                  |
| Settings in one place                 | Settings > Tantalum: the switches and block lists from Trivalent Control, plus moving in from other browsers; Settings > Languages chooses the display language (`add-tantalum-settings-page.patch`, `choose-display-language-on-mac.patch`)                                                                                                                                                                                                                                                                                                                 |
| Translation on the Mac                | Settings > Tantalum > Translate pages on this Mac (on by default): Translate in the page menu runs Google's TranslateKit in a network-less sandbox; the engine and each language pack download the first time they're needed, and background update checks never name them (`use-on-device-translation-only-when-switched-on.patch` and the patches after it; see On-device translation below)                                                                                                                                                               |
| Reader                                | Chromium's reading mode, with fonts from the Mac rather than Google Fonts (`keep-reading-mode-off-google-servers.patch`)                                                                                                                                                                                                                                                                                                                                                                                                                                     |
| Unread counts                         | A pinned tab whose title shows a count ("(3) Chat", "Inbox (12) - ...") gets a badge on its icon (`show-unread-counts-on-pinned-tabs.patch`)                                                                                                                                                                                                                                                                                                                                                                                                                 |
| Clock on the new tab                  | The time and date over a soft light on the profile's colour, formatted on the Mac (`show-a-clock-on-the-new-tab-page.patch`)                                                                                                                                                                                                                                                                                                                                                                                                                                 |
| Hide the sidebar                      | Chromium's collapsed sidebar, which expands while the pointer is over it (Settings > Appearance > Auto expand tabs on hover)                                                                                                                                                                                                                                                                                                                                                                                                                                 |
| Hide the toolbar while scrolling      | Settings > Tantalum (on by default), with the tabs across the top: scrolling down a page tucks the toolbar away, and scrolling up, a new page, a tab switch or Command-L brings it back. It stays while you're in the toolbar or Find. The page resizes when the toolbar goes, and pages that scroll inside an element rather than the window don't trigger it. Command-L and focus in the address bar are checked by hand. Checked by `TANTALUM_WINDOW_TESTS=1 node macos/tests/hide_toolbar_on_scroll.mjs` (`tuck-the-toolbar-away-while-scrolling.patch`) |

Not built, and why:

- **Containers**: in progress. File > New Container Tab, the address
  bar's commands or `--tantalum-container=<name>` at launch open a tab in
  Personal, Work, Banking or Shopping. Each container keeps its own
  cookies, site storage and cache. Links, Command-clicks, split clicks and
  pop-ups stay in it, and so do tabs that sleep, are restored after a
  relaunch or are reopened; Clear Browsing Data reaches it too. Open Link in
  Little Window and Move to Profile keep the container. History, bookmarks,
  passwords, autofill, downloads and site permissions are shared with the
  rest of the profile. Each profile keeps its own list of containers, and a
  container the list doesn't have (from an old session or a launch switch)
  opens the tab outside any container. Clearing browsing data creates
  folders for the listed containers if they don't exist yet. A container tab shows a pill with the
  container's name in the address bar while it's active (it steps
  aside when the address bar is short of room, so the end of the site's
  domain stays readable), and a bar or line in the container's colour
  on the tab itself. The File menu and the address bar's commands list the profile's own
  containers by name. Settings > Tantalum > Containers adds containers
  (up to eight), renames or recolours them, and deletes them: deleting
  closes the container's tabs, clears its data at once and removes its
  folder at the next launch. Checked by
  `node macos/tests/containers.mjs`,
  `node macos/tests/container_list.mjs`,
  `node macos/tests/container_settings.mjs`,
  `node macos/tests/container_delete.mjs` and
  `TANTALUM_WINDOW_TESTS=1 node macos/tests/container_indicator.mjs`
  (`separate-storage-in-container-tabs.patch` and the nine container
  patches after it). The File menu's titles, the little window, Move to Profile and
  the colours are checked by hand.
- **Three-pane split**: not decided yet.
- **Touch ID passkeys in iCloud Keychain**: need an Apple Developer team
  and provisioning profile; Tantalum isn't signed with one.
- **Sync**: left out on purpose.

### Settings > Tantalum

Everything Trivalent Control changes is also in the browser's own
Settings, so there is no second app to know about: Settings > Tantalum
lists each switch with a plain-language summary, the bundled block lists by
category, and a Move in section with one Import button per browser found
on the Mac. Changes are written by the launcher (`--tantalum-settings=set`),
which validates them exactly as Control does, and take effect after the
Relaunch button. Import runs the launcher's exporter into a private
temporary folder, feeds the bookmarks file to Chromium's own importer, and
deletes the folder. The page's text is English only for now.

The display language is chosen in Settings > Languages, as on Windows;
macOS normally takes it from System Settings, so the page writes the
app's own `AppleLanguages` preference and asks for a relaunch.

`node macos/tests/settings_page.mjs` checks the
page in the packaged app: that it lists its switches, read them through
the launcher, and started no second browser. The page must run the
bundle's `CFBundleExecutable`, not NSBundle's `executablePath`, which in
the running browser names the browser binary; the first build did that,
and every visit started a stray browser on the default profile.

Headless checks pass `--use-mock-keychain`. A test run with `HOME` set to
a scratch folder otherwise makes macOS look for the login keychain there,
fail, and offer to reset the user's keychain.

The browser checks run a copy of the app, never `work/dist/Tantalum.app`
itself. A check that ran the browser out of the packaged app made macOS
count that windowless process as the running Tantalum, and opening the app
then brought forward nothing. `sh macos/tests/test_copy.sh` clones the
packaged app to `work/test-dist/Tantalum Test.app` and gives it its own
bundle ID (ending in `.test`), re-signed with the same entitlements and
flags; every check defaults to that copy, and `macos/tests/test_app.mjs`
refuses any app whose bundle ID lacks the suffix. Remake the copy after
each `package`. `crates/patchset/tests/headless_checks.rs` fails if a check
picks its app any other way.

`sh macos/tests/reopen_from_dock.sh` starts the test copy with no window
and sends it the Dock's reopen event three times. Opening that first window
rebuilds the History menu, and Chromium crashes on any History menu item
missing from `HistoryMenuBridge::ShouldMenuItemBeVisible`; build 1 crashed
there. `crates/patchset/tests/history_menu.rs` checks the same list in the
patches.

`node macos/tests/toolbar_row.mjs` reads the sidebar's toolbar row in a
fresh profile through Chromium's UI DevTools (`--enable-ui-devtools`), in
a window opened by a background reopen, and fails if forward or the menu
is missing or anything sits behind the overflow chevron. At Chromium's
240-point default only four buttons fit beside the window controls. It runs
again on a profile that saved 240, as every profile from builds 1 and 2
did.
`node macos/tests/new_tab_clock.mjs` checks that a new tab shows the
current time and date and loads nothing from the network.

`node macos/tests/page_switches.mjs` checks adaptive
dark mode and middle-click autoscroll with each switch on and off. Set the
browser's mode explicitly in such checks: with the Mac in Dark Mode, a
profile left on "Device" prefers dark even without `--force-dark-mode`, so
the light case seeds `browser.theme.color_scheme2` = 1 (Light).

`node macos/tests/tab_switches.mjs` checks the
automatic tidying switches, going back to the last tab on close, and
Control-Tab's default. It reads tab groups from the Tab Search page opened
as a tab: the DevTools protocol doesn't report groups, and Tantalum
refuses `--load-extension`, so a test extension can't read them either.
Control-Tab's walk itself isn't covered: a headless browser doesn't route
key presses to its menu commands.

`package` refuses a launcher that doesn't hold the repository's current
`macos/settings.toml` and update key byte for byte. A launcher left over
from an earlier `cargo build` once shipped four switches without labels.

Trivalent Control stays as a standalone app: it works when the browser
won't start, and is the GPUI part of the port.

### Importing from another browser

`tantalum-import` (`crates/import`) reads another browser's data folder
and, with `--out`, writes one bookmarks file for Tantalum's Settings >
Import bookmarks and settings > Bookmarks HTML File. Without `--out` it
prints counts and writes nothing:

```sh
cargo run --release -p tantalum-import -- --out ~/Downloads/import.html
```

The file holds the browser's bookmarks (the bookmarks bar stays the
bookmarks bar), a "Pinned" folder with pinned tiles and pinned folders
where the browser keeps them, and an "Open tabs" folder with a subfolder
per tab group. Pinned tabs become bookmarks rather than pinned tabs:
Chromium protects its pinned-tabs preference against outside writes.

What it does not do, on purpose:

- It never writes inside the other browser's folder or into a browser
  profile; the file is new (never overwritten) and readable only by you.
  Delete it after importing, since it lists your open tabs.
- Only `http` and `https` addresses are kept. Titles and addresses come
  from web pages, so both are escaped for Chromium's line-based reader;
  `crates/import/tests/round_trip.rs` reads the output back with a port of
  that reader and checks every title and address survives exactly.
- Passwords, cookies, history and extensions are not read. Export
  passwords from the other browser as a CSV and import them in Tantalum's
  password manager; sites need signing in again.
- With more than one profile, `--profile NAME` chooses which; it never
  guesses.

## Updates

Updates are GitHub releases of the repository. A release is versioned the
way Vanadium's are: Chromium's version plus a revision counted from 0 for
each Chromium version (`159.0.8154.112.1`; build 1, tagged `tantalum-b1`,
counts as `.0`). Its git tag is that version, signed with the maintainer's
SSH key, as GrapheneOS signs Vanadium's tags. Underneath, a build number
only ever grows, and it is all an installed app compares. A release holds a
disk image, `manifest.json` (build number, version, commit, the image's
name, size and SHA-256) and `manifest.json.sig`, which holds two
post-quantum signatures of the manifest: ML-DSA-87 (FIPS 204) and
SLH-DSA-SHAKE-256s (FIPS 205). An app accepts a release only if both
verify, so a forgery would need to break a lattice scheme and a hash-based
one. `crates/launcher/src/update.rs` holds every rule; the launcher applies
them.

Every release after build 1 also carries `SHA512SUMS` (the image and the
manifest, in `shasum -a 512 -c` format) and `SHA512SUMS.sig`, signed by
the same two keys under its own context string, so neither signature can
stand in for the other. That is for people checking a download by hand:
`macos/update-keys/*.pem` are the public keys in the form OpenSSL 3.5
reads, and the README shows the commands. `release pem-keys` rewrites them
from `macos/update-public-key.txt`, and a test fails if they differ.

What GrapheneOS does that Tantalum doesn't, and why: its App Store
metadata carries a timestamp, and the client refuses metadata older than
the newest it has seen. A Tantalum manifest covers one app, so an
installed app's own build number already refuses anything older. The
manifest can't gain fields without stranding build 1, whose parser
rejects unknown fields, so there is no key version in it yet; rotating the
keys would mean shipping the new public keys in an update signed by the
old ones. The tag signature is Ed25519, which a quantum computer could
forge; the post-quantum guarantee is the manifest's and the checksums'.

Publishing, on the Mac that holds the signing key:

```sh
$B release keygen      # once: keys in ~/.config/tantalum/, public halves in macos/
$B release publish --notes "What changed"
```

`publish` refuses unless the tree is clean and the commit is pushed (as
`package` without `--allow-dirty`), numbers the build one past the highest
release and the version one past the last revision on this Chromium
version, records the build in the app, signs the manifest and
`SHA512SUMS`, checks the result as `release verify` will, pushes a signed
tag to the remote that points at the repository, and creates the release
with `gh` from that tag. If a copy in `work/dist` is open, `--dist <folder>`
packages somewhere else. Back up the private key: apps already shipped trust
only it.

A public repository needs no token. For a private fork, or to lift
GitHub's limit of 60 unauthenticated requests an hour, store a
fine-grained token with read-only access to the repository's contents. It
is read from standard input, so it stays out of shell history:

```sh
/Applications/Tantalum.app/Contents/MacOS/Tantalum --tantalum-update=set-token
```

The launcher checks at most once a day in the background (log:
`~/Library/Logs/Tantalum/update.log`), and:

1. verifies the manifest's signature with the key built into the app, and
   refuses any build not newer than the installed one;
2. downloads the image and checks its size and SHA-256 against the
   manifest;
3. checks the app inside: a valid code signature, Tantalum's bundle ID, the
   manifest's build number, the installed app's Team ID;
4. stages only those signed files beside the app.

At the next launch, while no browser of the profile runs, it verifies the
signature again, hashes the image after reading it into memory, mounts
those bytes from an owner-only directory, checks the app again, swaps it
in, checks the installed copy once more, and puts the old app back if that
fails. A stored token reaches `curl` on its standard input, never a
command line.

Files the launcher downloads and copies carry no quarantine flag, even
though the app sets `LSFileQuarantineEnabled`: a probe app with that key,
started through Launch Services from an approved quarantined copy, wrote
files with `curl`, `ditto` and the shell, and none were flagged. So an
update should not bring back the first-open warning.

The first real update happened by accident: a local build started through
Launch Services fetched build 2, checked it and swapped it in. That build
was a test copy, so the launcher now updates only an app whose bundle ID is
the product's own; test copies and builds renamed to another ID keep the
code they were built from (`crates/launcher/tests/exec.rs`).

Known limits: with ad hoc signing there is no Team ID, so the signatures
and the hash are the whole of the check; a program running as
the same user could still race the owner-only directory between the write
and the mount; and macOS shows no notice yet when an update is installed,
only the log does.

## Privacy: what talks to Google

The goal is that a fresh profile, idle or browsing, contacts Google only to
download Widevine. Security component updates (certificate revocation
lists, the Certificate Transparency log list, other security data) go
through GrapheneOS's proxies for Vanadium instead. The first builds were watched with
`tantalum-build netlog` (below): a fresh profile left 200 seconds on
example.com with no special switches contacted example.com,
update.vanadium.app, dl.vanadium.app and, for Widevine only,
edgedl.me.gvt1.com, every one over `https`, and installed CRLSet 11003.
The first such run found pings and plain-`http` Widevine downloads going to
Google; both are fixed. That was a short headless run on 159, not a day of
browsing, so the table below remains a claim for anything that only
happens later or on user action.

What keeps each kind of traffic off, and where:

| Traffic                                                                            | Off because                                                                                                                               | Where                                                                                                                                                                               |
| ---------------------------------------------------------------------------------- | ----------------------------------------------------------------------------------------------------------------------------------------- | ----------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| Usage statistics (UMA, UKM), crash uploads                                         | Metrics consent is false; crash uploads need Google Chrome branding and that consent                                                      | `privacy/disable-metrics-reporting.patch`; `GetCollectStatsConsent`                                                                                                                 |
| Field trials (variations seed)                                                     | Variations are switched off                                                                                                               | `disable-variations.patch`, `privacy/disable-seed-field-trials.patch`                                                                                                               |
| Gemini, AI Mode, Lens, Compose, tab organization, history search, on-device models | AI features and their enterprise policies default to off; Gemini in Chrome is off on macOS; model downloads are off                       | `privacy/disable-ai-features-and-components-by-default.patch`, `privacy/disable-lens.patch`, `macos/trivalent/disable-gemini-in-chrome-by-default.patch`, Vanadium 0117, 0119, 0120 |
| Google's server-side AI (Private AI)                                               | Needs a Google API key; the build has none and the launcher drops `GOOGLE_API_KEY` from the environment                                   | `private_ai_service.cc`                                                                                                                                                             |
| Sign-in, sync, push messaging (GCM)                                                | Off by default                                                                                                                            | `privacy/disable-sync-by-default.patch`, `privacy/disable-gcm.patch`, Vanadium 0092                                                                                                 |
| Safe Browsing                                                                      | Forced off (Trivalent's own choice; it sends URL hashes to Google)                                                                        | `force-disable-safe-browsing.patch`                                                                                                                                                 |
| Search suggestions, search preconnect                                              | Suggestions off; preconnect waits for them                                                                                                | `privacy/disable-search-suggest-by-default.patch`                                                                                                                                   |
| DNS probe to 8.8.8.8 and captive portal checks on error pages                      | Both wait for the navigation-error service, which is off                                                                                  | Vanadium 0076                                                                                                                                                                       |
| Network time queries                                                               | Off                                                                                                                                       | Vanadium 0121 (macOS copy)                                                                                                                                                          |
| Domain Reliability beacons                                                         | Need metrics consent                                                                                                                      | `domain_reliability/service_factory.cc`                                                                                                                                             |
| Optimization hints, autofill server queries, DRM preprovisioning                   | Off                                                                                                                                       | Vanadium 0117, 0119, 0096, 0095                                                                                                                                                     |
| Component update pings                                                             | Pings removed, HTTPS required; the updates themselves stay                                                                                | `disable-component-update-pings.patch` (Vanadium 0097 alone has no effect in 159: the first build sent eight pings to Google), Vanadium 0127                                        |
| **Component updates other than security data** (macOS only)                        | New: never checked, downloaded or updated; Widevine updates unless the user switches it off                                               | `macos/trivalent/update-only-security-components.patch`, `macos/components.toml`                                                                                                    |
| **Your IP address on component updates** (macOS only)                              | New: checks and security downloads go through GrapheneOS's Vanadium proxies; Widevine downloads stay on Google                            | `macos/trivalent/use-vanadium-servers-for-component-updates.patch`                                                                                                                  |
| **Handoff** (macOS only)                                                           | New: off by default                                                                                                                       | `macos/trivalent/disable-handoff-by-default.patch`                                                                                                                                  |
| **Network Error Logging** (to sites' collectors, not Google)                       | New: off                                                                                                                                  | `macos/trivalent/disable-network-error-logging-by-default.patch`                                                                                                                    |
| **Default search engine** (macOS only)                                             | New: DuckDuckGo in every country from the first launch, where Chromium picks Google (checked on 159 for the US, China, Germany and Korea) | `make-duckduckgo-the-default-search-engine.patch`                                                                                                                                   |

Handoff deserves a note. After every navigation in a regular profile,
upstream Chromium hands the active tab's URL and title to macOS as an
`NSUserActivity`, so the user's other Apple devices can continue from it.
No feature flag controls it, so a search of feature defaults cannot find it;
reading `app_controller_mac.mm` did. The record is outside the profile and
outside Clear browsing data.

`crates/patchset/tests/real_patches.rs`
(`the_switches_the_privacy_audit_relies_on_are_all_off`) fails if a rebase
drops any patch or default the table relies on.

### Component updates

Component updates are the one thing a fresh profile still sends to Google.
Chromium 159 registers about thirty components on macOS and, unpatched,
checks every one with Google's update server: the request lists each
component's ID and version, and the answer downloads whatever is newer.

`update-only-security-components.patch` keeps that traffic to components
that carry security data, data that goes stale between releases:

| Component                           | Why it updates                                                                                |
| ----------------------------------- | --------------------------------------------------------------------------------------------- |
| CRLSet                              | Certificates revoked since the release                                                        |
| PKI Metadata, PKI Metadata Fastpush | Certificate Transparency log list and key pins; CT is enforced only while this data is recent |
| Certificate Error Assistant         | Recognises captive portals and interception software on certificate error pages               |
| File Type Policies                  | Which download types warn first or may never open automatically                               |
| Safety Tips                         | Lists for lookalike-domain warnings, checked on the device                                    |
| Crowd Deny                          | Sites that abuse notification prompts get the quiet prompt                                    |
| Origin Trials                       | Google's kill switch for broken or abused experimental web features                           |
| Zxcvbn Data Dictionaries            | Common-password lists for the weak-password check; Chromium has no built-in copy              |

- **Every other component** still registers and loads the copy it has, but
  is never checked, downloaded or updated, so its ID and version never
  reach Google. That includes Trivalent's own ad and tracker blocking
  rules, which load from the app.
- **Default deny:** a component a later Chromium adds stays out until
  someone adds it to the patch.
- **Widevine,** the DRM module paid video and music sites need, is Google's
  closed-source code, not security data. It still downloads and updates
  by default, as on Linux, so Netflix, Spotify's web player and similar
  sites play. The `WidevineComponentUpdates` feature switches it off
  (Tantalum Control, or `--disable-features=WidevineComponentUpdates`);
  a copy already downloaded then stays, without updates.
- **TranslateKit and its language packs** update only while the user has
  on-device translation on; see "On-device translation" below.
- **Through GrapheneOS's proxies:** update checks go to
  update.vanadium.app and security component downloads to
  dl.vanadium.app, the HTTPS reverse proxies GrapheneOS runs in front of
  Google's servers for its browser, Vanadium (Vanadium's 0128 patch). Google
  no longer sees the user's IP address on these; it still sees a Chromium
  on macOS asking. GrapheneOS sees the address instead and
  [publishes](https://grapheneos.org/faq) that it keeps logs at most 10
  days. Google signs the update answer and every component, and the
  browser checks both, so a proxy can hold an update back but not alter
  it.
  - **Widevine** downloads stay on Google's hosts: it is not security data,
    and Vanadium has DRM off, so GrapheneOS's proxies never carry it for
    their own users. The Widevine update check rides in the same request
    as the others, so it goes through the proxy.
  - **No fallback to Google:** while the proxies are unreachable,
    components keep the copy they have. The `VanadiumComponentServers`
    feature switches the routing off (Tantalum Control, or
    `--disable-features=VanadiumComponentServers`).
  - **Where:** downloads are rewritten in `CrxDownloader::StartDownload`,
    which every downloader goes through, and only their `https` URLs are
    kept: the update answer lists every file over `http` first, and the
    first build fetched Widevine from Google in plain text that way.
  - **No background downloader:** upstream hands macOS downloads to the
    system's `nsurlsessiond`, outside Chromium's network stack (proxy and
    DNS-over-HTTPS settings, NetLog) and past the browser's lifetime. In
    the first build it also stalled every download after the first run,
    CRLSet included. `disable-background-component-downloads.patch` uses
    the browser's own downloader, as on Linux. Extension update checks use their own
    configurator and still go to Google; an extension file that happens to
    sit on Google's component download hosts would download through the
    proxy.
  - **Permission:** GrapheneOS lists these servers publicly but publishes
    no terms for other projects using them. Ask GrapheneOS before
    shipping a release that sends its users there.
  - **Checked by hand on 2026-12-19:** a macOS update check through
    update.vanadium.app got Google's answer (CRLSet and the Mac arm64
    Widevine), and dl.vanadium.app served the first kilobyte of each file
    under all three path forms the answer uses. In the first built app
    (159), a fresh profile checked exactly the nine allowed components
    through the proxy, and all eight downloadable ones installed from
    dl.vanadium.app once the background downloader was out.
- **The record:** `macos/components.toml` gives the decision and the
  reason for all 38 components and the 3 installers without a fixed key.
  `tantalum-build components` finds the components in the checkout (from
  each installer's key hash) and fails while one has no decision, a listed
  one is gone, or the patch's list differs from the record. Run it after
  every move to a new Chromium version. A test checks the patch against
  the record without a checkout.

### On-device translation

On by default: Settings > Tantalum > "Translate pages on this Mac"
(`TantalumOnDeviceTranslation`). It uses Google's closed TranslateKit
engine, on two conditions: translation stays on the Mac, and turning it off
removes the model.

- **Using it:** the page menu's Translate item and the page context
  menu's "Translate to …" translate the page into the browser's language,
  and the same items show the original again. The first translation from
  a language downloads its pack; later ones work offline.
- **What stays on the Mac:** the page's text. It goes from Chrome's
  translate isolated world (so the page's scripts can't see the copy) to
  the OnDeviceTranslator in a utility process whose macOS sandbox
  (`on_device_translation.sb`, `deny default`, no network rule) cannot
  open a connection. Results are written back as text, never as HTML.
- **What leaves it:** the first time translation needs the engine
  (21 MB) or a language pack (78 MB for French to English), one request
  for that component and its download, through GrapheneOS's Vanadium
  proxy like the security components. That reveals the user's IP address
  to the proxy, and the one component asked for to the proxy and Google.
  Background update checks never name TranslateKit or a pack
  (`withhold-translation-packs-from-update-checks.patch`), so the server
  is not told which languages are installed; the cost is that packs
  don't update by themselves, and switching translation off and on
  fetches them afresh. Unlike Widevine's, these downloads use the proxy:
  they are opt-in, and privacy comes first here. The GrapheneOS
  request draft mentions them.
- **Turning it off:** at the next start the browser clears TranslateKit's
  prefs and deletes `<profile>/TranslateKit/lib` and `.../models`; the
  update service's next check drops their cached downloads, since the
  allowlist then refuses them. Turning it on again downloads them again
  on first use.
- **Websites:** the Translator API (`window.Translator`) is off on macOS
  (`translator_api_allowed` defaults to false), so a site can't make the
  browser download packs or probe which are installed. Google's own
  translate bubble needs a Google API key Tantalum doesn't have, so it
  never offered to send pages to Google.
- **Page language:** CLD3, built into the renderer, detects it
  (`detect-page-languages-offline.patch`). Chromium's TFLite detector
  would need a model from Google's Optimization Guide service, whose
  downloads Vanadium 0120 turns off.
- **Limits:** only the main frame is translated (not iframes), the menu
  item keeps its "Translate to …" label on a translated page, and a page
  whose language CLD3 can't tell is left alone.
- **Checks:** `macos/tests/page_translator.mjs` runs the patch's page
  scripts in a real page with a stand-in translator.
  `macos/tests/on_device_translation.mjs` downloads the engine and a
  French pack, translates, checks the translation process's sandbox and
  that it has no connections, checks no pack came straight from Google,
  then turns the switch off and checks the files and prefs are gone.
  `macos/tests/translation_update_checks.mjs` points the component
  updater at a local server and checks that background checks never name
  TranslateKit or a pack, and that asking for a translator still requests
  the engine.

### Checking a build: `tantalum-build netlog`

The browser executable runs without the launcher here, because the launcher,
like the Linux one, drops `--log-net-log` from its arguments.

```sh
P=$(mktemp -d)
"work/dist/Tantalum.app/Contents/MacOS/Tantalum Browser" \
  --user-data-dir="$P" --log-net-log="$P/net.json"
# leave it idle a few minutes, open a page or two, quit
$B netlog "$P/net.json"
```

It lists every host named in a request, DNS lookup or connection, and fails
on any Google host not explained in `macos/netlog-allow.toml`. Every entry
there needs a reason; today it holds only the component update hosts. A log
cut off by a crash is read up to its last whole event.

The checker was tried on a real log, not only on test files: stock Google
Chrome 159.0.8154.113 with a fresh headless profile loading example.com. It found every
host and flagged six Google ones (`accounts.google.com`,
`clients2.google.com`, `clients2.googleusercontent.com`,
`clientservices.googleapis.com`, `www.google.com`, `www.gstatic.com`), each
of which Trivalent's patches switch off. It also showed component downloads
coming from `edgedl.me.gvt1.com`, which the allowlist covers.

## Ad and tracker blocking

Trivalent turns Chromium's subresource filter on for every site (Vanadium's
`enable-subresource-filter-on-all-sites` patch). The filter blocks nothing
without rules, and on Linux the rules come from a separate package,
[secureblue/trivalent-subresource-filter](https://github.com/secureblue/trivalent-subresource-filter).
That package compiles a set of filter lists (EasyList, EasyPrivacy, Fanboy's
Annoyance List, the Adblock Warning Removal List and regional lists) with
Chromium's `ruleset_converter`. A launcher hook then copies the result into
the profile.

The macOS build does the same work in `tantalum-build filters`:

- **Lists:** `macos/filters.toml` names 77 lists, 71 of them shipped.
  - **On by default: 26.** These are the Linux package's lists, less the
    two left out for licences (below). The step fetches the Linux package's
    `copr_script.sh` at the commit pinned in `filters.toml`, and fails
    unless the two name the same lists in the same order. A user who
    changes nothing blocks with exactly what Linux blocks with.
  - **Off by default: 45 more**, marked `macos_only`, for users to turn on:
    - security: URLhaus, AdGuard's phishing list, uBlock Origin's badware
      list, Dandelion Sprout's anti-malware list;
    - ads: uBlock Origin's filters and unbreak list, AdGuard Base and
      Mobile;
    - privacy: uBlock Origin's privacy and LAN-intrusion lists, AdGuard
      Tracking Protection, Fanboy's Anti-Facebook;
    - annoyances (16): cookie notices, pop-ups, newsletters, notifications,
      social widgets, chat and AI widgets, from uBlock Origin, AdGuard,
      EasyList and Fanboy;
    - regional (41 with the default ones): AdGuard's Russian, German,
      Spanish/Portuguese, Turkish, French, Ukrainian and Chinese lists, and
      the community lists for Albania, Estonia, Finland, Greece, Hungary,
      Iceland, North Macedonia, Persian, Romania, Slovenia, Thailand and
      Korea.
- **Downloads:** each list comes over https only, must start like a filter
  list (not an error page), and has its SHA-256 recorded.
- **Preparing:** Chromium's `ruleset_converter` treats every line starting
  with `!` as a comment, so it ignores the `!#include` and `!#if` lines that
  uBlock Origin's and AdGuard's lists rely on. Without help it would compile
  some lists half empty, and compile rules meant for other browsers.
  `filters` resolves them first (`crates/build/src/filterprep.rs`):
  - `!#include` is followed one level deep, and only to a file over https in
    the same directory as the list. The included file's URL and SHA-256 go
    into the notice at the top of the prepared text.
  - `!#if` keeps a block only when its condition holds for Chromium
    (`env_chromium` is the only true token), and the line count dropped is
    recorded.
  - The prepared text starts with a notice that says when, from where and
    how it was prepared; the list's own header follows unchanged.
- **Shipping the lists:** `package` copies every prepared text to
  `Contents/Resources/FilterLists/<id>.txt`, about 53 MB for all 71, with
  `index.toml`, which names each one with its category, licence, source,
  default and SHA-256. It also puts `ruleset_converter` in the framework's
  `Helpers` folder, where it is signed like the other helper tools.
- **The default rules:** `filters` compiles the 26 default lists with
  `ruleset_converter` and `package` puts the result inside the signed app,
  at `Contents/Frameworks/Tantalum Framework.framework/Versions/<version>/Libraries/Subresource Filter/Unindexed Rules/`.
  The conversion stays in Chromium's C++ because its output must match
  what Chromium's indexer expects; a second parser in Rust could disagree
  with it.
  - Chromium's component installer looks for preinstalled components in the
    framework's `Libraries` directory (`FindPreinstallation` under
    `DIR_COMPONENT_PREINSTALLED`) at every start, and hands them to the
    ruleset service, which indexes them into the profile.
  - The version is the Linux package's numbering (seconds since 1970 divided
    by 4000, about 449,000 at the end of 2026), so later builds rank higher.
    Google's own ruleset component is numbered in the tens.
  - The code signature seals the rules.
- **Licences:** shipping a list, or rules compiled from it, distributes it.
  Every shipped list must name a licence in `macos/filters.toml`. `package`
  writes each list's title, URL, version, SHA-256 and licence to the
  component's `LICENSE` file and to
  `Contents/Resources/Licenses/FILTER_LISTS.txt`.
  - Most lists are GPL-3.0, CC BY-SA, CC BY or the Dandelicence, which allow
    redistribution with credit and a link.
  - Left out, with the reason recorded in `filters.toml`:
    - no licence in the list or its repository, so no permission to
      redistribute: the Bulgarian list, RuAdList and its counters list
      (all three on Linux's list), Peter Lowe's list and CERT.PL's warning
      list;
    - a licence the app can't meet: the Polish filters are CC BY-NC-SA 4.0,
      which would bind everyone who passes the app on to non-commercial use.
- `package` refuses to build an app without the rules, the lists, the
  index, or a list whose SHA-256 differs from the index.

`filters --download-only` downloads, prepares and checks the lists without
a build.

### Choosing lists

Each list has a switch in Tantalum Control (above), which saves the choice
in `~/Library/Application Support/Tantalum/launcher-settings.toml` as
`filter_lists`, listing only the lists that differ from their default.

The launcher applies the choice before it starts the browser
(`crates/launcher/src/filters.rs`):

- With no choices, it removes any compiled copy from the profile, and
  Chromium uses the rules in the app.
- With choices, it checks each chosen list's SHA-256 against the index, runs
  the app's `ruleset_converter` on them, and writes the result into the
  profile at `Subresource Filter/Unindexed Rules/<version>/` (inside the
  `--user-data-dir` when one is given). A stamp file records the app's
  rules version and the lists, so the next start reuses it unless either
  changes.
- **The version it writes** is the app's version with `.1` or `.2` added,
  alternating with each change. Chromium uses a profile copy only when its
  version is higher than the app's, and re-indexes only when the version
  changes. The macOS build never asks Google's update server about this
  component, so the number stays on the Mac (see
  [Component updates](#component-updates)). Were it ever sent, it would
  reveal only that the lists were changed, never which.
- **While Trivalent runs** it changes nothing (it checks the profile's
  `SingletonLock`) and says the choice applies at the next start.
- **Problems are warnings:** an unknown list id is skipped with a warning.
  A list whose SHA-256 is wrong, or a failed conversion, writes nothing:
  the browser starts with the rules it had (the app's, or the last
  compile), and the launcher prints why.

**What it does not do:**

- Element hiding: Chromium 159's converter compiles `##` rules into the
  ruleset (`style_rule_indexer`), and Trivalent raises their limits
  (`increase-style-filter-limits.patch`), but nothing in Blink 159 asks for
  those selectors yet, so `##` rules hide nothing.
- Rules the converter can't express: it drops a rule with any option it
  doesn't support (`$redirect`, `$removeparam`, `$csp`, scriptlets and
  others) and logs a line for each. Lists written for uBlock Origin and
  AdGuard lose more rules this way than EasyList does.
- Scriptlets and other script injection, which is why it cannot block
  YouTube's in-player ads (Trivalent's FAQ page says the same).
- Updates between releases: the lists change only when a new app is built.

## Unsafe code

Every crate root, test, example and binary in `crates/` starts with
`#![forbid(unsafe_code)]`. The workspace also sets `unsafe_code = "forbid"`,
and every crate inherits the workspace lints.
`crates/patchset/tests/workspace_policy.rs` fails if a crate leaves the
workspace lints, if a Rust file lacks the attribute, or if our source uses
unsafe code or lowers the `unsafe_code` lint, however it is spaced
(`unsafe{`, `unsafe` and its block on separate lines, `#[unsafe(...)]`,
`allow( unsafe_code )`). The compiler's `forbid` already rejects all of
these; the test catches them before a build does, and in files a build
might skip.

One deliberate exception lives in the browser itself. New self-contained
pieces, such as parsers and the mouse-gesture reader, are written in Rust in
`chrome/browser/tantalum_rust/` rather than in C++. C++ calls them through one
cxx bridge (`bridge.rs`), and that module alone carries
`#[allow(unsafe_code)]`, for the glue cxx generates. The crate root denies
unsafe code and every logic module forbids it.
`crates/patchset/tests/in_browser_rust.rs` fails if any patch writes
`unsafe` in a Rust file, allows it anywhere but on the bridge, or sets
`allow_unsafe` in another BUILD.gn. It also runs each module's own tests.

This covers our code only. Dependencies contain unsafe code: GPUI talks to
Metal and AppKit, `rustix` makes system calls, and the standard library does
both. Chromium itself is C++. The ban keeps memory-unsafe code out of the
parts this repository writes; it does not make the browser memory-safe.

## Toolchain and dependencies

- **One Rust release.** `rust-toolchain.toml` pins Rust 1.100.1 with clippy
  and rustfmt, for CI and for local builds alike. Before it, CI took that
  day's stable and local builds ran on nightly. Raise it on purpose.
  `crates/patchset/tests/supply_chain.rs` fails if it names a channel
  instead of a release, or if CI installs `stable` again.
- **Known advisories.** CI's `dependencies` job runs osv-scanner on
  `Cargo.lock` and fails on any advisory, except those `osv-scanner.toml`
  accepts. Each accepted one needs a reason and a date to look again, and
  the test checks both. Two are accepted today, both unmaintained crates
  deep in GPUI and used only by Tantalum Control: `paste` (a build-time
  macro used by the AV1 encoder) and `ttf-parser` (reads the system fonts
  the window draws with). On 2026-12-18 these were the only two advisories in
  the 612 crates. The scanner exits non-zero without the file and once an
  entry's date has passed; both were checked.

## Licences

What applies:

- **The browser** is Chromium changed by Trivalent's and Vanadium's patches.
  The repository's `LICENSE` makes Trivalent GPL-2.0-only, with the
  exceptions in its three notes. Chromium's own components keep their
  licences, which Chromium lists at `chrome://credits`.
- **Vanadium's patches** are copyright GrapheneOS, GPL-2.0-only with the same
  kind of exceptions. Their licence files sit in `patches/third_party/vanadium`
  as copies of Vanadium's, which `vanadium --write` keeps identical. The
  macOS-only copies in `patches/macos/vanadium` are unchanged files from
  Vanadium, and their README names those licence files; a test fails if it
  names one that does not exist. A Vanadium patch Trivalent changed keeps
  upstream's marker for that, the `modified-` prefix, and the sync never
  overwrites one.
- **The Rust crates** in `crates/` are Apache-2.0 (`license` in
  `Cargo.toml`), the licence Trivalent's own patches and scripts carry in
  their headers. `LICENSE.Apache-2.0-note` is what lets Apache-2.0 code and
  the GPL-2.0 patches be combined.
- **The crates they use**: every package in `Cargo.lock`, for every platform
  and dependency kind, must have an SPDX expression that offers a permissive
  licence or MPL-2.0. MPL-2.0's secondary-licence clause names GPL-2.0.
  `crates/build/tests/licenses.rs` fails on anything else, such as a
  GPL-3.0 or AGPL crate. On 2026-12-18 all 612 passed; three are MPL-2.0
  (`cbindgen`, `dwrote`, `option-ext`), and none of those is linked into the
  launcher.

What ships: `package` writes `Contents/Resources/Licenses/` into the app
before signing it, so the signature seals it, and `verify` fails if any of
it is missing:

| File                   | What it is                                                                                                                                                                                                               |
| ---------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------ |
| `Trivalent/LICENSE*`   | The repository's `LICENSE`, `LICENSE.GPL-2.0` and the three notes with its exceptions                                                                                                                                    |
| `Vanadium/LICENSE*`    | The same set from Vanadium                                                                                                                                                                                               |
| `THIRD_PARTY_RUST.txt` | Each crate linked into the launcher on `aarch64-apple-darwin`, with its expression and the text of each licence file it ships. Proc-macros and build-only crates are left out; they are not shipped                      |
| `SOURCE.txt`           | The GPL-2.0 section 3 pointer: the commit `compile` built, a repository that has it (a remote whose branch contains it, or `--source-url`), the Chromium version compiled, and the Vanadium commit the patches came from |

Before distributing an app:

- Push the compiled commit to a repository you control, before `package`.
  `origin` is secureblue/Trivalent, which the commits on this branch are not
  in. `package` refuses until some remote has the commit.
- Keep that commit available for as long as the app is distributed.

Tantalum Control is not packaged. If it ever ships, it needs its own
notices, which `licenses::notices` can make for `tantalum-control`. On
macOS it links 284 third-party crates (measured 2026-12-18). All of them pass
the policy, but they include the ICU4X crates under Unicode-3.0 and one
MPL-2.0 crate (`option-ext`). Both licences ask for their notice, and MPL-2.0
also asks that recipients be told where its source is.

## Checked on the first build

Chromium 159.0.8154.112, built with the Command Line Tools on an M4 Pro Mac
running macOS 27.4, packaged with an ad hoc signature, on 2026-12-19:

- **It compiles with the Command Line Tools**, against SDK 27.3 rather than
  Chromium's pinned 27.0, with no Xcode: 71,000 build steps, after four
  macOS compile errors in Trivalent's Linux-only code were fixed.
- **It runs** under the hardened runtime with `dyld-ro`, guard objects
  (Enhanced Security version 2) and memory tagging in soft mode (inactive on
  this M4): a fresh profile browsed for minutes without a crash.
- **No JIT in the GPU process.** With SwiftShader left out, Chromium runs the
  GPU process in the plain helper (`CHILD_NORMAL` in `gpu_process_host.cc`),
  not the GPU one; the plain helper has no `allow-jit`, and pages render.
- **The network service is sandboxed**: it is launched with
  `--service-sandbox-type=network`.
- **Ad and tracker blocking works**: on example.com, five well-known ad and
  tracker scripts inserted by the test were each blocked by the subresource
  filter (googlesyndication, Google Tag Manager, DoubleClick, Twitter's and
  Facebook's pixels), while jQuery from a CDN, the control, loaded. The
  ruleset came from the 26 default lists, which Chromium's
  `ruleset_converter` accepted; 1,739 of their rules were skipped for
  options Chromium cannot express, most of them options valid only in
  allow rules.
- **Network and search**: see "Privacy: what talks to Google" above.
- **Disk**: the checkout with one official build takes 33 GiB (the build
  output 12 GiB), not the 150 GiB estimated before; the Rust build folders
  add about 20 GiB.

## Not verified yet

- what compiling ANGLE's internal Metal shaders at GPU process start costs
  (Command Line Tools builds have no Metal compiler; Xcode builds still
  precompile them). It works: pages render;
- that `fetch`'s dependency check catches a broken dependency: it compares
  `gclient revinfo --actual` with the DEPS pins, but was written after the
  broken LiteRT checkout was repaired, so the case where `--actual` fails
  has not run;
- the GPU process's memory-tagging profile: since it runs in the plain
  helper (above), it gets the plain helper's entitlements, without the
  `no-tagged-receive` the GPU profile adds. Giving the plain helper that key
  would also give it to the network and storage services; that needs an M5
  Mac to test;
- a Developer ID signature: only ad hoc signing has run, so library
  validation with a Team ID, notarization and stapling are untried;
- how macOS 26 and later draw the icon: `brand` writes `app.icns`, and
  `use-own-icon-not-chromium-catalog.patch` stops bundling Chromium's
  precompiled asset catalog (`Assets.car`) and drops `CFBundleIconName`,
  which made macOS show Chromium's icon. Without a catalog, which only
  Xcode's `actool` compiles, macOS may draw `app.icns` inside its standard
  frame. `package` refuses a bundle that still carries a catalog or that
  key;
- Chromium's logo inside the browser's own pages (the Settings sidebar and
  header, the welcome and sign-in pages): about 20 inline SVGs and images
  that `brand` does not replace yet, as in Trivalent on Linux;
- memory tagging, which needs an M5 Mac;
- the Rust JPEG, ICO and chunked-transfer decoders on real pages: their
  compatibility and speed against the C++ ones;
- what `-fstack-protector-strong` and `-fwrapv` cost in binary size and speed
  (Speedometer and JetStream against a build without them);
- the launcher's compile of the lists into the profile: only run against a
  stand-in converter in tests, never Chromium's, and how long it takes with
  many lists on at first start after a change;
- how many rules each of the other 45 lists loses to the converter;
- the privacy table above over a longer session than three minutes, and
  with user actions (sign-in prompts, extensions, PDFs, downloads).

## Things found while porting

- **Patch order depends on the locale.** The spec sorts patches with a shell
  glob, whose order depends on the locale's collation. Two Vanadium patches
  (`modified-Restriction-…` and `modified-block-…`) swap places between the C
  and UTF-8 locales. They change different files, so the result is the same
  either way, and a test checks that this stays true for every pair whose
  order depends on the locale.
- **BSD `patch` is silent about fuzz and offsets.** Without `--verbose` it
  prints only `patching file …`, even when a hunk applied 500 lines away or
  with two context lines ignored. A first count of offsets on 159 came out as
  zero for that reason; a synthetic file with one shifted and one stale hunk
  showed it, and the real count is 136 offsets and 21 fuzzed hunks. The Rust
  applier reports both itself.
- **One hunk is one line short.** The last hunk of
  `trivalent/branding/trivalent-data-dir.patch` declares one more context line
  than it contains, because a trailing blank line was stripped. GNU `patch`
  accepts it; the parser pads the hunk the same way and records that it did.
- **Missing final newlines.** Two patches (Vanadium 0104 and
  `search-config-improvements.patch`) contain `\ No newline at end of file`
  markers. The parser keeps them, and the BSD `patch` test fails if they are
  dropped.
- **Git LFS breaks the checkout, and gclient hides it.** `third_party/litert`
  marks its Android prebuilts for Git LFS, but chromium.googlesource.com
  serves no LFS objects (HTTP 405), and Chromium's bots don't install
  git-lfs. Where `git lfs install` configured the filter globally, that
  checkout fails: with `git-lfs: command not found` if it is not on the
  `PATH`, and with the 405 if it is. An earlier version of this guide said
  to install git-lfs; that only changed the error. Worse, gclient keeps the
  half-made repository, and later syncs skip it and report success; the
  first compile then stops on a missing LiteRT header. `tantalum-build` now
  runs depot_tools with `filter.lfs.process` empty and `filter.lfs.required`
  false (an empty `process` also overrides `smudge` and `clean`), so the
  pointer files stay as they are on the bots. `fetch`, `rebase` and
  `compile` also compare `gclient revinfo --actual` with the DEPS pins and
  stop if a git dependency is off its pinned commit.
- **A Chromium shorthand hid a feature change.** Some files declare local
  aliases for feature states (`ENABLED`, `DISABLED`, `enable_if(cond)` in
  `omnibox_features.cc`). The catalog only knew the long
  `FEATURE_*_BY_DEFAULT` spellings, so it missed Trivalent's own
  `kStarterPackExpansion` change. It now reads both.
- **gitiles throttles bursts.** A few hundred quick file requests got an
  occasional answer that was not the file. `preview` waits 150 ms between
  requests, retries with growing waits, and caches every file per version.
