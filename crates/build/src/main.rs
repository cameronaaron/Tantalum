//! `tantalum-build`: build Trivalent for macOS. Run `tantalum-build --help`.
#![forbid(unsafe_code)]

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};

use clap::{Parser, Subcommand, ValueEnum};
use tantalum_build::doctor::DevTools;
use tantalum_build::rebase::{self, Progress, Rebase};
use tantalum_build::snapshot::Snapshots;
use tantalum_build::{Layout, apply, doctor, fetch, filters, gitiles, guard, licenses, package, preview};
use tantalum_macos::entitlements::{MemoryTagging, Policy, RendererJit};
use tantalum_macos::{BUNDLE_ID, bundle, gn};
use tantalum_patchset::Catalog;

#[derive(Parser, Debug)]
#[command(version, about = "Build Tantalum for macOS")]
struct Cli {
    /// Work directory for depot_tools, the Chromium checkout and output.
    /// Put it on a disk with room (see `doctor`).
    #[arg(long, global = true, default_value = "work")]
    work: PathBuf,
    /// This repository (defaults to the one this tool was built from).
    #[arg(long, global = true)]
    repo: Option<PathBuf>,
    /// `fetch` and `compile` stop if free space in the work directory falls below this.
    #[arg(long, global = true, default_value_t = guard::DEFAULT_FLOOR_GIB)]
    min_free_gib: u64,
    #[command(subcommand)]
    step: Step,
}

#[derive(Clone, Copy, Debug, ValueEnum)]
enum Jit {
    /// Renderer may JIT (needed for Trivalent's per-site JIT setting).
    Allow,
    /// No process may JIT: every site is jitless.
    Forbid,
}

#[derive(Clone, Copy, Debug, ValueEnum)]
enum Toolchain {
    /// Xcode if `xcode-select` points at it, else the Command Line Tools.
    Auto,
    /// Full Xcode.
    Xcode,
    /// The Command Line Tools, through a stand-in for Xcode in the source tree.
    CommandLineTools,
}

#[derive(Clone, Copy, Debug, ValueEnum)]
enum Tagging {
    /// No hardware memory tagging.
    Off,
    /// Tag; a mismatch records a simulated crash (Safari's setting).
    Soft,
    /// Tag; a mismatch kills the process.
    Enforce,
}

#[derive(Subcommand, Debug)]
enum Step {
    /// Check Xcode, disk space and tools.
    Doctor,
    /// Compare the Vanadium patches (patches/third_party/vanadium,
    /// patches/macos/vanadium and its args.gn) with GrapheneOS/Vanadium, and
    /// list the Vanadium patches neither carries. Writes only with --write.
    Vanadium {
        /// Revision of GrapheneOS/Vanadium to fetch into work/vanadium.
        /// "series" (the default) is Vanadium's release tag for the Chromium
        /// version the series targets (macos/chromium-version.txt), e.g.
        /// 159.0.8154.112.0; "main" is Vanadium's tip, which may already
        /// target a newer Chromium.
        #[arg(long, default_value = "series")]
        rev: String,
        /// Use this Vanadium checkout instead of fetching.
        #[arg(long, conflicts_with = "rev")]
        from: Option<PathBuf>,
        /// Copy updated patches, delete removed ones, refresh args.gn and the
        /// recorded commit, and rename paths in macos/patches.toml.
        #[arg(long)]
        write: bool,
        /// Also list every Vanadium patch not carried that only changes Android code.
        #[arg(long)]
        all: bool,
        /// Let --write take patches from a revision other than Vanadium's
        /// release for the series' Chromium version.
        #[arg(long, requires = "write")]
        any_version: bool,
    },
    /// Regenerate macos/features.toml from patches/ (or check it with --check).
    Catalog {
        #[arg(long)]
        check: bool,
    },
    /// Clone depot_tools and check out Chromium at a release tag.
    Fetch {
        /// "series": the version the patches target (macos/chromium-version.txt);
        /// "trivalent": the version the Linux build packages now; "mac-stable" or
        /// "mac-beta": the newest macOS stable or beta (may be ahead; see `rebase`);
        /// or an exact version such as 159.0.8154.112.
        #[arg(long, default_value = "series")]
        version: String,
    },
    /// Apply the macOS patch series (resumable), recording each patch's before
    /// and after images for `rebase`.
    Patch {
        /// Context lines a hunk may drop from each end to match (fuzz), as
        /// `patch -F`. Every use is listed. The default, 0, accepts exact
        /// context only; `refresh` fixes patches that need more.
        #[arg(long, default_value_t = 0)]
        max_fuzz: u8,
        /// Undo the patches the checkout records as applied, using the images
        /// `patch` saved, and stop. Needed when the series changed in a way
        /// that is not new patches at its end. Run `patch` and `brand` after.
        #[arg(long)]
        reset: bool,
        /// Undo the recorded series, apply the current one and `brand`, then
        /// give each file whose bytes came out the same its old mtime back, so
        /// the next `compile` rebuilds only what changed. For a patch added or
        /// changed mid-series, as when fixing a compile error.
        #[arg(long, conflicts_with = "reset")]
        reapply: bool,
    },
    /// Rewrite the context of every hunk that only applies with fuzz, so the
    /// series applies exactly. Works on the files the series touches at one
    /// version, fetched like `preview` does; needs no checkout.
    Refresh {
        /// "series", "trivalent" or an exact version.
        #[arg(long, default_value = "series")]
        version: String,
        /// Rewrite the patch files; without it, only list what would change.
        #[arg(long)]
        write: bool,
        /// Fail if any hunk needs fuzz (for CI); writes nothing.
        #[arg(long, conflicts_with = "write")]
        check: bool,
    },
    /// List the features upstream turns on for macOS but not for Linux in the
    /// checkout, and fail unless each is reviewed in
    /// macos/mac-only-features.toml and every "off" one is turned off by a
    /// macOS patch. Run it after `fetch` or `rebase` to a new version.
    MacFeatures,
    /// Check that every component in the checkout has a decision in
    /// macos/components.toml, and that the patch lets update exactly the
    /// allowed ones. Run it after `fetch` or `rebase` to a new version.
    Components,
    /// Move the patched checkout to another Chromium version, replaying every
    /// patch as a three-way merge (as Vanadium rebases onto each release).
    /// Writes the moved series to work/rebase/<version>/patches.
    Rebase {
        /// "mac-stable", "mac-beta", "series", "trivalent" or an exact version.
        #[arg(long, required_unless_present_any = ["resume", "abort"], conflicts_with_all = ["resume", "abort"])]
        to: Option<String>,
        /// Continue after resolving the conflicts of a paused rebase.
        #[arg(long = "continue", conflicts_with = "abort")]
        resume: bool,
        /// Abandon a paused rebase, restoring the files it touched.
        #[arg(long)]
        abort: bool,
    },
    /// Without a checkout: fetch only the files the series touches, at two
    /// versions, and show how the series would move (every conflict in one run).
    Preview {
        /// The version the series applies to: "series", "trivalent" or an exact version.
        #[arg(long, default_value = "series")]
        from: String,
        /// "mac-stable", "mac-beta" or an exact version.
        #[arg(long)]
        to: String,
        /// As for `patch`: fuzz allowed when applying to the base version.
        #[arg(long, default_value_t = 0)]
        max_fuzz: u8,
    },
    /// Rebrand strings, fix macOS identifiers, install logos and app.icns.
    Brand,
    /// Write args.gn and run `gn gen`.
    Gn {
        #[arg(long)]
        experimental_cfi: bool,
        #[arg(long)]
        no_proprietary_codecs: bool,
        #[arg(long)]
        debug_symbols: bool,
        /// Apple developer tools to build with.
        #[arg(long, value_enum, default_value = "auto")]
        toolchain: Toolchain,
    },
    /// Build the `chrome` target, and the `ruleset_converter` that `filters`
    /// compiles the blocking rules with, with autoninja.
    Compile {
        /// Keep building past failures (`-k 0`), so one run lists every
        /// independent compile error instead of stopping at the first.
        #[arg(long)]
        keep_going: bool,
    },
    /// Download the filter lists in macos/filters.toml, check them against the
    /// Linux build's and their licences, and compile them with
    /// `ruleset_converter` into the ad and tracker blocking rules `package`
    /// puts in the app.
    Filters {
        /// Download and check the lists only; needs no build.
        #[arg(long)]
        download_only: bool,
    },
    /// List the hosts in a Chromium NetLog (from `--log-net-log`) and fail
    /// on any Google host that macos/netlog-allow.toml does not explain.
    Netlog {
        /// The NetLog JSON file.
        file: PathBuf,
    },
    /// Install the launcher, sign with the hardened runtime, verify, make a .dmg.
    Package {
        /// Signing identity; "-" signs ad hoc (local use only).
        #[arg(long, default_value = "-")]
        identity: String,
        #[arg(long, value_enum, default_value = "allow")]
        renderer_jit: Jit,
        /// Hardware memory tagging on Apple M5 and later (no effect before).
        #[arg(long, value_enum, default_value = "soft")]
        memory_tagging: Tagging,
        /// EXPERIMENTAL: Apple's Mach IPC restrictions. Today the kernel kills
        /// every helper under them; see "Plan: turning Mach IPC restrictions on"
        /// in docs/MACOS.md.
        #[arg(long)]
        mach_ipc_restrictions: bool,
        /// The launcher binary (defaults to the one next to this tool).
        #[arg(long)]
        launcher: Option<PathBuf>,
        #[arg(long)]
        no_dmg: bool,
        /// The repository that holds the compiled commit, as SOURCE.txt in the
        /// app will name it. Defaults to a remote with a branch containing it.
        #[arg(long)]
        source_url: Option<String>,
        /// Package even if the compiled commit may not be the app's source
        /// (uncommitted or later changes, or a commit no remote has).
        /// SOURCE.txt then says why, and that the app must not be distributed.
        #[arg(long)]
        allow_dirty: bool,
        /// The update build number recorded in the app (0: a development
        /// build, which any release replaces).
        #[arg(long, default_value_t = 0)]
        build: u64,
        /// The folder to write Tantalum.app and the .dmg into (default:
        /// work/dist). Packaging refuses to replace an app that is running.
        #[arg(long)]
        dist: Option<PathBuf>,
    },
    /// Make and publish signed updates (see `tantalum_launcher::update`).
    Release {
        #[command(subcommand)]
        action: ReleaseAction,
    },
}

