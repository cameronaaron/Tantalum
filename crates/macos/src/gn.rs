//! GN build arguments for macOS, translated from the `%build` section of
//! `build/trivalent.spec`.
//!
//! Every spec argument is either kept ([`args`]) or listed in [`DROPPED`]
//! with a reason. A test fails if a new argument is in neither.

use std::fmt::{self, Write as _};

/// A GN value.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Value {
    Bool(bool),
    Int(i64),
    Str(String),
}

impl fmt::Display for Value {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Bool(b) => write!(f, "{b}"),
            Self::Int(i) => write!(f, "{i}"),
            Self::Str(s) => write!(f, "\"{}\"", s.replace('\\', "\\\\").replace('"', "\\\"")),
        }
    }
}

/// One `key = value` line with the reason it is set.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Arg {
    pub key: &'static str,
    pub value: Value,
    pub why: &'static str,
}

/// Target CPU.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Cpu {
    Arm64,
    X64,
}

impl Cpu {
    #[must_use]
    pub const fn gn_name(self) -> &'static str {
        match self {
            Self::Arm64 => "arm64",
            Self::X64 => "x64",
        }
    }

    /// The CPU of the machine running this code.
    #[must_use]
    pub const fn host() -> Self {
        if cfg!(target_arch = "x86_64") { Self::X64 } else { Self::Arm64 }
    }
}

/// Choices the macOS build exposes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Options {
    pub cpu: Cpu,
    /// `enable_proprietary_codecs` in the spec (on by default there).
    pub proprietary_codecs: bool,
    /// Clang CFI. Upstream enables it only on Linux x64 and ChromeOS, so on
    /// macOS it is untested and opt-in.
    pub experimental_cfi: bool,
    /// Debug symbols (`enable_debug` in the spec).
    pub debug_symbols: bool,
    /// Build with the Command Line Tools through the shim in
    /// [`crate::toolchain`] instead of with Xcode.
    pub command_line_tools: Option<crate::toolchain::Sdk>,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            cpu: Cpu::host(),
            proprietary_codecs: true,
            experimental_cfi: false,
            debug_symbols: false,
            command_line_tools: None,
        }
    }
}

/// Spec arguments that the macOS build does not set, and why.
pub const DROPPED: &[(&str, &str)] = &[
    ("current_os", "derived from target_os by GN; the spec sets it only to force linux"),
    ("use_sysroot", "Linux: Debian sysroot; macOS builds against the macOS SDK"),
    ("system_libdir", "Linux: lib vs lib64"),
    ("rtc_link_pipewire", "Linux: PipeWire screen capture"),
    ("rtc_use_pipewire", "Linux: PipeWire screen capture"),
    ("use_v4l2_codec", "Linux: Video4Linux hardware codecs"),
    ("use_vaapi", "Linux: VA-API hardware video"),
    ("use_qt6", "Linux: Qt toolkit integration"),
    ("moc_qt6_path", "Linux: Qt toolkit integration"),
    ("use_pulseaudio", "Linux: PulseAudio; macOS uses CoreAudio"),
    ("use_kerberos", "the spec sets the upstream default; leaving it unset keeps that default"),
    ("use_static_angle", "Linux: links ANGLE statically; macOS ships ANGLE as dylibs inside the framework"),
    ("angle_shared_libvulkan", "Vulkan: not used on macOS (ANGLE uses Metal)"),
    ("enable_swiftshader_vulkan", "Vulkan: not used on macOS"),
    ("is_cfi", "upstream supports CFI only on Linux x64 and ChromeOS; opt-in here via --experimental-cfi"),
    ("use_cfi_cast", "goes with is_cfi"),
];

