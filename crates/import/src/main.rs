//! `tantalum-import`: turn Ardia's bookmarks, pinned tabs and open tabs into a
//! bookmarks file for Tantalum's Settings > Import bookmarks and settings.
//!
//! Without `--out` it only reports what it found, in counts. It never writes
//! inside Ardia's folder or into any browser profile.
#![forbid(unsafe_code)]

use std::fs::OpenOptions;
use std::io::Write as _;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use clap::Parser;
use tantalum_import::ardia::{self, Ardia};
use tantalum_import::netscape;

#[derive(Debug, Parser)]
#[command(name = "tantalum-import", about = "Bring another browser's bookmarks and tabs into Tantalum")]
struct Args {
    /// Ardia's data folder.
    #[arg(long, value_name = "DIR")]
    from: Option<PathBuf>,
    /// Ardia profile to import, by name. Needed when Ardia has more than one.
    #[arg(long, value_name = "NAME")]
    profile: Option<String>,
    /// Write the bookmarks file here. Without it nothing is written.
    #[arg(long, value_name = "FILE")]
    out: Option<PathBuf>,
}

/// `path`, made absolute through its existing parent so that a link or `..`
/// cannot hide where it really is.
fn resolved(path: &Path) -> std::io::Result<PathBuf> {
    let parent = match path.parent() {
        Some(p) if !p.as_os_str().is_empty() => p.canonicalize()?,
        _ => std::env::current_dir()?,
    };
    Ok(parent.join(path.file_name().unwrap_or_default()))
}

fn run(args: Args) -> Result<(), String> {
    let root = args.from.or_else(ardia::default_dir).ok_or("HOME is not set; pass --from")?;
    let ardia = Ardia::open(&root).map_err(|e| e.to_string())?;
    let selection = ardia.select(args.profile.as_deref()).map_err(|e| e.to_string())?;
    let (export, s) = ardia.export(&selection).map_err(|e| e.to_string())?;

    println!("bookmarks:  {} in {} folders", s.bookmarks, s.bookmark_folders);
    println!("pinned:     {}", s.pinned);
    println!("open tabs:  {}", s.open_tabs);
    println!("tab groups: {} (each becomes a folder)", s.groups);
    if s.skipped > 0 {
        println!("left out:   {} (blank pages, or not http or https)", s.skipped);
    }
    if let Some(color) = selection.session.as_ref().and_then(|p| p.color.as_deref()) {
        println!("theme:      Ardia's profile colour {color:?} is not imported; pick one in Settings > Appearance");
    }
    println!("not read:   passwords, cookies, history, extensions");

    let Some(out) = args.out else {
        println!("\nNothing written. Pass --out FILE to write the bookmarks file.");
        return Ok(());
    };
    let out = resolved(&out).map_err(|e| format!("{}: {e}", out.display()))?;
    let ardia_root = ardia.root().canonicalize().map_err(|e| format!("{}: {e}", root.display()))?;
    if out.starts_with(&ardia_root) {
        return Err(format!("refusing to write inside Ardia's folder: {}", out.display()));
    }
    let html = netscape::render(&export);
    // create_new: never overwrite; 0600: the file lists private browsing.
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&out)
        .map_err(|e| format!("{}: {e}", out.display()))?;
    file.write_all(html.as_bytes()).and_then(|()| file.sync_all()).map_err(|e| format!("{}: {e}", out.display()))?;
    println!("\nWrote {}", out.display());
    println!(
        "In Tantalum: Settings > Import bookmarks and settings > Bookmarks HTML file, then choose it.\n\
         Delete the file afterwards; it lists your open tabs."
    );
    Ok(())
}

fn main() -> ExitCode {
    match run(Args::parse()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("tantalum-import: {e}");
            ExitCode::FAILURE
        }
    }
}