#[derive(Subcommand, Debug)]
enum ReleaseAction {
    /// Create the release-signing key, once, and write its public half to
    /// macos/update-public-key.txt for the apps to trust.
    Keygen,
    /// Write macos/update-keys/*.pem from macos/update-public-key.txt, for
    /// checking releases with `openssl pkeyutl`.
    PemKeys,
    /// Check a downloaded release (manifest.json, its signature and the disk
    /// image in DIR) exactly as an installed app would, then its signed
    /// SHA512SUMS.
    Verify {
        /// Folder holding the release's assets.
        dir: PathBuf,
    },
    /// Package the compiled app with the next version and build number, sign
    /// its manifest and SHA512SUMS, tag the commit with a signed tag named
    /// for the version, and publish it as a release of the repository.
    Publish {
        /// What changed, shown in the release.
        #[arg(long, default_value = "")]
        notes: String,
        /// Signing identity; "-" signs ad hoc.
        #[arg(long, default_value = "-")]
        identity: String,
        /// Package here instead of `<work>/dist`, e.g. while a copy there is open.
        #[arg(long)]
        dist: Option<PathBuf>,
    },
}

type Result<T = ()> = std::result::Result<T, String>;

fn sh(cmd: &mut Command) -> Result {
    eprintln!("+ {cmd:?}");
    let status = cmd.status().map_err(|e| format!("{:?}: {e}", cmd.get_program()))?;
    if status.success() { Ok(()) } else { Err(format!("{:?} exited with {status}", cmd.get_program())) }
}

/// Like [`sh`], but stops the command if the work disk runs low.
fn sh_guarded(l: &Layout, floor_gib: u64, cmd: &mut Command) -> Result {
    eprintln!("+ {cmd:?}");
    guard::run_with_floor(cmd, &l.work, floor_gib, std::time::Duration::from_secs(15), doctor::free_bytes)
        .map_err(|e| e.to_string())
}

fn capture(cmd: &mut Command) -> Result<String> {
    let out = cmd.output().map_err(|e| format!("{:?}: {e}", cmd.get_program()))?;
    if !out.status.success() {
        return Err(format!(
            "{:?} exited with {}: {}",
            cmd.get_program(),
            out.status,
            String::from_utf8_lossy(&out.stderr)
        ));
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

fn doctor_step(l: &Layout) -> Result {
    let checks = doctor::run(&l.work, &l.depot_tools());
    for c in &checks {
        println!("{} {:<12} {}", if c.ok { "ok  " } else { "FAIL" }, c.name, c.detail);
    }
    if checks.iter().any(|c| !c.ok && c.name != "depot_tools") {
        Err("environment is not ready".into())
    } else {
        Ok(())
    }
}

fn catalog_step(l: &Layout, check: bool) -> Result {
    let patches = tantalum_patchset::load(&l.patches()).map_err(|e| e.to_string())?;
    let text = Catalog::from_patches(&patches).to_toml();
    let path = l.repo.join("macos/features.toml");
    let current = fs::read_to_string(&path).unwrap_or_default();
    if check {
        return if current == text { Ok(()) } else { Err(format!("{} is stale", path.display())) };
    }
    fs::write(&path, text).map_err(|e| format!("{}: {e}", path.display()))?;
    println!("wrote {}", path.display());
    Ok(())
}

/// The commit of `version`'s tag in an existing `src`, fetching just that tag
/// first when it is missing; `None` for a fresh checkout. See
/// [`fetch::sync_args`] for why gclient must be given the hash.
fn pin_src(l: &Layout, version: &str, floor_gib: u64) -> Result<Option<String>> {
    if !l.src().join(".git").exists() {
        return Ok(None);
    }
    let rev = |l: &Layout| {
        Command::new("git")
            .arg("-C")
            .arg(l.src())
            .args(["rev-parse", "--verify", "--quiet", &format!("refs/tags/{version}^{{commit}}")])
            .output()
            .ok()
            .filter(|o| o.status.success())
            .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_owned())
    };
    if let Some(commit) = rev(l) {
        return Ok(Some(commit));
    }
    let args = fetch::tag_fetch_args(version).map_err(|e| e.to_string())?;
    sh_guarded(l, floor_gib, Command::new("git").arg("-C").arg(l.src()).args(args))?;
    rev(l).map(Some).ok_or_else(|| format!("fetched tag {version}, but src still has no commit for it"))
}

fn fetch_step(l: &Layout, version: &str, floor_gib: u64) -> Result {
    fs::create_dir_all(&l.work).map_err(|e| format!("{}: {e}", l.work.display()))?;
    if !l.depot_tools().join("gclient").is_file() {
        sh(Command::new("git").args(["clone", "--depth", "1", fetch::DEPOT_TOOLS_URL]).arg(l.depot_tools()))?;
    }
    let ahead = matches!(fetch::Source::parse(version), Ok(fetch::Source::MacStable | fetch::Source::MacBeta));
    let version = resolve_version(l, version)?;
    if ahead {
        eprintln!(
            "note: this may be ahead of the version Trivalent's patches target; if `patch` fails, fetch `trivalent`, patch, then `rebase --to` this version"
        );
    }
    eprintln!("Chromium {version}");
    fs::create_dir_all(l.checkout()).map_err(|e| e.to_string())?;
    let gclient = fetch::gclient_file(&version).map_err(|e| e.to_string())?;
    fs::write(l.checkout().join(".gclient"), gclient).map_err(|e| e.to_string())?;
    sh_guarded(
        l,
        floor_gib,
        Command::new("gclient")
            .args(fetch::sync_args(&version, pin_src(l, &version, floor_gib)?.as_deref()).map_err(|e| e.to_string())?)
            .current_dir(l.checkout())
            .envs(l.depot_env()?),
    )?;
    sh_guarded(l, floor_gib, Command::new("gclient").arg("runhooks").current_dir(l.checkout()).envs(l.depot_env()?))?;
    verify_deps(l)?;
    fs::write(l.version_file(), &version).map_err(|e| e.to_string())
}

/// Fails unless every git dependency is at the commit DEPS pins: gclient can
/// report success with one left broken (see `fetch::mismatched_deps`).
fn verify_deps(l: &Layout) -> Result {
    let revinfo = |actual: bool| -> Result<String> {
        let mut cmd = Command::new("gclient");
        cmd.arg("revinfo").current_dir(l.checkout()).envs(l.depot_env()?);
        if actual {
            cmd.arg("--actual");
        }
        capture(&mut cmd)
    };
    let pinned = revinfo(false)?;
    let actual = revinfo(true).map_err(|e| format!("a dependency has no commit checked out: {e}"))?;
    let off = fetch::mismatched_deps(&pinned, &actual);
    if off.is_empty() {
        return Ok(());
    }
    Err(format!(
        "{} dependencies are not at the commit DEPS pins; delete each directory listed (under {}) and run `fetch` again:\n  {}",
        off.len(),
        l.checkout().display(),
        off.join("\n  ")
    ))
}

/// Lists hunks that only applied with fuzz.
fn print_fuzzed(fuzzed: &[apply::Fuzzed]) {
    if fuzzed.is_empty() {
        return;
    }
    let mut patches: Vec<&str> = fuzzed.iter().map(|f| f.patch.as_str()).collect();
    patches.dedup();
    println!(
        "{} hunks in {} patches only applied with fuzz (stale context; placed where it is unique, so not guessed):",
        fuzzed.len(),
        patches.len()
    );
    for f in fuzzed {
        let pl = &f.placement;
        println!(
            "  fuzz {}: {}: {} hunk #{} at line {} (offset {})",
            pl.fuzz, f.patch, f.file, pl.hunk, pl.line, pl.offset
        );
    }
}

/// Points at `refresh` when exact matching is what failed.
fn with_refresh_hint(e: &apply::ApplyError, max_fuzz: u8) -> String {
    use tantalum_patchset::apply::HunkError;
    match e {
        apply::ApplyError::Hunk { source: HunkError::NoMatch { .. }, .. } if max_fuzz < apply::FUZZ => format!(
            "{e}\n(stale context? `tantalum-build refresh --write` rewrites it; --max-fuzz {} applies it as is)",
            apply::FUZZ
        ),
        _ => e.to_string(),
    }
}

fn refresh_step(l: &Layout, version: &str, write: bool, check: bool) -> Result {
    let series = apply::planned_series(&l.patches()).map_err(|e| e.to_string())?;
    let version = resolve_version(l, version)?;
    let mut files = gitiles_files(l, &version)?;
    let dir = l.work.join("refresh").join(&version);
    let fuzzed = preview::fuzzed_hunks(&series, &dir, &mut files).map_err(|e| e.to_string())?;
    print_fuzzed(&fuzzed);
    if fuzzed.is_empty() {
        println!("the series applies to {version} with exact context; nothing to refresh");
        return Ok(());
    }
    if check {
        return Err(format!("{} hunks need fuzz on {version}; run `tantalum-build refresh --write`", fuzzed.len()));
    }
    if !write {
        println!("nothing written; rerun with --write to rewrite these hunks");
        return Ok(());
    }
    for p in apply::refresh_patches(&l.patches(), &fuzzed)? {
        println!("  refreshed {p}");
    }
    let again =
        preview::fuzzed_hunks(&apply::planned_series(&l.patches()).map_err(|e| e.to_string())?, &dir, &mut files)
            .map_err(|e| e.to_string())?;
    if !again.is_empty() {
        return Err(format!("{} hunks still need fuzz after refreshing; this is a bug", again.len()));
    }
    println!("the series now applies to {version} with exact context");
    Ok(())
}

fn patch_step(l: &Layout, max_fuzz: u8) -> Result {
    l.require_checkout()?;
    let series = apply::planned_series(&l.patches()).map_err(|e| e.to_string())?;
    let total = series.len();
    let snapshots = Snapshots::new(l.snapshots(&l.current_version()?));
    let applied =
        apply::apply_series(apply::Applier::Rust { max_fuzz }, &l.src(), &series, Some(&snapshots), |i, p| {
            eprintln!("[{}/{total}] {}", i + 1, p.path);
        })
        .map_err(|e| with_refresh_hint(&e, max_fuzz))?;
    print_fuzzed(&applied.fuzzed);
    println!("applied {} patches ({total} in the macOS series)", applied.count);
    Ok(())
}

fn reset_step(l: &Layout) -> Result {
    l.require_checkout()?;
    let snapshots = Snapshots::new(l.snapshots(&l.current_version()?));
    let n = rebase::reset_series(&snapshots, &l.patches(), &l.src()).map_err(|e| e.to_string())?;
    println!("restored {n} files to their unpatched state; run `patch`, then `brand`");
    Ok(())
}

fn reapply_step(l: &Layout, max_fuzz: u8) -> Result {
    l.require_checkout()?;
    let series = apply::planned_series(&l.patches()).map_err(|e| e.to_string())?;
    let stamp = fs::read_to_string(l.src().join(apply::STAMP)).unwrap_or_default();
    let known = apply::known_patches(&l.patches()).map_err(|e| e.to_string())?;
    let snapshots = Snapshots::new(l.snapshots(&l.current_version()?));
    let recorded = rebase::recorded_patches(&stamp, &known, &snapshots).map_err(|e| e.to_string())?;
    let rels = recorded.iter().chain(&series).flat_map(|p| p.touches.iter().cloned()).collect();
    let before = tantalum_build::times::capture(&l.src(), &rels).map_err(|e| e.to_string())?;
    reset_step(l)?;
    patch_step(l, max_fuzz)?;
    brand_step(l)?;
    let kept = before.restore_unchanged().map_err(|e| e.to_string())?;
    println!("kept the old mtime of {kept} files whose bytes came out the same");
    Ok(())
}

fn resolve_version(l: &Layout, spec: &str) -> Result<String> {
    let source = fetch::Source::parse(spec).map_err(|e| e.to_string())?;
    let answer = match source.url() {
        Some(url) => Some(capture(Command::new("/usr/bin/curl").args(["-fsSL", "--proto", "=https", url]))?),
        None if source == fetch::Source::Series => {
            let path = l.series_version_file();
            Some(fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))?)
        }
        None => None,
    };
    source.resolve(answer.as_deref()).map_err(|e| e.to_string())
}

