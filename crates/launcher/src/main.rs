//! `tantalum-launcher`: the bundle's main executable. Reads configuration,
//! builds a [`LaunchPlan`], isolates standard I/O and `exec`s Chromium.
#![forbid(unsafe_code)]

use std::collections::BTreeMap;
use std::env;
use std::ffi::OsString;
use std::fs;
use std::os::fd::AsFd;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};

use tantalum_launcher::config::{self, Ownership, SYSTEM_DIR, USER_FILE};
use tantalum_launcher::labels::Labels;
use tantalum_launcher::{LaunchInputs, LaunchPlan, filters, plan, settings};
use tantalum_patchset::{Catalog, EMBEDDED_CATALOG};

mod update_io;

/// `Tantalum --tantalum-update=check`: fetch, verify and stage an update.
const UPDATE_CHECK: &str = "--tantalum-update=check";
/// `Tantalum --tantalum-update=set-token`: store the GitHub token (stdin).
const UPDATE_SET_TOKEN: &str = "--tantalum-update=set-token";
/// `Tantalum --tantalum-settings=get`: print what Tantalum's Settings page
/// shows, as JSON.
const SETTINGS_GET: &str = "--tantalum-settings=get";
/// `Tantalum --tantalum-settings=set '<json>'`: apply the changes given as
/// the next argument, save, and print the new state. An argument rather than
/// standard input, because Chromium's process helpers cannot feed stdin; the
/// changes are on/off choices, not secrets, so showing in `ps` is harmless.
const SETTINGS_SET: &str = "--tantalum-settings=set";

/// `Tantalum --tantalum-import=list`: print the browsers on this Mac to move
/// in from, as JSON (names only).
const IMPORT_LIST: &str = "--tantalum-import=list";
/// `Tantalum --tantalum-import=<id> <file>`: write a new, private bookmarks
/// file made from offer `<id>` and print what it holds, as counts.
const IMPORT_PREFIX: &str = "--tantalum-import=";

/// Name of the real Chromium executable next to this launcher in
/// `Tantalum.app/Contents/MacOS/`. Set by `tantalum-build package`.
const BROWSER_EXECUTABLE: &str = tantalum_patchset::product::BROWSER_EXECUTABLE;

fn browser_path(wrapper: &Path) -> Result<PathBuf, String> {
    let dir = wrapper.parent().ok_or("launcher has no parent directory")?;
    let browser = dir.join(BROWSER_EXECUTABLE);
    if browser.is_file() { Ok(browser) } else { Err(format!("{} not found", browser.display())) }
}

fn os_version() -> String {
    Command::new("/usr/bin/sw_vers")
        .arg("-productVersion")
        .env_clear()
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()
        .and_then(|o| String::from_utf8(o.stdout).ok())
        .map(|s| s.trim().to_owned())
        .unwrap_or_default()
}

/// Starts a `cat` that copies from a pipe to `sink` and returns the pipe's
/// write end. Chromium's children inherit the browser's stdout and stderr;
/// giving them a pipe instead of the caller's terminal keeps untrusted child
/// processes off that terminal (https://crbug.com/376567), as
/// `exec > >(exec cat)` does in trivalent.sh.
fn pump_to(sink: Stdio) -> std::io::Result<Stdio> {
    let mut child = Command::new("/bin/cat").env_clear().stdin(Stdio::piped()).stdout(sink).spawn()?;
    let pipe = child.stdin.take().ok_or_else(|| std::io::Error::other("cat has no stdin"))?;
    Ok(Stdio::from(pipe))
}

/// Chromium's user data directory for this app, relative to `$HOME`
/// (`chrome::GetDefaultUserDataDirectory` with `CrProductDirName`
/// "Trivalent").
const DEFAULT_USER_DATA_DIR: &str = "Library/Application Support/Tantalum";