/// Every argument in Vanadium's `args.gn` that the macOS build does not set,
/// and why. A test parses the copy in `patches/macos/vanadium/args.gn` and
/// fails if an argument is neither set by [`args`] nor listed here.
pub const VANADIUM_SKIPPED: &[(&str, &str)] = &[
    ("enable_android_secondary_abi", "Android: 32-bit ABI"),
    ("android_channel", "Android: release channel"),
    ("ext_version_enabled", "Android: APK version code"),
    ("ext_version_increment", "Android: APK version code"),
    ("is_component_build", "GN default is false for release builds"),
    ("is_debug", "GN default is false; is_official_build requires it"),
    ("dfmify_dev_ui", "Android: dynamic feature modules"),
    ("use_login_database_as_backend", "Android: Play-services password backend"),
    ("is_cfi", "upstream CFI is Linux x64 and ChromeOS only; opt-in on macOS via --experimental-cfi"),
    ("use_cfi_cast", "goes with is_cfi"),
    ("enable_arcore", "Android: ARCore"),
    ("enable_openxr", "Windows: OpenXR; not built on macOS"),
    ("enable_cardboard", "Android: Cardboard VR"),
    ("chrome_public_manifest_package", "Android: package name"),
    ("system_webview_package_name", "Android: WebView package name"),
    ("config_apk_package", "Android: config APK"),
    ("config_apk_certdigest", "Android: config APK"),
    ("config_apk_version_name", "Android: config APK"),
    ("config_apk_version_code", "Android: config APK"),
    ("config_apk_is_debug", "Android: config APK"),
    ("android_static_analysis", "Android: lint"),
    ("use_siso", "choice of build runner, not a property of the browser"),
];

/// The arguments for a macOS build, in a stable order.
#[must_use]
pub fn args(opts: &Options) -> Vec<Arg> {
    use Value::{Bool, Int, Str};
    let symbol_level = i64::from(opts.debug_symbols);
    let mut v = vec![
        Arg { key: "target_os", value: Str("mac".into()), why: "macOS build" },
        Arg { key: "target_cpu", value: Str(opts.cpu.gn_name().into()), why: "target architecture" },
        Arg { key: "is_official_build", value: Bool(true), why: "release optimisations and hardening, as on Linux" },
        Arg { key: "is_clang", value: Bool(true), why: "as on Linux" },
        Arg { key: "treat_warnings_as_errors", value: Bool(false), why: "as on Linux: patched code may warn" },
        Arg { key: "enable_reporting", value: Bool(false), why: "as on Linux: no Reporting API" },
        Arg { key: "enable_remoting", value: Bool(false), why: "as on Linux: no Chrome Remote Desktop host" },
        Arg { key: "enable_vr", value: Bool(false), why: "as on Linux" },
        Arg {
            key: "enable_pdf_save_to_drive",
            value: Bool(false),
            why: "as on Linux: no Google Drive in the PDF viewer",
        },
        Arg {
            key: "enable_swiftshader",
            value: Bool(false),
            why: "as on Linux; also removes the GPU process's only JIT, so the GPU helper is signed without allow-jit",
        },
        Arg { key: "dawn_use_swiftshader", value: Bool(false), why: "as on Linux" },
        Arg { key: "angle_enable_swiftshader", value: Bool(false), why: "as on Linux" },
        Arg { key: "build_dawn_tests", value: Bool(false), why: "as on Linux" },
        Arg { key: "enable_perfetto_unittests", value: Bool(false), why: "as on Linux" },
        Arg {
            key: "disable_fieldtrial_testing_config",
            value: Bool(true),
            why: "as on Linux: no field-trial defaults",
        },
        Arg { key: "symbol_level", value: Int(symbol_level), why: "as on Linux" },
        Arg { key: "blink_symbol_level", value: Int(symbol_level), why: "as on Linux" },
        Arg {
            key: "enable_dsyms",
            value: Bool(opts.debug_symbols),
            why: "macOS: only produce .dSYM bundles for debug builds",
        },
        Arg {
            key: "enable_stripping",
            value: Bool(!opts.debug_symbols),
            why: "macOS: strip release binaries (the spec runs strip(1) after the build)",
        },
        Arg { key: "angle_has_histograms", value: Bool(false), why: "as on Linux" },
        Arg { key: "safe_browsing_use_unrar", value: Bool(false), why: "as on Linux: no unrar code in the browser" },
        Arg {
            key: "use_on_device_model_service",
            value: Bool(false),
            why: "macOS only: no on-device AI model service. Otherwise it starts at every launch to benchmark the GPU for Gemini Nano, which Trivalent's AI settings never use; Chromium builds this way for Android and stubs the capability on desktop",
        },
        Arg {
            key: "v8_enable_drumbrake", // gitleaks:allow (a GN argument name, not a secret)
            value: Bool(true),
            why: "as on Linux: the WebAssembly interpreter used when JIT is off (UNVERIFIED on macOS until the first build)",
        },
        Arg {
            key: "v8_drumbrake_bounds_checks", // gitleaks:allow (a GN argument name, not a secret)
            value: Bool(true),
            why: "as in Vanadium: explicit bounds checks in the WebAssembly interpreter, which runs without guard pages",
        },
    ];
    if opts.proprietary_codecs {
        v.push(Arg {
            key: "ffmpeg_branding",
            value: Str("Chrome".into()),
            why: "as on Linux with enable_proprietary_codecs",
        });
        v.push(Arg { key: "proprietary_codecs", value: Bool(true), why: "as on Linux with enable_proprietary_codecs" });
        v.push(Arg {
            key: "enable_widevine",
            value: Bool(true),
            why: "as on Linux; protected content stays off by default (disable-protected-content.patch)",
        });
    }
    if opts.experimental_cfi {
        v.push(Arg { key: "is_cfi", value: Bool(true), why: "EXPERIMENTAL on macOS: upstream does not test CFI here" });
    }
    if let Some(sdk) = &opts.command_line_tools {
        v.extend(crate::toolchain::gn_args(sdk));
    }
    v
}