fn rebase_step(l: &Layout, to: Option<&str>, resume: bool, abort: bool, floor_gib: u64) -> Result {
    let series = apply::planned_series(&l.patches()).map_err(|e| e.to_string())?;
    let (from, target) = if let Some(spec) = to {
        if l.rebase_marker().is_file() {
            return Err("a rebase is already paused; use --continue or --abort".into());
        }
        l.require_checkout()?;
        let from = l.current_version()?;
        let base = Snapshots::new(l.snapshots(&from));
        let have = base.complete_prefix(&series).map_err(|e| e.to_string())?;
        if have < series.len() {
            return Err(format!(
                "{from} has images for {have} of {} patches; run `tantalum-build patch` first",
                series.len()
            ));
        }
        let target = resolve_version(l, spec)?;
        if target == from {
            return Err(format!("the checkout is already at {target}"));
        }
        eprintln!("moving the series from Chromium {from} to {target}");
        let n = rebase::restore_pristine(&base, &series, &l.src()).map_err(|e| e.to_string())?;
        eprintln!("restored {n} patched files to {from}'s content");
        let stamp = l.src().join(apply::STAMP);
        if stamp.is_file() {
            fs::remove_file(&stamp).map_err(|e| e.to_string())?;
        }
        let gclient = fetch::gclient_file(&target).map_err(|e| e.to_string())?;
        fs::write(l.checkout().join(".gclient"), gclient).map_err(|e| e.to_string())?;
        sh_guarded(
            l,
            floor_gib,
            Command::new("gclient")
                .args(
                    fetch::resync_args(&target, pin_src(l, &target, floor_gib)?.as_deref())
                        .map_err(|e| e.to_string())?,
                )
                .current_dir(l.checkout())
                .envs(l.depot_env()?),
        )?;
        sh_guarded(
            l,
            floor_gib,
            Command::new("gclient").arg("runhooks").current_dir(l.checkout()).envs(l.depot_env()?),
        )?;
        verify_deps(l)?;
        fs::write(l.version_file(), &target).map_err(|e| e.to_string())?;
        let fresh = l.snapshots(&target);
        if fresh.exists() {
            fs::remove_dir_all(&fresh).map_err(|e| e.to_string())?;
        }
        fs::write(l.rebase_marker(), format!("{from} {target}")).map_err(|e| e.to_string())?;
        (from, target)
    } else {
        let marker = fs::read_to_string(l.rebase_marker()).map_err(|_| "no rebase is paused".to_string())?;
        let (from, target) = marker.trim().split_once(' ').ok_or("unreadable rebase marker")?;
        (from.to_owned(), target.to_owned())
    };

    let base = Snapshots::new(l.snapshots(&from));
    let moved = Snapshots::new(l.snapshots(&target));
    let dir = l.rebase_dir(&target);
    let (out, state) = (dir.join("patches"), dir.join("state"));
    let patches = l.patches();
    let src = l.src();
    let job = Rebase {
        series: &series,
        snapshots: &base,
        patches_dir: &patches,
        src: &src,
        out: &out,
        state: &state,
        target: &moved,
        on_conflict: rebase::OnConflict::Pause,
    };
    if abort {
        let n = job.abort().map_err(|e| e.to_string())?;
        fs::remove_file(l.rebase_marker()).map_err(|e| e.to_string())?;
        println!("abandoned the rebase to {target}; restored {n} files to {target}'s own content");
        println!("the checkout is at {target} without patches; `rebase --to` or `patch` from here");
        return Ok(());
    }
    let progress = if resume { job.resume() } else { job.start() }.map_err(|e| e.to_string())?;
    match progress {
        Progress::Done(report) => {
            let stamp: String = series.iter().map(|p| apply::stamp_line(p) + "\n").collect();
            fs::write(l.src().join(apply::STAMP), stamp).map_err(|e| e.to_string())?;
            fs::remove_file(l.rebase_marker()).map_err(|e| e.to_string())?;
            print_report(&report);
            println!("the checkout is at {target} with the series applied; continue with `brand`");
            println!("moved series: {}", out.display());
            Ok(())
        }
        Progress::Paused { index, patch, conflicts, report } => {
            print_report(&report);
            println!("\npaused at patch {}/{}: {patch}", index + 1, series.len());
            for c in &conflicts {
                let what = match c.kind {
                    rebase::ConflictKind::Text(0) => "the patch deletes it, but upstream changed it".to_owned(),
                    rebase::ConflictKind::Text(n) => format!("{n} conflict region(s), marked in the file"),
                    rebase::ConflictKind::RemovedUpstream => "no longer exists upstream (moved or deleted)".into(),
                    rebase::ConflictKind::ExistsUpstream => "the patch creates it, but upstream has it now".into(),
                };
                println!("  {}: {what}", l.src().join(&c.file).display());
            }
            println!(
                "edit those files to the result the patch should have, then run `tantalum-build rebase --continue`"
            );
            Err("rebase paused on conflicts".into())
        }
    }
}