/// Compiles the user's choice of filter lists into the profile when it
/// differs from the app's defaults (see [`filters`]). Problems are returned
/// as warnings: the browser still starts, with the rules it had.
fn apply_filter_lists(wrapper: &Path, profile: &Path, switches: &BTreeMap<String, bool>) -> Vec<String> {
    let Some(contents) = wrapper.parent().and_then(Path::parent) else { return Vec::new() };
    let lists = contents.join("Resources").join(filters::LISTS_DIR);
    let index = match fs::read_to_string(lists.join(filters::INDEX_FILE)) {
        Ok(text) => match filters::BundledIndex::parse(&text) {
            Ok(i) => i,
            Err(e) => return vec![format!("filter lists: {}: {e}", lists.join(filters::INDEX_FILE).display())],
        },
        // A development build without bundled lists: nothing to choose from.
        Err(_) if switches.is_empty() => return Vec::new(),
        Err(e) => return vec![format!("filter lists: {}: {e}", lists.join(filters::INDEX_FILE).display())],
    };
    let converter = filters::converter_path(contents);
    let mut convert = |inputs: &[PathBuf], out: &Path| match &converter {
        Some(c) => filters::run_converter(c, inputs, out),
        None => Err(format!("{} is missing from the app", filters::CONVERTER)),
    };
    match filters::apply(&index, &lists, profile, switches, &mut convert) {
        Ok(messages) => messages.into_iter().map(|m| format!("filter lists: {m}")).collect(),
        Err(e) => vec![format!("filter lists: {e}; keeping the previous rules")],
    }
}

/// The Settings page's view of the user's choices, after applying the
/// changes on standard input when `set` is true. Every rule is in
/// [`settings::Model::apply_browser_changes`]; this only does the I/O.
fn settings_mode(home: &Path, app: &Path, changes: Option<&str>) -> Result<String, String> {
    let labels = Labels::embedded()?;
    let mut model = settings::Model::load_with_app(home, Path::new(SYSTEM_DIR), Some(app));
    if let Some(input) = changes {
        let changes = settings::parse_changes(input)?;
        model.apply_browser_changes(&labels, &changes)?;
        model.save()?;
    }
    Ok(model.browser_view(&labels).to_string())
}

fn import_mode(home: &Path, id: &str, out: Option<&str>) -> Result<String, String> {
    use tantalum_import::moving_in;
    if id == "list" {
        let offers: Vec<_> =
            moving_in::offers(home).into_iter().map(|o| serde_json::json!({"id": o.id, "label": o.label})).collect();
        return Ok(serde_json::json!({ "offers": offers }).to_string());
    }
    let out = out.map(Path::new).ok_or("--tantalum-import=<id> needs the file to write as its next argument")?;
    if !out.is_absolute() {
        return Err(format!("{}: the file must be given as an absolute path", out.display()));
    }
    let (html, counts) = moving_in::export(home, id)?;
    moving_in::write_private(out, &html)?;
    Ok(serde_json::json!({"links": counts.links, "folders": counts.folders}).to_string())
}

