//! Turns configuration, the environment and the command line into the exact
//! program, arguments and environment to `exec`. Pure: no I/O, so every rule
//! is unit-tested.

use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsString;
use std::path::PathBuf;

use tantalum_patchset::Catalog;

use crate::config::{SystemConfig, UserSettings};

/// Command-line switches a caller may pass when unsafe flags are not allowed.
///
/// The list in `trivalent.sh`, minus `ozone-platform` and `class`, which
/// select X11/Wayland behaviour and do nothing on macOS.
pub const ALLOWED_SWITCHES: &[&str] = &[
    // Misc
    "version",
    "restart",
    "disable-gpu",
    // Directories and cache
    "profile-directory",
    "user-data-dir",
    "disk-cache-dir",
    "disk-cache-size",
    // Session and window
    "guest",
    "incognito",
    "restore-last-session",
    "new-window",
    // Logging
    "enable-logging",
    "log-level",
    "log-file",
    // Installed web apps
    "app-id",
    "app",
    "uninstall-app-id",
    "app-launch-url-for-shortcuts-menu-item",
];

/// Environment variables passed through to the browser. Everything else,
/// including every `DYLD_*` variable, is dropped.
pub const ENV_ALLOWLIST: &[&str] = &[
    "HOME",
    "USER",
    "LOGNAME",
    "TMPDIR",
    "TZ",
    "LANG",
    "LC_ALL",
    "LC_COLLATE",
    "LC_CTYPE",
    "LC_MESSAGES",
    "LC_MONETARY",
    "LC_NUMERIC",
    "LC_TIME",
    "__CF_USER_TEXT_ENCODING",
    "__CFBundleIdentifier",
    "XPC_SERVICE_NAME",
    "XPC_FLAGS",
    "SSH_AUTH_SOCK",
];

/// `PATH` for the browser, as in `trivalent.sh`.
pub const SAFE_PATH: &str = "/usr/bin:/bin";

/// Everything the planner reads.
#[derive(Debug, Clone)]
pub struct LaunchInputs {
    /// The Chromium executable to `exec`.
    pub browser: PathBuf,
    /// This launcher's own path (exported as `CHROME_WRAPPER`).
    pub wrapper: PathBuf,
    /// Arguments after the program name.
    pub args: Vec<OsString>,
    /// The caller's environment.
    pub env: Vec<(OsString, OsString)>,
    pub system: SystemConfig,
    pub user: UserSettings,
    pub catalog: Catalog,
    /// Text for `CHROME_VERSION_EXTRA`, e.g. "Built from source for macOS 27.4".
    pub version_extra: String,
}

/// What to `exec`, plus messages for stderr.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LaunchPlan {
    pub program: PathBuf,
    pub args: Vec<OsString>,
    pub env: BTreeMap<OsString, OsString>,
    /// `(minimum log level, message)`; printed when the level is reached.
    pub messages: Vec<(u8, String)>,
    pub log_level: u8,
}

/// Port of the `CMD_ARGS` filter in `trivalent.sh`.
///
/// Like the shell code, an argument that does not start with `-` (a URL or
/// file) is kept, and a switch name is the text after the first two
/// characters up to the first `=`. A single-dash switch such as `-incognito`
/// therefore never matches and is dropped, as on Linux.
#[must_use]
pub fn filter_args(args: &[OsString]) -> (Vec<OsString>, Vec<OsString>) {
    let mut kept = Vec::new();
    let mut dropped = Vec::new();
    for arg in args {
        let s = arg.to_string_lossy();
        let keep = if !s.starts_with('-') {
            true
        } else {
            let no_prefix: String = s.chars().skip(2).collect();
            let name = no_prefix.split_once('=').map_or(no_prefix.as_str(), |(n, _)| n);
            // A switch that is not valid UTF-8 can never match the allowlist.
            arg.to_str().is_some() && ALLOWED_SWITCHES.contains(&name)
        };
        if keep { kept.push(arg.clone()) } else { dropped.push(arg.clone()) }
    }
    (kept, dropped)
}

/// Pulls `--enable-features=` / `--disable-features=` out of raw flags, so
/// that the plan passes exactly one of each. Chromium keeps only the last
/// occurrence of a repeated switch, so several would silently drop features.
fn split_feature_flags(flags: &[String]) -> (Vec<String>, Vec<String>, Vec<String>) {
    let (mut other, mut enable, mut disable) = (Vec::new(), Vec::new(), Vec::new());
    for f in flags {
        if let Some(list) = f.strip_prefix("--enable-features=") {
            enable.extend(list.split(',').filter(|s| !s.is_empty()).map(str::to_owned));
        } else if let Some(list) = f.strip_prefix("--disable-features=") {
            disable.extend(list.split(',').filter(|s| !s.is_empty()).map(str::to_owned));
        } else {
            other.push(f.clone());
        }
    }
    (other, enable, disable)
}