/// A file source for one Chromium version, from gitiles, cached under work/gitiles/<version>.
fn gitiles_files(
    l: &Layout,
    version: &str,
) -> Result<impl FnMut(&str) -> std::result::Result<Option<Vec<u8>>, String>> {
    let cache = l.work.join("gitiles").join(version);
    let deps_url = gitiles::file_url(version, &Default::default(), "DEPS");
    let deps_text = gitiles::fetch(&deps_url).map_err(|e| e.to_string())?.ok_or(format!("no DEPS at {version}"))?;
    let deps = gitiles::parse_deps(&String::from_utf8_lossy(&deps_text)).map_err(|e| e.to_string())?;
    let version = version.to_owned();
    let mut n = 0usize;
    Ok(move |file: &str| {
        let (hit, gone) = (cache.join("files").join(file), cache.join("absent").join(file));
        if gone.is_file() {
            return Ok(None);
        }
        if let Ok(bytes) = fs::read(&hit) {
            return Ok(Some(bytes));
        }
        n += 1;
        if n.is_multiple_of(25) {
            eprintln!("  {version}: {n} files fetched");
        }
        let got = gitiles::fetch(&gitiles::file_url(&version, &deps, file)).map_err(|e| e.to_string())?;
        let path = if got.is_some() { &hit } else { &gone };
        tantalum_build::snapshot::write_opt(path, Some(got.as_deref().unwrap_or_default()))
            .map_err(|e| e.to_string())?;
        Ok(got)
    })
}

/// Fetches one revision of Vanadium, shallowly, into work/vanadium.
/// Returns the checkout and its commit and commit date.
fn fetch_vanadium(l: &Layout, rev: &str) -> std::result::Result<(PathBuf, String, String), String> {
    use tantalum_build::vanadium::{REPO_URL, check_revision};
    let rev = check_revision(rev).map_err(|e| e.to_string())?;
    let dir = l.work.join("vanadium");
    fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    if !dir.join(".git").is_dir() {
        sh(Command::new("git").arg("init").arg("-q").current_dir(&dir))?;
    }
    sh(Command::new("git").args(["fetch", "-q", "--depth", "1", REPO_URL, rev]).current_dir(&dir))?;
    sh(Command::new("git").args(["checkout", "-q", "--detach", "FETCH_HEAD"]).current_dir(&dir))?;
    let (commit, date) = head_commit(&dir).ok_or("could not read the fetched commit")?;
    Ok((dir, commit, date))
}

/// The checked-out commit and its date, if `dir` is a git checkout.
fn head_commit(dir: &Path) -> Option<(String, String)> {
    let out = Command::new("git").args(["log", "-1", "--format=%H %cs", "HEAD"]).current_dir(dir).output().ok()?;
    let line = String::from_utf8_lossy(&out.stdout).trim().to_owned();
    let (commit, date) = line.split_once(' ')?;
    (out.status.success() && commit.len() == 40).then(|| (commit.to_owned(), date.to_owned()))
}

fn vanadium_step(l: &Layout, rev: &str, from: Option<&Path>, write: bool, all: bool, any_version: bool) -> Result {
    use tantalum_build::vanadium::{self, Group};
    let tag;
    let rev = if rev == "series" || rev == "trivalent" {
        tag = format!("refs/tags/{}.0", resolve_version(l, rev)?);
        &tag
    } else {
        rev
    };
    if write && !any_version {
        let series = resolve_version(l, "series")?;
        vanadium::check_write_revision(from.is_none().then_some(rev), &series)?;
    }
    let (upstream, commit) = match from {
        Some(dir) => (dir.to_path_buf(), head_commit(dir)),
        None => {
            let (dir, commit, date) = fetch_vanadium(l, rev)?;
            println!("Vanadium {commit} ({date})");
            (dir, Some((commit, date)))
        }
    };
    let plan = vanadium::plan(&upstream, &l.patches()).map_err(|e| e.to_string())?;
    for u in &plan.updates {
        let change =
            if u.same_changes { "moved (same changes; context, index or line numbers only)" } else { "changed" };
        let what = match (u.from == u.to, u.content_changed) {
            (true, _) => change.to_owned(),
            (false, false) => format!("renumbered to {}", u.to),
            (false, true) => format!("{change}, renumbered to {}", u.to),
        };
        println!("  update {}/{}: {what}", u.group.dir(), u.from);
    }
    for (g, name) in &plan.removals {
        println!("  remove {}/{name}: Vanadium no longer has it", g.dir());
    }
    if plan.args_gn_changed {
        println!("  update {}/args.gn", Group::Macos.dir());
    }
    for name in &plan.licenses_changed {
        println!("  update {}/{name}", Group::ThirdParty.dir());
    }
    let (android, review): (Vec<_>, Vec<_>) = plan.not_carried.iter().partition(|c| c.android_only);
    println!(
        "{} unchanged, {} to update, {} to remove; {} Vanadium patches not carried: {} change only Android code, {} to review:",
        plan.unchanged,
        plan.updates.len() + usize::from(plan.args_gn_changed) + plan.licenses_changed.len(),
        plan.removals.len(),
        plan.not_carried.len(),
        android.len(),
        review.len()
    );
    for c in review.iter().chain(if all { android.iter() } else { [].iter() }) {
        println!("  {}{}: {}", if c.android_only { "(Android) " } else { "" }, c.name, c.subject);
    }
    if !write {
        println!("nothing written; rerun with --write to apply the updates and removals");
        return Ok(());
    }
    let manifest_path = l.repo.join("macos/patches.toml");
    let manifest = fs::read_to_string(&manifest_path).map_err(|e| format!("{}: {e}", manifest_path.display()))?;
    let manifest = vanadium::write(&plan, &upstream, &l.patches(), &manifest).map_err(|e| e.to_string())?;
    fs::write(&manifest_path, manifest).map_err(|e| format!("{}: {e}", manifest_path.display()))?;
    match commit {
        Some((commit, date)) => {
            let readme = l.patches().join(Group::Macos.dir()).join("README.md");
            let text = fs::read_to_string(&readme).map_err(|e| format!("{}: {e}", readme.display()))?;
            let text = vanadium::stamp_commit(&text, &readme.display().to_string(), &commit, &date)
                .map_err(|e| e.to_string())?;
            fs::write(&readme, text).map_err(|e| format!("{}: {e}", readme.display()))?;
        }
        None => println!("--from: no commit known; update the commit in {}/README.md by hand", Group::Macos.dir()),
    }
    println!("written; now run `tantalum-build catalog` and `cargo test`, which check the result");
    Ok(())
}

fn preview_step(l: &Layout, from: &str, to: &str, max_fuzz: u8) -> Result {
    let series = apply::planned_series(&l.patches()).map_err(|e| e.to_string())?;
    let (from, to) = (resolve_version(l, from)?, resolve_version(l, to)?);
    eprintln!("previewing the series moving from Chromium {from} to {to} ({} files)", preview::touched(&series).len());
    let mut base = gitiles_files(l, &from)?;
    let mut target = gitiles_files(l, &to)?;
    let dirs = preview::PreviewDirs { root: l.work.join("preview").join(format!("{from}-to-{to}")) };
    let how = apply::Applier::Rust { max_fuzz };
    let (report, fuzzed) =
        preview::run(&series, &l.patches(), &dirs, how, &mut base, &mut target).map_err(|e| e.to_string())?;
    print_fuzzed(&fuzzed);
    print_report(&report);
    for (p, files) in &report.conflicts {
        println!("  needs a person: {p}: {}", files.join(", "));
    }
    println!("moved series (conflicts settled toward the patch; check them): {}", dirs.patches().display());
    Ok(())
}