fn run() -> Result<std::convert::Infallible, String> {
    if rustix::process::getuid().is_root() || rustix::process::geteuid().is_root() {
        return Err("Tantalum must not be run as root.".into());
    }
    let wrapper = env::current_exe().map_err(|e| format!("cannot locate the launcher: {e}"))?;
    let wrapper = wrapper.canonicalize().unwrap_or(wrapper);
    let home = env::var_os("HOME").map(PathBuf::from).unwrap_or_default();
    let app = update_io::app_root(&wrapper).ok_or("the launcher is not inside an app bundle")?;
    // The updater's own modes; neither starts the browser.
    match env::args().nth(1).as_deref() {
        Some(UPDATE_CHECK) => {
            let result = update_io::check(&app);
            match &result {
                Ok(m) => eprintln!("tantalum update: {m}"),
                Err(e) => eprintln!("tantalum update: {e}"),
            }
            std::process::exit(i32::from(result.is_err()));
        }
        Some(mode) if mode == IMPORT_LIST || mode.starts_with(IMPORT_PREFIX) => {
            let id = mode.strip_prefix(IMPORT_PREFIX).unwrap_or_default();
            let result = import_mode(&home, id, env::args().nth(2).as_deref());
            match &result {
                Ok(json) => println!("{json}"),
                Err(e) => eprintln!("tantalum import: {e}"),
            }
            std::process::exit(i32::from(result.is_err()));
        }
        Some(mode @ (SETTINGS_GET | SETTINGS_SET)) => {
            let changes = env::args().nth(2);
            let result = match (mode, changes) {
                (SETTINGS_SET, None) => Err("--tantalum-settings=set needs the changes as its next argument".into()),
                (SETTINGS_SET, Some(c)) => settings_mode(&home, &app, Some(&c)),
                _ => settings_mode(&home, &app, None),
            };
            match &result {
                Ok(json) => println!("{json}"),
                Err(e) => eprintln!("tantalum settings: {e}"),
            }
            std::process::exit(i32::from(result.is_err()));
        }
        Some(UPDATE_SET_TOKEN) => {
            let result = update_io::set_token();
            match &result {
                Ok(m) => eprintln!("tantalum update: {m}"),
                Err(e) => eprintln!("tantalum update: {e}"),
            }
            std::process::exit(i32::from(result.is_err()));
        }
        _ => {}
    }
    // A verified update staged by an earlier check goes in before the
    // browser starts from this bundle.
    let mut whats_new = None;
    match update_io::apply_staged(&app, &home.join(DEFAULT_USER_DATA_DIR))? {
        update_io::Applied::Nothing => {}
        update_io::Applied::Note(message) => eprintln!("tantalum: {message}"),
        update_io::Applied::Updated { message, whats_new: page } => {
            eprintln!("tantalum: {message}");
            // Shown once, as a new tab beside whatever the session restores.
            whats_new = Some(page);
        }
    }
    update_io::maybe_check_in_background(&wrapper, &app, &home);
    let browser = browser_path(&wrapper)?;

    let (trusted, mut warnings) = config::system_files(Path::new(SYSTEM_DIR), &|p| Ownership::of(p));
    let system = config::load_system(&trusted)?;
    let (user, user_warning) = config::load_user(&home.join(USER_FILE));
    warnings.extend(user_warning);
    let catalog = Catalog::parse(EMBEDDED_CATALOG).map_err(|e| format!("embedded feature catalog: {e}"))?;

    let inputs = LaunchInputs {
        browser,
        wrapper,
        args: env::args_os().skip(1).chain(whats_new.map(OsString::from)).collect(),
        env: env::vars_os().collect(),
        system,
        user,
        catalog,
        version_extra: format!("Built from source for macOS {}", os_version()).trim_end().to_owned(),
    };
    let filter_switches = inputs.user.filter_lists.clone();
    let LaunchPlan { program, args, env, messages, log_level } = plan(&inputs);
    let profile = filters::user_data_dir(&args, &home.join(DEFAULT_USER_DATA_DIR));
    warnings.extend(apply_filter_lists(&inputs.wrapper, &profile, &filter_switches));
    for w in warnings {
        eprintln!("tantalum: {w}");
    }
    for (min, m) in messages {
        if log_level >= min {
            eprintln!("tantalum: {m}");
        }
    }

    let stdout = pump_to(Stdio::inherit()).map_err(|e| format!("stdout pump: {e}"))?;
    let stderr_sink = std::io::stderr().as_fd().try_clone_to_owned().map_err(|e| format!("stderr: {e}"))?;
    let stderr = pump_to(Stdio::from(stderr_sink)).map_err(|e| format!("stderr pump: {e}"))?;

    let err = Command::new(&program)
        .args(&args)
        .env_clear()
        .envs(&env)
        .stdin(Stdio::null())
        .stdout(stdout)
        .stderr(stderr)
        .exec();
    Err(format!("exec {}: {err}", program.display()))
}

fn main() -> ExitCode {
    match run() {
        Ok(never) => match never {},
        Err(msg) => {
            eprintln!("tantalum: {msg}");
            ExitCode::FAILURE
        }
    }
}