/// Renders `args.gn`.
#[must_use]
pub fn render(args: &[Arg]) -> String {
    let mut out = String::from("# Generated by `tantalum-build gn`. Edit crates/macos/src/gn.rs, not this file.\n\n");
    for a in args {
        let _ = writeln!(out, "# {}\n{} = {}", a.why, a.key, a.value);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    fn spec_keys() -> BTreeSet<String> {
        let spec = include_str!("../../../build/trivalent.spec");
        let mut keys = BTreeSet::new();
        for line in spec.lines() {
            let Some(rest) = line.trim().strip_prefix("CHROMIUM_GN_DEFINES+='") else { continue };
            for kv in rest.trim_end_matches('\'').split_whitespace() {
                if let Some((k, _)) = kv.split_once('=') {
                    keys.insert(k.to_owned());
                }
            }
        }
        keys
    }

    #[test]
    fn every_spec_argument_is_kept_or_dropped_with_a_reason() {
        let keys = spec_keys();
        assert!(keys.len() > 30, "spec parsing found only {keys:?}");
        let all = Options { experimental_cfi: true, ..Options::default() };
        let kept: BTreeSet<&str> = args(&all).iter().map(|a| a.key).collect();
        let dropped: BTreeSet<&str> = DROPPED.iter().map(|(k, _)| *k).collect();
        for k in &keys {
            assert!(
                kept.contains(k.as_str()) || dropped.contains(k.as_str()),
                "spec sets {k} but the macOS build neither keeps nor drops it"
            );
        }
    }

    #[test]
    fn every_dropped_argument_is_one_the_spec_sets() {
        let keys = spec_keys();
        for (k, _) in DROPPED {
            assert!(keys.contains(*k), "{k} is listed as dropped but the spec does not set it");
        }
    }

    #[test]
    fn no_dropped_argument_is_also_set_by_default() {
        let kept: BTreeSet<&str> = args(&Options::default()).iter().map(|a| a.key).collect();
        for (k, why) in DROPPED {
            assert!(!kept.contains(k), "{k} is both set and dropped ({why})");
        }
    }

    /// The keys set in Vanadium's `args.gn`, from the copy in the repository.
    fn vanadium_keys() -> BTreeSet<&'static str> {
        let text = include_str!("../../../patches/macos/vanadium/args.gn");
        text.lines()
            .map(|l| l.split('#').next().unwrap_or("").trim())
            .filter_map(|l| l.split_once('=').map(|(k, _)| k.trim()))
            .filter(|k| !k.is_empty())
            .collect()
    }

    #[test]
    fn every_vanadium_argument_is_kept_or_skipped_with_a_reason() {
        let vanadium = vanadium_keys();
        // Guard the parser: these are in the file today.
        assert!(vanadium.len() > 25 && vanadium.contains("v8_drumbrake_bounds_checks"), "{vanadium:?}");
        let kept: BTreeSet<&str> = args(&Options::default()).iter().map(|a| a.key).collect();
        let skipped: BTreeSet<&str> = VANADIUM_SKIPPED.iter().map(|(k, _)| *k).collect();
        for k in &vanadium {
            assert!(kept.contains(k) ^ skipped.contains(k), "Vanadium sets {k}: keep it or skip it (not both)");
        }
        for k in &skipped {
            assert!(vanadium.contains(k), "{k} is skipped but Vanadium does not set it");
        }
    }

    #[test]
    fn interpreter_bounds_checks_come_with_the_interpreter() {
        let a = args(&Options::default());
        let on = |k: &str| a.iter().any(|x| x.key == k && x.value == Value::Bool(true));
        assert!(on("v8_enable_drumbrake") && on("v8_drumbrake_bounds_checks"));
    }

    fn with_everything() -> Options {
        let sdk =
            crate::toolchain::Sdk { path: "/x/MacOSX27.3.sdk".into(), version: "27.3".into(), build: "26C57".into() };
        Options { experimental_cfi: true, command_line_tools: Some(sdk), ..Options::default() }
    }

    #[test]
    fn the_command_line_tools_only_change_toolchain_arguments() {
        let xcode: BTreeSet<&str> = args(&Options::default()).iter().map(|a| a.key).collect();
        let clt = args(&Options { command_line_tools: with_everything().command_line_tools, ..Options::default() });
        let added: BTreeSet<&str> = clt.iter().map(|a| a.key).filter(|k| !xcode.contains(k)).collect();
        let expected: BTreeSet<&str> = [
            "use_system_xcode",
            "mac_sdk_official_version",
            "mac_sdk_official_build_version",
            "use_clang_modules",
            crate::toolchain::ANGLE_PREBUILD_SHADERS,
        ]
        .into();
        assert_eq!(added, expected);
        assert!(clt.len() == xcode.len() + expected.len());
    }

    #[test]
    fn keys_are_unique() {
        let all = args(&with_everything());
        let unique: BTreeSet<&str> = all.iter().map(|a| a.key).collect();
        assert_eq!(unique.len(), all.len());
    }

    /// Trivalent turns every AI feature off. The on-device model service would
    /// still start at each launch to benchmark the GPU, so it is not built.
    #[test]
    fn the_on_device_ai_service_is_not_built() {
        for opts in [Options::default(), with_everything()] {
            let off =
                args(&opts).iter().any(|a| a.key == "use_on_device_model_service" && a.value == Value::Bool(false));
            assert!(off, "{opts:?}");
        }
    }

    #[test]
    fn cfi_is_off_unless_asked_for() {
        assert!(args(&Options::default()).iter().all(|a| a.key != "is_cfi"));
        assert!(args(&Options { experimental_cfi: true, ..Options::default() }).iter().any(|a| a.key == "is_cfi"));
    }

    #[test]
    fn rendering_quotes_strings_and_keeps_order() {
        let text = render(&args(&Options { cpu: Cpu::Arm64, ..Options::default() }));
        assert!(text.contains("target_os = \"mac\"\n"));
        assert!(text.contains("target_cpu = \"arm64\"\n"));
        assert!(text.contains("is_official_build = true\n"));
        assert!(text.find("target_os").unwrap() < text.find("is_official_build").unwrap());
        assert_eq!(Value::Str("a\"b".into()).to_string(), "\"a\\\"b\"");
    }
}