fn print_report(report: &rebase::Report) {
    use rebase::Outcome;
    let count = |o: Outcome| report.patches.iter().filter(|(_, x)| *x == o).count();
    println!(
        "{} patches: {} unchanged, {} merged, {} resolved by hand, {} already upstream (dropped), {} conflicted",
        report.patches.len(),
        count(Outcome::Unchanged),
        count(Outcome::Merged),
        count(Outcome::Resolved),
        count(Outcome::Upstreamed),
        count(Outcome::Conflicted)
    );
    for (p, o) in &report.patches {
        if matches!(o, Outcome::Merged | Outcome::Upstreamed) {
            println!("  {o:?}: {p}");
        }
    }
}

fn brand_step(l: &Layout) -> Result {
    l.require_checkout()?;
    let src = l.src();
    let changed = tantalum_branding::strings::rebrand_tree(&src).map_err(|e| e.to_string())?;
    println!("rebranded strings in {changed} files");
    for edit in tantalum_branding::macos::apply_all(&src).map_err(|e| e.to_string())? {
        println!("{}: {}", edit.path, edit.why);
    }
    let svg = l.repo.join(tantalum_branding::icons::LOGO_SVG);
    tantalum_branding::icons::write_logos(&svg, &src).map_err(|e| e.to_string())?;
    tantalum_branding::icons::write_webui_dark_logo(&svg, &src).map_err(|e| e.to_string())?;
    tantalum_branding::icons::write_icns(&svg, &src.join(tantalum_branding::icons::MAC_ICNS))
        .map_err(|e| e.to_string())?;
    println!(
        "installed logos, {} and {}",
        tantalum_branding::icons::WEBUI_DARK_LOGO,
        tantalum_branding::icons::MAC_ICNS
    );
    Ok(())
}

fn gn_step(l: &Layout, mut opts: gn::Options, toolchain: Toolchain) -> Result {
    l.require_checkout()?;
    let developer_dir = capture(Command::new("/usr/bin/xcode-select").arg("-p")).ok();
    let use_clt = match toolchain {
        Toolchain::Xcode => false,
        Toolchain::CommandLineTools => true,
        Toolchain::Auto => {
            doctor::choose_dev_tools(developer_dir.as_deref().map(str::trim)) == DevTools::CommandLineTools
        }
    };
    if use_clt {
        let clt = Path::new(tantalum_macos::toolchain::DEFAULT_CLT);
        let sdk = tantalum_macos::toolchain::find_sdk(clt).map_err(|e| e.to_string())?;
        let shim = l.src().join(tantalum_macos::toolchain::SHIM_IN_SRC);
        tantalum_macos::toolchain::install_shim(&shim, clt, &sdk).map_err(|e| e.to_string())?;
        eprintln!(
            "building with the Command Line Tools (macOS SDK {} {}) through {}",
            sdk.version,
            sdk.build,
            shim.display()
        );
        opts.command_line_tools = Some(sdk);
    }
    let out = l.out();
    fs::create_dir_all(&out).map_err(|e| e.to_string())?;
    fs::write(out.join("args.gn"), gn::render(&gn::args(&opts))).map_err(|e| e.to_string())?;
    sh(Command::new("gn").arg("gen").arg(Layout::out_rel()).current_dir(l.src()).envs(l.depot_env()?))?;
    if use_clt { check_shim_paths(&out) } else { Ok(()) }
}

/// Fails if a build step names a tool or file the shim lacks: the Command
/// Line Tools do not ship everything Xcode does, and such a step would
/// otherwise fail hours into `compile`.
fn check_shim_paths(out: &Path) -> Result {
    let mut missing = std::collections::BTreeSet::new();
    let mut stack = vec![out.to_path_buf()];
    while let Some(dir) = stack.pop() {
        for entry in fs::read_dir(&dir).map_err(|e| format!("{}: {e}", dir.display()))? {
            let path = entry.map_err(|e| e.to_string())?.path();
            if path.is_dir() {
                stack.push(path);
            } else if path.extension().is_some_and(|x| x == "ninja") {
                let text = fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))?;
                let names = tantalum_macos::toolchain::missing_shim_paths(&text, |p| out.join(p).exists());
                missing.extend(names.into_iter().map(|p| format!("{p} (in {})", path.display())));
            }
        }
    }
    if missing.is_empty() {
        return Ok(());
    }
    Err(format!(
        "the build names {} paths the Command Line Tools shim lacks; those steps need Xcode or a change that avoids them:\n  {}",
        missing.len(),
        missing.into_iter().collect::<Vec<_>>().join("\n  ")
    ))
}

/// What `compile` builds: the browser, and the converter `filters` runs.
const COMPILE_TARGETS: [&str; 2] = ["chrome", "ruleset_converter"];

fn compile_step(l: &Layout, floor_gib: u64, keep_going: bool) -> Result {
    l.require_checkout()?;
    verify_deps(l)?;
    // Recorded before compiling, so a later edit cannot be credited to it.
    let built = built_from_now(l)?;
    sh_guarded(
        l,
        floor_gib,
        Command::new("autoninja")
            .arg("-C")
            .arg(Layout::out_rel())
            .args(if keep_going { &["-k", "0"][..] } else { &[] })
            .args(COMPILE_TARGETS)
            .current_dir(l.src())
            .envs(l.depot_env()?),
    )?;
    fs::write(l.built_from_file(), built.to_text()).map_err(|e| format!("{}: {e}", l.built_from_file().display()))
}

/// Downloads `url` to `to` over https only, failing on any HTTP error.
fn download(url: &str, to: &Path) -> Result {
    let out = Command::new("/usr/bin/curl")
        .args(["-fsSL", "--proto", "=https", "--proto-redir", "=https", "--retry", "3", "--max-time", "300", "-o"])
        .arg(to)
        .arg(url)
        .output()
        .map_err(|e| format!("curl: {e}"))?;
    std::thread::sleep(gitiles::PACE);
    if out.status.success() { Ok(()) } else { Err(format!("{url}: {}", String::from_utf8_lossy(&out.stderr).trim())) }
}

fn filters_step(l: &Layout, download_only: bool) -> Result {
    use tantalum_build::filterprep;
    use tantalum_build::filters::{self, Fetched};
    let path = l.repo.join(filters::CONFIG);
    let text = fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))?;
    let config = filters::parse_config(&text).map_err(|e| e.to_string())?;
    let converter = l.out().join("ruleset_converter");
    if !download_only && !converter.is_file() {
        return Err(format!(
            "{} is not built; run `tantalum-build compile` first, or pass --download-only",
            converter.display()
        ));
    }
    let dir = l.filters_dir();
    let (downloads, lists) = (dir.join("downloads"), l.filters_lists());
    for d in [&downloads, &lists] {
        if d.exists() {
            fs::remove_dir_all(d).map_err(|e| format!("{}: {e}", d.display()))?;
        }
        fs::create_dir_all(d).map_err(|e| format!("{}: {e}", d.display()))?;
    }
    let script = downloads.join("copr_script.sh");
    download(&config.script_url().map_err(|e| e.to_string())?, &script)?;
    let script = fs::read_to_string(&script).map_err(|e| format!("{}: {e}", script.display()))?;
    filters::check_upstream(&config, &filters::upstream_lists(&script).map_err(|e| e.to_string())?)
        .map_err(|e| e.to_string())?;
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_err(|e| e.to_string())?;
    let mut fetched = Vec::new();
    let mut prepared_lists = Vec::new();
    let mut inputs = Vec::new();
    for (i, list) in config.included().enumerate() {
        let original = downloads.join(format!("{}.txt", list.id));
        download(&list.url, &original)?;
        let body = fs::read(&original).map_err(|e| format!("{}: {e}", original.display()))?;
        if !filters::looks_like_filter_list(&body) {
            return Err(format!("{} did not answer with a filter list", list.url));
        }
        let include = downloads.join("include.tmp");
        let mut fetch = |url: &str| -> std::result::Result<Vec<u8>, String> {
            download(url, &include)?;
            let bytes = fs::read(&include).map_err(|e| format!("{}: {e}", include.display()))?;
            if !filters::looks_like_list_text(&bytes) {
                return Err(format!("{url} did not answer with filter list text"));
            }
            Ok(bytes)
        };
        let prepared = filterprep::prepare(&String::from_utf8_lossy(&body), &list.url, now.as_secs(), &mut fetch)
            .map_err(|e| format!("{}: {e}", list.url))?;
        let _ = fs::remove_file(&include);
        let file = lists.join(format!("{}.txt", list.id));
        fs::write(&file, &prepared.text).map_err(|e| format!("{}: {e}", file.display()))?;
        prepared_lists.push((list, filterprep::sha256(prepared.text.as_bytes())));
        let f = Fetched::new(list, &body);
        println!(
            "  {:02} {} {:>9} bytes  {}  {}{}",
            i + 1,
            if list.default { "on " } else { "off" },
            f.bytes,
            &f.sha256[..12],
            f.header.title.as_deref().unwrap_or(&list.name),
            match (prepared.includes.len(), prepared.dropped) {
                (0, 0) => String::new(),
                (n, d) => format!("  ({n} includes, {d} lines for other platforms dropped)"),
            }
        );
        fetched.push(f);
        if list.default {
            inputs.push(file);
        }
    }
    let version = filters::version(now.as_secs());
    let index = filters::index(&version, &prepared_lists).to_toml()?;
    fs::write(lists.join(filters::INDEX_FILE), index).map_err(|e| format!("{}: {e}", lists.display()))?;
    filters::check_lists(&lists).map_err(|e| e.to_string())?;
    let left_out: Vec<_> = config.lists.iter().filter(|l| !l.include).collect();
    for l in &left_out {
        println!("  left out: {} ({})", l.url, l.reason.as_deref().unwrap_or(""));
    }
    if download_only {
        println!("{} lists downloaded and prepared into {}", fetched.len(), lists.display());
        return Ok(());
    }
    let mut joined = std::ffi::OsString::new();
    for (i, p) in inputs.iter().enumerate() {
        if p.to_string_lossy().contains(',') {
            return Err(format!("{}: ruleset_converter splits its inputs at commas", p.display()));
        }
        if i > 0 {
            joined.push(",");
        }
        joined.push(p);
    }
    let rules_path = dir.join("rules.unindexed");
    let mut input_files = std::ffi::OsString::from("--input_files=");
    input_files.push(&joined);
    let mut output_file = std::ffi::OsString::from("--output_file=");
    output_file.push(&rules_path);
    sh(Command::new(&converter)
        .args(["--input_format=filter-list", "--output_format=unindexed-ruleset"])
        .arg(input_files)
        .arg(output_file))?;
    let rules = fs::read(&rules_path).map_err(|e| format!("{}: {e}", rules_path.display()))?;
    let notices = filters::notices(&config.source, &version, &fetched, &left_out);
    filters::write_component(&l.filters_component(), &rules, &version, &notices).map_err(|e| e.to_string())?;
    println!("wrote {} (version {version}, {} bytes of rules)", l.filters_component().display(), rules.len());
    Ok(())
}