fn env_log_level(env: &[(OsString, OsString)]) -> Option<Result<u8, String>> {
    let (_, v) = env.iter().rev().find(|(k, _)| k == "BROWSER_LOG_LEVEL")?;
    let s = v.to_string_lossy();
    Some(match s.parse::<u8>() {
        Ok(n) if n <= 2 => Ok(n),
        _ => Err(s.into_owned()),
    })
}

/// Builds the launch plan.
#[must_use]
pub fn plan(inputs: &LaunchInputs) -> LaunchPlan {
    let mut messages = Vec::new();

    // Log level: system file, then environment, then user settings.
    let mut log_level = 0;
    if let Some(l) = inputs.user.log_level {
        log_level = l;
    }
    match env_log_level(&inputs.env) {
        Some(Ok(l)) => log_level = l,
        Some(Err(bad)) => messages.push((0, format!("BROWSER_LOG_LEVEL {bad:?} not valid, falling back to 0"))),
        None => {}
    }
    if let Some(l) = inputs.system.log_level {
        log_level = l;
    }
    if log_level > 2 {
        messages.push((0, format!("log level {log_level} not valid, falling back to 0")));
        log_level = 0;
    }

    // Features: user knobs first, the system configuration overrides them.
    let (other_flags, sys_enable, sys_disable) = split_feature_flags(&inputs.system.flags);
    let mut state: BTreeMap<String, bool> = BTreeMap::new();
    let (user_features, rejected) = inputs.user.checked_features(&inputs.catalog);
    for r in rejected {
        messages.push((0, format!("ignoring user setting {r}")));
    }
    state.extend(user_features);
    for name in sys_enable.iter().chain(&inputs.system.enable_features) {
        state.insert(name.clone(), true);
    }
    for name in sys_disable.iter().chain(&inputs.system.disable_features) {
        state.insert(name.clone(), false);
    }
    let enabled: BTreeSet<&str> = state.iter().filter(|(_, on)| **on).map(|(n, _)| n.as_str()).collect();
    let disabled: BTreeSet<&str> = state.iter().filter(|(_, on)| !**on).map(|(n, _)| n.as_str()).collect();

    let mut args: Vec<OsString> = other_flags.into_iter().map(OsString::from).collect();
    if log_level >= 2 {
        args.push("--enable-logging=stderr".into());
        args.push("--v=1".into());
    }
    if !enabled.is_empty() {
        args.push(format!("--enable-features={}", enabled.into_iter().collect::<Vec<_>>().join(",")).into());
    }
    if !disabled.is_empty() {
        args.push(format!("--disable-features={}", disabled.into_iter().collect::<Vec<_>>().join(",")).into());
    }

    // Caller arguments last, filtered unless the system configuration allows all.
    if inputs.system.allow_unsafe_flags == Some(true) {
        args.extend(inputs.args.iter().cloned());
    } else {
        let (kept, dropped) = filter_args(&inputs.args);
        for d in dropped {
            messages.push((1, format!("Filtering out unsafe flag: {}", d.to_string_lossy())));
        }
        args.extend(kept);
    }

    // Environment: allowlist, then the launcher's own variables.
    let mut env = BTreeMap::new();
    for (k, v) in &inputs.env {
        if k.to_str().is_some_and(|k| ENV_ALLOWLIST.contains(&k)) {
            env.insert(k.clone(), v.clone());
        }
    }
    env.insert("PATH".into(), SAFE_PATH.into());
    env.insert("CHROME_WRAPPER".into(), inputs.wrapper.clone().into_os_string());
    env.insert("CHROME_VERSION_EXTRA".into(), inputs.version_extra.clone().into());
    env.insert("BROWSER_LOG_LEVEL".into(), log_level.to_string().into());

    LaunchPlan { program: inputs.browser.clone(), args, env, messages, log_level }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn os(v: &[&str]) -> Vec<OsString> {
        v.iter().map(OsString::from).collect()
    }

    fn inputs() -> LaunchInputs {
        LaunchInputs {
            browser: "/Applications/Tantalum.app/Contents/MacOS/Tantalum Browser".into(),
            wrapper: "/Applications/Tantalum.app/Contents/MacOS/Tantalum".into(),
            args: Vec::new(),
            env: Vec::new(),
            system: SystemConfig::default(),
            user: UserSettings::default(),
            catalog: Catalog::parse(tantalum_patchset::EMBEDDED_CATALOG).unwrap(),
            version_extra: "Built from source for macOS".into(),
        }
    }

    #[test]
    fn the_allowlist_matches_the_shell_launcher_minus_linux_display_switches() {
        let sh = include_str!("../../../build/install/trivalent.sh");
        let mut from_sh = BTreeSet::new();
        for line in sh.lines().filter(|l| l.trim_start().starts_with("declare Allowlist")) {
            let quoted = line.split('"').nth(1).unwrap_or("");
            from_sh.extend(quoted.split('|').filter(|s| !s.is_empty()).map(str::to_owned));
        }
        let ours: BTreeSet<String> = ALLOWED_SWITCHES.iter().map(|s| (*s).to_owned()).collect();
        let removed: BTreeSet<String> = from_sh.difference(&ours).cloned().collect();
        let added: BTreeSet<String> = ours.difference(&from_sh).cloned().collect();
        assert_eq!(removed, BTreeSet::from(["class".to_owned(), "ozone-platform".to_owned()]));
        assert!(added.is_empty(), "{added:?}");
    }

    #[test]
    fn filtering_matches_the_shell_semantics() {
        let (kept, dropped) = filter_args(&os(&[
            "https://example.org",
            "--incognito",
            "--user-data-dir=/tmp/x",
            "--remote-debugging-port=9222",
            "--load-extension=/tmp/evil",
            "-incognito",
            "--",
            "--app=https://a.example",
            "--appx",
        ]));
        assert_eq!(
            kept,
            os(&["https://example.org", "--incognito", "--user-data-dir=/tmp/x", "--app=https://a.example"])
        );
        assert_eq!(
            dropped,
            os(&["--remote-debugging-port=9222", "--load-extension=/tmp/evil", "-incognito", "--", "--appx"])
        );
    }

    #[test]
    fn unsafe_flags_pass_only_when_root_allows_them() {
        let mut i = inputs();
        i.args = os(&["--remote-debugging-port=9222"]);
        assert!(!plan(&i).args.contains(&"--remote-debugging-port=9222".into()));
        i.system.allow_unsafe_flags = Some(true);
        assert!(plan(&i).args.contains(&"--remote-debugging-port=9222".into()));
    }

    #[test]
    fn dyld_and_other_variables_are_dropped() {
        let mut i = inputs();
        i.env = vec![
            ("HOME".into(), "/Users/a".into()),
            ("DYLD_INSERT_LIBRARIES".into(), "/tmp/evil.dylib".into()),
            ("DYLD_LIBRARY_PATH".into(), "/tmp".into()),
            ("PATH".into(), "/tmp/bin:/usr/bin".into()),
            ("CHROME_WRAPPER".into(), "/tmp/fake".into()),
        ];
        let p = plan(&i);
        assert_eq!(p.env.get(&OsString::from("HOME")), Some(&"/Users/a".into()));
        assert!(p.env.keys().all(|k| !k.to_string_lossy().starts_with("DYLD_")));
        assert_eq!(p.env.get(&OsString::from("PATH")), Some(&SAFE_PATH.into()));
        assert_eq!(p.env.get(&OsString::from("CHROME_WRAPPER")), Some(&i.wrapper.clone().into_os_string()));
    }

    #[test]
    fn feature_switches_are_merged_into_one_of_each() {
        let mut i = inputs();
        i.user.features.insert("ShowPunycodeDomains".into(), true);
        i.user.features.insert("PdfJavaScript".into(), true);
        i.system.flags =
            vec!["--enable-features=Foo".into(), "--foo".into(), "--disable-features=Bar,PdfJavaScript".into()];
        i.system.enable_features = vec!["Baz".into()];
        let args: Vec<String> = plan(&i).args.iter().map(|a| a.to_string_lossy().into_owned()).collect();
        assert_eq!(args.iter().filter(|a| a.starts_with("--enable-features=")).count(), 1);
        assert_eq!(args.iter().filter(|a| a.starts_with("--disable-features=")).count(), 1);
        assert!(args.contains(&"--enable-features=Baz,Foo,ShowPunycodeDomains".to_owned()));
        // The system configuration overrides the user's choice.
        assert!(args.contains(&"--disable-features=Bar,PdfJavaScript".to_owned()));
        assert!(args.contains(&"--foo".to_owned()));
    }

    #[test]
    fn caller_feature_switches_cannot_override_the_plan() {
        let mut i = inputs();
        i.args = os(&["--enable-features=SomethingWeak", "--disable-features=StrictOriginIsolation"]);
        let p = plan(&i);
        assert!(p.args.iter().all(|a| !a.to_string_lossy().contains("StrictOriginIsolation")));
        assert!(p.args.iter().all(|a| !a.to_string_lossy().contains("SomethingWeak")));
    }

    #[test]
    fn log_level_two_turns_on_browser_logging_and_bad_values_fall_back() {
        let mut i = inputs();
        i.env = vec![("BROWSER_LOG_LEVEL".into(), "2".into())];
        let p = plan(&i);
        assert_eq!(p.log_level, 2);
        assert!(p.args.contains(&"--enable-logging=stderr".into()));
        i.env = vec![("BROWSER_LOG_LEVEL".into(), "7".into())];
        let p = plan(&i);
        assert_eq!(p.log_level, 0);
        assert!(p.messages.iter().any(|(_, m)| m.contains("not valid")));
        i.system.log_level = Some(1);
        assert_eq!(plan(&i).log_level, 1, "the system file wins over the environment");
    }

    #[test]
    fn rejected_user_features_are_reported() {
        let mut i = inputs();
        i.user.features.insert("StrictOriginIsolation".into(), false);
        let p = plan(&i);
        assert!(p.args.iter().all(|a| !a.to_string_lossy().contains("StrictOriginIsolation")));
        assert!(p.messages.iter().any(|(lvl, m)| *lvl == 0 && m.contains("StrictOriginIsolation")));
    }
}