fn netlog_step(l: &Layout, file: &Path) -> Result {
    use tantalum_build::netlog;
    let path = l.repo.join(netlog::ALLOWLIST);
    let allow = netlog::parse_allowlist(&fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))?)
        .map_err(|e| e.to_string())?;
    let text = fs::read_to_string(file).map_err(|e| format!("{}: {e}", file.display()))?;
    let log = netlog::parse(&text).map_err(|e| format!("{}: {e}", file.display()))?;
    let seen = netlog::judge(&netlog::hosts(&log), &allow);
    for s in &seen {
        let mark = match (s.google, &s.allowed_by) {
            (true, Some(_)) => "google, allowed",
            (true, None) => "GOOGLE, NOT ALLOWED",
            (false, _) => "",
        };
        println!("  {:>5}  {:<50} {mark}", s.events, s.host);
    }
    let bad = netlog::unexplained(&seen);
    println!("{} hosts; {} Google hosts not in {}", seen.len(), bad.len(), netlog::ALLOWLIST);
    if bad.is_empty() {
        Ok(())
    } else {
        Err(format!(
            "unexplained connections to Google: {}",
            bad.iter().map(|s| s.host.as_str()).collect::<Vec<_>>().join(", ")
        ))
    }
}

fn components_step(l: &Layout) -> Result {
    use tantalum_build::components::{self, Decision, Scan};
    l.require_checkout()?;
    let src = l.src();
    let read = |rel: &str| fs::read(src.join(rel)).map(|b| String::from_utf8_lossy(&b).into_owned());
    let listing = capture(Command::new("git").args(["grep", "-l", "GetHash("]).current_dir(&src))?;
    let mut lookup = |constant: &str| -> Vec<(String, String)> {
        let Ok(files) =
            capture(Command::new("git").args(["grep", "-l", "-w", constant, "--", "*.h", "*.cc"]).current_dir(&src))
        else {
            return Vec::new();
        };
        files.lines().filter(|f| components::wanted(f)).filter_map(|f| Some((f.to_owned(), read(f).ok()?))).collect()
    };
    let mut scan = Scan::default();
    for rel in listing.lines().filter(|p| components::wanted(p)) {
        let text = read(rel).map_err(|e| format!("{rel}: {e}"))?;
        components::scan(rel, &text, &mut lookup, &mut scan);
    }
    let path = l.repo.join(components::REVIEWED);
    let text = fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))?;
    let reviewed = components::parse_reviewed(&text).map_err(|e| e.to_string())?;
    let patch = components::read_patches(&l.repo.join("patches"))?;
    let disagreements = components::check_patch(&reviewed, &components::allowlist(&patch));
    let c = components::compare(&scan, &reviewed);
    println!("{} components with a fixed key, {} installers without one", scan.found.len(), scan.keyless.len());
    for f in &scan.found {
        let decision = reviewed.components.get(&f.id).map_or("UNREVIEWED", |r| match r.decision {
            Decision::Allow => "allow",
            Decision::Deny => "deny",
            Decision::Switch => "switch",
        });
        let name = reviewed.components.get(&f.id).map_or(f.constant.as_str(), |r| r.name.as_str());
        println!("  {decision:<10} {} {name} ({})", f.id, f.file);
    }
    for f in &scan.keyless {
        let state = if reviewed.keyless.contains_key(f) { "deny" } else { "UNREVIEWED" };
        println!("  {state:<10} {f} (no fixed key)");
    }
    for id in &c.stale {
        println!("  stale      {id}: in {} but no longer in the checkout", components::REVIEWED);
    }
    for f in &c.stale_keyless {
        println!("  stale      {f}: in {} but no longer an installer", components::REVIEWED);
    }
    for d in &disagreements {
        println!("  patch      {d}");
    }
    let problems =
        c.unreviewed.len() + c.stale.len() + c.unreviewed_keyless.len() + c.stale_keyless.len() + disagreements.len();
    if problems == 0 {
        println!("every component has a decision, and the patch matches them");
        Ok(())
    } else {
        Err(format!("{problems} components need a decision in {}, or the patch needs updating", components::REVIEWED))
    }
}

fn mac_features_step(l: &Layout) -> Result {
    use tantalum_build::mac_features::{self, Scan};
    l.require_checkout()?;
    let src = l.src();
    let listing = capture(Command::new("git").args(["grep", "-l", "BASE_FEATURE("]).current_dir(&src))?;
    let mut scan = Scan::default();
    for rel in listing.lines().filter(|p| mac_features::wanted(p)) {
        let text = fs::read(src.join(rel)).map_err(|e| format!("{rel}: {e}"))?;
        mac_features::scan(rel, &String::from_utf8_lossy(&text), &mut scan);
    }
    let path = l.repo.join("macos/mac-only-features.toml");
    let text = fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))?;
    let reviewed = mac_features::parse_reviewed(&text).map_err(|e| e.to_string())?;
    let (unreviewed, stale) = mac_features::compare(&scan.mac_only, &reviewed);
    let off_not_patched = mac_features::off_without_patch(&reviewed, tantalum_patchset::EMBEDDED_CATALOG)?;
    println!(
        "{} conditional feature definitions read; {} on for macOS and off for Linux",
        scan.conditional,
        scan.mac_only.len()
    );
    for f in &scan.mac_only {
        let decision = reviewed.get(&f.name).map_or("UNREVIEWED", |r| r.decision.as_str());
        println!("  {decision:<10} {} ({})", f.name, f.file);
    }
    for (f, why) in &scan.unreadable {
        println!("  unreadable {} ({}): {why}", f.name, f.file);
    }
    for name in &stale {
        println!("  stale      {name}: listed in macos/mac-only-features.toml but no longer on only for macOS");
    }
    for name in &off_not_patched {
        println!("  unpatched  {name}: decision \"off\" but no macOS patch turns it off");
    }
    let problems = unreviewed.len() + stale.len() + scan.unreadable.len() + off_not_patched.len();
    if problems == 0 {
        Ok(())
    } else {
        Err(format!("{problems} to review; update macos/mac-only-features.toml (and add a macOS patch for \"off\")"))
    }
}

/// What decides the build: the patches, the crates that write the build
/// settings and the launcher, and the build files.
const BUILD_INPUTS: &[&str] = &["patches", "macos", "crates", "build", "Cargo.toml", "Cargo.lock"];

fn git(l: &Layout, args: &[&str]) -> Result<String> {
    capture(Command::new("git").args(args).current_dir(&l.repo))
}

/// Whether the build inputs have uncommitted or untracked changes.
fn inputs_uncommitted(l: &Layout) -> Result<bool> {
    let mut args = vec!["status", "--porcelain", "--untracked-files=normal", "--"];
    args.extend(BUILD_INPUTS);
    Ok(!git(l, &args)?.trim().is_empty())
}

fn built_from_now(l: &Layout) -> Result<licenses::BuiltFrom> {
    let version = l.src().join("chrome/VERSION");
    let text = fs::read_to_string(&version).map_err(|e| format!("{}: {e}", version.display()))?;
    Ok(licenses::BuiltFrom {
        commit: git(l, &["rev-parse", "HEAD"])?.trim().to_owned(),
        dirty: inputs_uncommitted(l)?,
        chromium_version: licenses::chrome_version(&text)
            .ok_or_else(|| format!("{}: unreadable", version.display()))?,
    })
}

/// Where the source of this build is: the commit `compile` recorded, a
/// remote that has it, the Chromium version and the Vanadium release.
fn build_source(l: &Layout, source_url: Option<String>, allow_dirty: bool) -> Result<licenses::Source> {
    let path = l.built_from_file();
    let text = fs::read_to_string(&path).map_err(|e| format!("{}: {e}; run `compile` first", path.display()))?;
    let built = licenses::BuiltFrom::parse(&text).ok_or_else(|| format!("{}: unreadable", path.display()))?;

    let mut diff = vec!["diff", "--name-only", built.commit.as_str(), "--"];
    diff.extend(BUILD_INPUTS);
    let inputs_changed = !git(l, &diff)?.trim().is_empty() || inputs_uncommitted(l)?;

    let mut remotes_with_commit = Vec::new();
    let branches = git(l, &["branch", "-r", "--contains", &built.commit, "--format=%(refname:short)"])?;
    let mut names: Vec<&str> = branches.lines().filter_map(|b| b.trim().split('/').next()).collect();
    names.dedup();
    for name in names.into_iter().filter(|n| !n.is_empty()) {
        let url = licenses::browsable_url(&git(l, &["remote", "get-url", name])?);
        if !remotes_with_commit.contains(&url) {
            remotes_with_commit.push(url);
        }
    }
    let facts = licenses::Facts { built, inputs_changed, remotes_with_commit, source_url, allow_dirty };
    let (repo_url, not_for_distribution) = licenses::provenance(&facts)?;

    let readme = l.patches().join("macos/vanadium/README.md");
    let readme = fs::read_to_string(&readme).map_err(|e| format!("{}: {e}", readme.display()))?;
    Ok(licenses::Source {
        repo_url,
        commit: facts.built.commit,
        not_for_distribution,
        chromium_version: facts.built.chromium_version,
        vanadium_commit: licenses::recorded_commit(&readme)
            .ok_or("patches/macos/vanadium/README.md records no Vanadium commit")?
            .to_owned(),
    })
}

/// The launcher's third-party notices, from Cargo.lock.
fn launcher_notices(l: &Layout) -> Result<String> {
    let json = capture(
        Command::new(env!("CARGO"))
            .args(["metadata", "--format-version", "1", "--locked", "--filter-platform", "aarch64-apple-darwin"])
            .current_dir(&l.repo),
    )?;
    let crates = licenses::linked_crates(&json, "tantalum-launcher").map_err(|e| e.to_string())?;
    licenses::notices("tantalum-launcher", &crates).map_err(|e| e.to_string())
}

/// What `package` makes, beyond the compiled browser.
struct PackageOptions<'a> {
    identity: &'a str,
    policy: Policy,
    launcher: Option<PathBuf>,
    make_dmg: bool,
    source_url: Option<String>,
    allow_dirty: bool,
    /// The update build number recorded in the app.
    build: u64,
    /// The output folder; `None` is work/dist.
    dist: Option<PathBuf>,
}

fn package_step(l: &Layout, o: PackageOptions<'_>) -> Result {
    let PackageOptions { identity, ref policy, launcher, make_dmg, source_url, allow_dirty, build, dist } = o;
    let dist = match dist {
        Some(d) if d.is_absolute() => d,
        Some(d) => std::env::current_dir().map_err(|e| e.to_string())?.join(d),
        None => l.dist(),
    };
    let app = dist.join("Tantalum.app");
    // First: copying over a running app replaces files under it mid-session.
    let running = package::running_from(&app).map_err(|e| e.to_string())?;
    if !running.is_empty() {
        let pids: Vec<String> = running.iter().map(u32::to_string).collect();
        return Err(format!(
            "{} is running (pid {}); quit it, or package elsewhere with --dist",
            app.display(),
            pids.join(", ")
        ));
    }
    let launcher = match launcher {
        Some(p) => p,
        None => std::env::current_exe().map_err(|e| e.to_string())?.with_file_name("tantalum-launcher"),
    };
    if !launcher.is_file() {
        return Err(format!("{} not found; `cargo build --release -p tantalum-launcher` first", launcher.display()));
    }
    let embeds = bundle::LAUNCHER_EMBEDS
        .map(|rel| fs::read(l.repo.join(rel)).map(|b| (rel, b)).map_err(|e| format!("{rel}: {e}")));
    let embeds = embeds.into_iter().collect::<Result<Vec<_>>>()?;
    let embeds: Vec<(&str, &[u8])> = embeds.iter().map(|(n, b)| (*n, b.as_slice())).collect();
    bundle::check_launcher_embeds(&launcher, &embeds).map_err(|e| e.to_string())?;
    // Before anything is copied, so a refusal leaves nothing half-made.
    let source = build_source(l, source_url, allow_dirty)?;
    if let Some(why) = &source.not_for_distribution {
        eprintln!("warning: this app is marked not for distribution: {why}");
    }
    let notices = launcher_notices(l)?;
    let built = l.out().join("Tantalum.app");
    fs::create_dir_all(&dist).map_err(|e| e.to_string())?;
    package::copy_tree(&built, &app).map_err(|e| e.to_string())?;
    bundle::edit_info_plist(&app.join("Contents/Info.plist"), BUNDLE_ID).map_err(|e| e.to_string())?;
    bundle::check_icon(&app).map_err(|e| e.to_string())?;
    bundle::check_identity(&app).map_err(|e| e.to_string())?;
    bundle::install_launcher(&app, &launcher).map_err(|e| e.to_string())?;
    // Before signing, so the signature seals them.
    licenses::write_into_app(&app, &l.repo, &notices, &source).map_err(|e| e.to_string())?;
    let build_file = app.join(tantalum_launcher::update::BUILD_FILE);
    fs::write(&build_file, format!("{build}\n")).map_err(|e| format!("{}: {e}", build_file.display()))?;
    let licenses_dir = app.join(licenses::DIR_IN_APP);
    let rules = filters::install_into_app(
        &app,
        &l.filters_component(),
        &l.filters_lists(),
        &l.out().join(filters::CONVERTER),
        &licenses_dir,
    )
    .map_err(|e| e.to_string())?;
    println!("blocking rules: {}", rules.display());
    package::sign(&app, identity, policy, &l.work.join("entitlements"), |m| eprintln!("{m}"))
        .map_err(|e| e.to_string())?;
    package::verify(&app, policy).map_err(|e| e.to_string())?;
    filters::check_app(&app, &licenses_dir).map_err(|e| e.to_string())?;
    // Smoke test: the browser binary starts and dyld accepts every signed library.
    let version = capture(Command::new(app.join("Contents/MacOS").join(bundle::BROWSER_EXECUTABLE)).arg("--version"))?;
    println!("{}", version.trim());
    if make_dmg {
        let dmg = dist.join("Tantalum.dmg");
        package::dmg(&app, &dmg).map_err(|e| e.to_string())?;
        println!("wrote {}", dmg.display());
    }
    println!("wrote {}", app.display());
    Ok(())
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    let repo = cli.repo.unwrap_or_else(|| PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../.."));
    let repo = repo.canonicalize().unwrap_or(repo);
    let work = if cli.work.is_absolute() { cli.work } else { repo.join(cli.work) };
    let layout = Layout::new(repo, work);
    let result = match cli.step {
        Step::Doctor => doctor_step(&layout),
        Step::Vanadium { rev, from, write, all, any_version } => {
            vanadium_step(&layout, &rev, from.as_deref(), write, all, any_version)
        }
        Step::Catalog { check } => catalog_step(&layout, check),
        Step::Fetch { version } => fetch_step(&layout, &version, cli.min_free_gib),
        Step::Patch { max_fuzz, reset, reapply } => {
            if reset {
                reset_step(&layout)
            } else if reapply {
                reapply_step(&layout, max_fuzz)
            } else {
                patch_step(&layout, max_fuzz)
            }
        }
        Step::Refresh { version, write, check } => refresh_step(&layout, &version, write, check),
        Step::MacFeatures => mac_features_step(&layout),
        Step::Components => components_step(&layout),
        Step::Rebase { to, resume, abort } => rebase_step(&layout, to.as_deref(), resume, abort, cli.min_free_gib),
        Step::Preview { from, to, max_fuzz } => preview_step(&layout, &from, &to, max_fuzz),
        Step::Brand => brand_step(&layout),
        Step::Gn { experimental_cfi, no_proprietary_codecs, debug_symbols, toolchain } => gn_step(
            &layout,
            gn::Options {
                experimental_cfi,
                proprietary_codecs: !no_proprietary_codecs,
                debug_symbols,
                ..gn::Options::default()
            },
            toolchain,
        ),
        Step::Compile { keep_going } => compile_step(&layout, cli.min_free_gib, keep_going),
        Step::Filters { download_only } => filters_step(&layout, download_only),
        Step::Netlog { file } => netlog_step(&layout, &file),
        Step::Package {
            identity,
            renderer_jit,
            memory_tagging,
            mach_ipc_restrictions,
            launcher,
            no_dmg,
            source_url,
            allow_dirty,
            build,
            dist,
        } => {
            let policy = Policy {
                renderer_jit: match renderer_jit {
                    Jit::Allow => RendererJit::Allow,
                    Jit::Forbid => RendererJit::Forbid,
                },
                memory_tagging: match memory_tagging {
                    Tagging::Off => MemoryTagging::Off,
                    Tagging::Soft => MemoryTagging::Soft,
                    Tagging::Enforce => MemoryTagging::Enforce,
                },
                mach_ipc_restrictions,
                // `package::sign` sets this from the identity itself.
                ad_hoc: identity == "-",
            };
            if policy.ad_hoc {
                eprintln!(
                    "warning: ad hoc signature: library validation is off, since an ad hoc signature has no Team ID to validate against; for local use only"
                );
            }
            package_step(
                &layout,
                PackageOptions {
                    identity: &identity,
                    policy,
                    launcher,
                    make_dmg: !no_dmg,
                    source_url,
                    allow_dirty,
                    build,
                    dist,
                },
            )
        }
        Step::Release { action: ReleaseAction::Keygen } => release_keygen_step(&layout),
        Step::Release { action: ReleaseAction::PemKeys } => release_pem_keys_step(&layout),
        Step::Release { action: ReleaseAction::Verify { dir } } => tantalum_build::release::verify_dir(&dir).map(|m| {
            println!("{} build {} ({}) verifies: {}", m.product, m.build, m.version, m.image.name);
        }),
        Step::Release { action: ReleaseAction::Publish { notes, identity, dist } } => {
            release_publish_step(&layout, &notes, &identity, dist)
        }
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("tantalum-build: {e}");
            ExitCode::FAILURE
        }
    }
}

fn release_keygen_step(l: &Layout) -> Result {
    use tantalum_build::release;
    let home = std::env::var_os("HOME").map(PathBuf::from).ok_or("HOME is not set")?;
    let path = release::key_path(&home);
    let key = release::create_key(&path)?;
    let public = l.repo.join("macos/update-public-key.txt");
    fs::write(&public, tantalum_launcher::update::public_key_text(&key))
        .map_err(|e| format!("{}: {e}", public.display()))?;
    println!("private key: {} (owner-only; back it up, never commit it)", path.display());
    println!("public key:  {} (commit it; apps built from now on trust it)", public.display());
    Ok(())
}

fn release_pem_keys_step(l: &Layout) -> Result {
    let (ml, slh) = tantalum_build::release::public_keys_pem(tantalum_launcher::update::PUBLIC_KEY)?;
    let dir = l.repo.join("macos/update-keys");
    fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    for (name, pem) in [("ml-dsa-87.pem", ml), ("slh-dsa-shake-256s.pem", slh)] {
        fs::write(dir.join(name), pem).map_err(|e| format!("{name}: {e}"))?;
    }
    println!("wrote {}", dir.display());
    Ok(())
}

fn release_publish_step(l: &Layout, notes: &str, identity: &str, dist: Option<PathBuf>) -> Result {
    use tantalum_build::release;
    use tantalum_launcher::update;
    let home = std::env::var_os("HOME").map(PathBuf::from).ok_or("HOME is not set")?;
    // The key first: no point packaging what cannot be signed.
    let key = release::read_key(&release::key_path(&home))?;
    let built_in = fs::read_to_string(l.repo.join("macos/update-public-key.txt")).map_err(|e| e.to_string())?;
    if built_in != update::public_key_text(&key) {
        return Err("the signing key does not match macos/update-public-key.txt; apps would refuse this release".into());
    }
    let listed = capture(Command::new("gh").args([
        "release",
        "list",
        "--repo",
        update::REPOSITORY,
        "--limit",
        "1000",
        "--json",
        "tagName,name",
        "--jq",
        ".[] | [.tagName, .name] | @tsv",
    ]))?;
    let published = release::parse_published(&listed);
    let build = release::next_build(&published);
    let version = release::next_version(&l.current_version()?, &published);
    // The signed tag goes to the remote the release lives on.
    let remotes = capture(Command::new("git").arg("-C").arg(&l.repo).args(["remote", "-v"]))?;
    let remote = release::remote_for(&remotes, update::REPOSITORY)
        .ok_or_else(|| format!("no git remote points at github.com/{}", update::REPOSITORY))?;
    let policy = Policy { ad_hoc: identity == "-", ..Policy::default() };
    // Never --allow-dirty: a release's commit must be its source.
    package_step(
        l,
        PackageOptions {
            identity,
            policy,
            launcher: None,
            make_dmg: true,
            source_url: None,
            allow_dirty: false,
            build,
            dist: dist.clone(),
        },
    )?;
    let out = dist.unwrap_or_else(|| l.dist());
    let commit = capture(Command::new("git").arg("-C").arg(&l.repo).args(["rev-parse", "HEAD"]))?.trim().to_owned();
    let dir = out.join(&version);
    fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let image = dir.join(format!("{}-{version}.dmg", tantalum_patchset::product::NAME));
    fs::rename(out.join(format!("{}.dmg", tantalum_patchset::product::NAME)), &image)
        .map_err(|e| format!("{}: {e}", image.display()))?;
    let codesign = Command::new("/usr/bin/codesign")
        .args(["-dvvv"])
        .arg(out.join(tantalum_patchset::product::APP_BUNDLE))
        .output()
        .map_err(|e| format!("codesign: {e}"))?;
    let cdhash = update::parse_cdhash(&String::from_utf8_lossy(&codesign.stderr))
        .ok_or("codesign printed no CDHash for the packaged app")?;
    let manifest = release::manifest(&image, build, &version, &commit, &cdhash, notes)?;
    let bytes = manifest.to_bytes().map_err(|e| e.to_string())?;
    let manifest_path = dir.join(update::MANIFEST);
    let sig_path = dir.join(update::SIGNATURE);
    fs::write(&manifest_path, &bytes).map_err(|e| e.to_string())?;
    fs::write(&sig_path, update::sign(&bytes, &key).map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
    let sums = release::checksums(&[&image, &manifest_path])?;
    let sums_path = dir.join(update::CHECKSUMS);
    let sums_sig_path = dir.join(update::CHECKSUMS_SIGNATURE);
    fs::write(&sums_path, &sums).map_err(|e| e.to_string())?;
    fs::write(&sums_sig_path, update::sign_checksums(sums.as_bytes(), &key).map_err(|e| e.to_string())?)
        .map_err(|e| e.to_string())?;
    // Check what will be published, exactly as an app and `release verify` will.
    let checked = release::verify_dir(&dir)?;
    if checked.build != build {
        return Err(format!("verified build {} where {build} was signed", checked.build));
    }
    let title = release::title(&version, build);
    // A signed tag, as Vanadium's releases are; the SSH key signs it, so the
    // post-quantum guarantee stays with the manifest.
    sh(Command::new("git").arg("-C").arg(&l.repo).args(["tag", "-s", &version, &commit, "-m", &title]))?;
    sh(Command::new("git").arg("-C").arg(&l.repo).args(["push", &remote, &format!("refs/tags/{version}")]))?;
    sh(Command::new("gh")
        .args(["release", "create", &version, "--repo", update::REPOSITORY, "--verify-tag"])
        .args(["--title", &title, "--notes", if notes.is_empty() { "No notes." } else { notes }])
        .arg(&image)
        .arg(&manifest_path)
        .arg(&sig_path)
        .arg(&sums_path)
        .arg(&sums_sig_path))?;
    println!("published {title}");
    Ok(())
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn publish_packages_where_it_is_told() {
        let cli = Cli::try_parse_from(["tantalum-build", "release", "publish", "--dist", "/elsewhere"]).unwrap();
        match cli.step {
            Step::Release { action: ReleaseAction::Publish { dist, .. } } => {
                assert_eq!(dist, Some(PathBuf::from("/elsewhere")));
            }
            other => panic!("parsed as {other:?}"),
        }
        let cli = Cli::try_parse_from(["tantalum-build", "release", "publish"]).unwrap();
        assert!(matches!(cli.step, Step::Release { action: ReleaseAction::Publish { dist: None, .. } }));
    }
}
