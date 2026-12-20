//! Hardened-runtime and Enhanced Security entitlements for each executable.
//!
//! # Dynamic code
//!
//! The macOS counterpart of Vanadium's seccomp "no dynamic code" patches.
//! Under the hardened runtime, MAP_JIT memory needs
//! `com.apple.security.cs.allow-jit` in the signature, so the kernel enforces
//! the restriction for any helper signed without it.
//!
//! Upstream gives allow-jit to the GPU and renderer helpers. Trivalent differs:
//!
//! * GPU helper: no allow-jit. Only SwiftShader's JIT needs it, and Trivalent
//!   builds with `enable_swiftshader = false`.
//! * Renderer helper: allow-jit by default, so the per-site JIT setting
//!   (`adjust-jit-controls.patch`) can turn V8's JIT on. [`RendererJit::Forbid`]
//!   signs it without, which makes every site jitless.
//! * Every other helper: none.
//!
//! The browser process keeps upstream's device entitlements (camera,
//! microphone, ...). Without them the hardened runtime blocks those devices.
//!
//! # Enhanced Security (macOS 26)
//!
//! Every executable opts in to Enhanced Security, the closest macOS has to
//! Vanadium's hardened allocator and memory tagging:
//!
//! * `hardened-process` with `enhanced-security-version-string = "2"`: guard
//!   objects, which place inaccessible regions where freed memory was.
//! * `dyld-ro`: the dynamic loader's state becomes read-only.
//! * `checked-allocations`: hardware memory tagging (Apple M5 and later, no
//!   effect on earlier chips). [`MemoryTagging::Soft`], the default, adds
//!   `soft-mode`, which records a simulated crash instead of killing the
//!   process, as Safari does. [`MemoryTagging::Enforce`] kills it. Chromium's
//!   PartitionAlloc tagging is built only for Linux and Android, so on macOS
//!   tagging covers only system-allocator memory.
//! * `checked-allocations.no-tagged-receive` for the renderer and GPU helpers,
//!   which run untrusted code, as WebKit does.
//!
//! `platform-restrictions-string = "2"` (Mach IPC and loader restrictions) is
//! opt-in. Apple says it turns some direct `mach_msg` use into crashes, and
//! Chromium's Mojo transport calls `mach_msg` directly.
//!
//! Measured on an M4 Pro (macOS 27.4, no memory-tagging hardware): an ad hoc
//! signed executable launches with each key. Adding
//! `com.apple.developer.hardened-process`, which needs a provisioning profile,
//! gets it killed at launch. Whether Chromium runs correctly under each key is
//! unverified until the first full build.

use plist::{Dictionary, Value};

/// JIT policy for the renderer helper.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum RendererJit {
    #[default]
    Allow,
    Forbid,
}

/// Hardware memory tagging (`checked-allocations`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum MemoryTagging {
    /// No tagging.
    Off,
    /// Tag, and record a simulated crash on a mismatch.
    #[default]
    Soft,
    /// Tag, and kill the process on a mismatch.
    Enforce,
}

/// Choices that change the entitlements of more than one executable.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Policy {
    pub renderer_jit: RendererJit,
    pub memory_tagging: MemoryTagging,
    /// `platform-restrictions-string = "2"`. EXPERIMENTAL: see the module docs.
    pub mach_ipc_restrictions: bool,
    /// Signed ad hoc (`--identity -`), for local use only. Library validation
    /// compares Team IDs, and an ad hoc signature has none, so the hardened
    /// runtime refuses every non-system library, Chromium's included. Ad hoc
    /// executables therefore carry [`DISABLE_LIBRARY_VALIDATION`]; a Developer
    /// ID signature has a Team ID and never gets it. `package` sets this from
    /// the identity and `verify` from the signature, not from the caller.
    pub ad_hoc: bool,
}

/// Which signing profile a signed item gets.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Profile {
    /// The browser process and the launcher in front of it.
    Browser,
    Renderer,
    Gpu,
    /// Other helper executables: utility, network, audio, alerts, crashpad.
    Helper,
    /// Libraries and framework bundles. Entitlements apply to executables
    /// only, so these get none.
    Library,
}

/// Every profile, for tests and checks that must cover all of them.
pub const PROFILES: [Profile; 5] =
    [Profile::Browser, Profile::Renderer, Profile::Gpu, Profile::Helper, Profile::Library];

/// Upstream's browser-process entitlements (`chrome/app/app-entitlements.plist`).
pub const BROWSER_ENTITLEMENTS: &[&str] = &[
    "com.apple.security.device.audio-input",
    "com.apple.security.device.bluetooth",
    "com.apple.security.device.camera",
    "com.apple.security.device.print",
    "com.apple.security.device.usb",
    "com.apple.security.personal-information.location",
    "com.apple.security.personal-information.photos-library",
];

pub const ALLOW_JIT: &str = "com.apple.security.cs.allow-jit";
/// Allowed only on ad hoc signatures: see [`Policy::ad_hoc`].
pub const DISABLE_LIBRARY_VALIDATION: &str = "com.apple.security.cs.disable-library-validation";

/// The prefix of every Enhanced Security entitlement.
pub const HARDENED_PROCESS: &str = "com.apple.security.hardened-process";
pub const ENHANCED_SECURITY_VERSION: &str = "com.apple.security.hardened-process.enhanced-security-version-string";
pub const DYLD_RO: &str = "com.apple.security.hardened-process.dyld-ro";
pub const CHECKED_ALLOCATIONS: &str = "com.apple.security.hardened-process.checked-allocations";
pub const TAGGING_SOFT_MODE: &str = "com.apple.security.hardened-process.checked-allocations.soft-mode";
pub const NO_TAGGED_RECEIVE: &str = "com.apple.security.hardened-process.checked-allocations.no-tagged-receive";
pub const PLATFORM_RESTRICTIONS: &str = "com.apple.security.hardened-process.platform-restrictions-string";

/// Guard objects need version 2 or later.
pub const ENHANCED_SECURITY_VERSION_VALUE: &str = "2";
pub const PLATFORM_RESTRICTIONS_VALUE: &str = "2";

/// Entitlements that must never appear: each one switches off a protection.
pub const FORBIDDEN: &[&str] = &[
    "com.apple.security.cs.allow-unsigned-executable-memory",
    "com.apple.security.cs.disable-executable-page-protection",
    "com.apple.security.cs.disable-library-validation",
    "com.apple.security.cs.allow-dyld-environment-variables",
    "com.apple.security.get-task-allow",
    "com.apple.security.hardened-process.no-guard-objects",
];

impl Profile {
    /// The entitlements this profile is signed with under `policy`.
    #[must_use]
    pub fn entitlements(self, policy: &Policy) -> Dictionary {
        let mut d = Dictionary::new();
        if self == Self::Library {
            return d;
        }
        let mut set = |k: &str, v: Value| {
            d.insert(k.to_owned(), v);
        };
        match self {
            Self::Browser => BROWSER_ENTITLEMENTS.iter().for_each(|k| set(k, Value::Boolean(true))),
            Self::Renderer if policy.renderer_jit == RendererJit::Allow => set(ALLOW_JIT, Value::Boolean(true)),
            _ => {}
        }
        if policy.ad_hoc {
            set(DISABLE_LIBRARY_VALIDATION, Value::Boolean(true));
        }
        set(HARDENED_PROCESS, Value::Boolean(true));
        set(ENHANCED_SECURITY_VERSION, Value::String(ENHANCED_SECURITY_VERSION_VALUE.into()));
        set(DYLD_RO, Value::Boolean(true));
        if policy.memory_tagging != MemoryTagging::Off {
            set(CHECKED_ALLOCATIONS, Value::Boolean(true));
            if policy.memory_tagging == MemoryTagging::Soft {
                set(TAGGING_SOFT_MODE, Value::Boolean(true));
            }
            if matches!(self, Self::Renderer | Self::Gpu) {
                set(NO_TAGGED_RECEIVE, Value::Boolean(true));
            }
        }
        if policy.mach_ipc_restrictions {
            set(PLATFORM_RESTRICTIONS, Value::String(PLATFORM_RESTRICTIONS_VALUE.into()));
        }
        d
    }

    /// The entitlements as a property list, or `None` if there are none.
    #[must_use]
    pub fn plist(self, policy: &Policy) -> Option<Value> {
        let d = self.entitlements(policy);
        (!d.is_empty()).then_some(Value::Dictionary(d))
    }
}

/// Checks entitlements for internal consistency: nothing from [`FORBIDDEN`]
/// (except [`DISABLE_LIBRARY_VALIDATION`] on an ad hoc signature), no key that
/// needs a provisioning profile, and every Enhanced Security key with the keys
/// Apple requires for it.
///
/// # Errors
/// A description of the first problem.
pub fn check_consistent(d: &Dictionary, ad_hoc: bool) -> Result<(), String> {
    let hardened_child = format!("{HARDENED_PROCESS}.");
    let tagging_child = format!("{CHECKED_ALLOCATIONS}.");
    for key in d.keys() {
        if FORBIDDEN.contains(&key.as_str()) && !(ad_hoc && key == DISABLE_LIBRARY_VALIDATION) {
            return Err(format!("{key} weakens the hardened runtime"));
        }
        // Measured: a com.apple.developer.hardened-process key beside the
        // security key gets an ad hoc signed process killed at launch.
        if key.starts_with("com.apple.developer.") {
            return Err(format!("{key} needs a provisioning profile; the process would be killed at launch"));
        }
        let needs = |k: &str| if d.contains_key(k) { Ok(()) } else { Err(format!("{key} requires {k}")) };
        if key == HARDENED_PROCESS || key.starts_with(&hardened_child) {
            needs(HARDENED_PROCESS)?;
            needs(ENHANCED_SECURITY_VERSION)?;
        }
        if key.starts_with(&tagging_child) {
            needs(CHECKED_ALLOCATIONS)?;
        }
    }
    Ok(())
}

/// Checks the entitlements a binary was signed with (from
/// `codesign --display --entitlements - --xml`) against its profile: exactly
/// the profile's keys, with the same types and values, and nothing that
/// [`check_consistent`] rejects.
///
/// # Errors
/// A description of the first mismatch.
pub fn check_signed(profile: Profile, policy: &Policy, codesign_xml: &[u8]) -> Result<(), String> {
    let text = String::from_utf8_lossy(codesign_xml);
    let signed: Dictionary = if text.trim().is_empty() {
        Dictionary::new()
    } else {
        match Value::from_reader_xml(codesign_xml).map_err(|e| format!("entitlements are not a property list: {e}"))? {
            Value::Dictionary(d) => d,
            other => return Err(format!("entitlements are not a dictionary: {other:?}")),
        }
    };
    check_consistent(&signed, policy.ad_hoc)?;
    let want = profile.entitlements(policy);
    for (key, value) in &want {
        match signed.get(key) {
            Some(v) if v == value => {}
            Some(v) => return Err(format!("{key} is {v:?}, not {value:?}")),
            None => return Err(format!("{key} is missing")),
        }
    }
    if let Some(extra) = signed.keys().find(|k| !want.contains_key(k)) {
        return Err(format!("{extra} is not in the {profile:?} profile"));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn policies() -> Vec<Policy> {
        let mut v = Vec::new();
        for renderer_jit in [RendererJit::Allow, RendererJit::Forbid] {
            for memory_tagging in [MemoryTagging::Off, MemoryTagging::Soft, MemoryTagging::Enforce] {
                for mach_ipc_restrictions in [false, true] {
                    for ad_hoc in [false, true] {
                        v.push(Policy { renderer_jit, memory_tagging, mach_ipc_restrictions, ad_hoc });
                    }
                }
            }
        }
        v
    }

    fn has(p: Profile, policy: &Policy, k: &str) -> bool {
        p.entitlements(policy).contains_key(k)
    }

    /// Library validation is off exactly on the executables of an ad hoc
    /// signature, and an ad hoc signature is the only place the key passes.
    #[test]
    fn library_validation_is_off_only_for_ad_hoc_executables() {
        for policy in policies() {
            for p in PROFILES {
                let expected = policy.ad_hoc && p != Profile::Library;
                assert_eq!(has(p, &policy, DISABLE_LIBRARY_VALIDATION), expected, "{p:?} {policy:?}");
            }
        }
        let with_dlv = Profile::Browser.entitlements(&Policy { ad_hoc: true, ..Policy::default() });
        check_consistent(&with_dlv, true).unwrap();
        assert!(check_consistent(&with_dlv, false).unwrap_err().contains(DISABLE_LIBRARY_VALIDATION));
        // The exception is for that one key: the rest of FORBIDDEN stays forbidden.
        for bad in FORBIDDEN.iter().filter(|k| **k != DISABLE_LIBRARY_VALIDATION) {
            let mut d = with_dlv.clone();
            d.insert((*bad).to_owned(), Value::Boolean(true));
            assert!(check_consistent(&d, true).unwrap_err().contains(bad), "{bad}");
        }
    }

    #[test]
    fn only_the_renderer_can_jit_and_only_when_allowed() {
        for policy in policies() {
            assert_eq!(has(Profile::Renderer, &policy, ALLOW_JIT), policy.renderer_jit == RendererJit::Allow);
            for p in [Profile::Browser, Profile::Gpu, Profile::Helper, Profile::Library] {
                assert!(!has(p, &policy, ALLOW_JIT), "{p:?} {policy:?}");
            }
        }
    }

    #[test]
    fn every_profile_and_policy_is_consistent() {
        for policy in policies() {
            for p in PROFILES {
                check_consistent(&p.entitlements(&policy), policy.ad_hoc)
                    .unwrap_or_else(|e| panic!("{p:?} {policy:?}: {e}"));
            }
        }
    }

    #[test]
    fn every_executable_gets_guard_objects_and_read_only_dyld_state() {
        for policy in policies() {
            for p in [Profile::Browser, Profile::Renderer, Profile::Gpu, Profile::Helper] {
                let d = p.entitlements(&policy);
                assert_eq!(d.get(HARDENED_PROCESS), Some(&Value::Boolean(true)));
                assert_eq!(d.get(ENHANCED_SECURITY_VERSION), Some(&Value::String("2".into())));
                assert_eq!(d.get(DYLD_RO), Some(&Value::Boolean(true)));
            }
            assert!(Profile::Library.plist(&policy).is_none());
        }
    }

    #[test]
    fn memory_tagging_follows_the_policy() {
        for policy in policies() {
            for p in [Profile::Browser, Profile::Renderer, Profile::Gpu, Profile::Helper] {
                let tagged = policy.memory_tagging != MemoryTagging::Off;
                assert_eq!(has(p, &policy, CHECKED_ALLOCATIONS), tagged);
                assert_eq!(has(p, &policy, TAGGING_SOFT_MODE), policy.memory_tagging == MemoryTagging::Soft);
                // Only the processes that run untrusted code refuse tagged memory from others.
                let untrusted = matches!(p, Profile::Renderer | Profile::Gpu);
                assert_eq!(has(p, &policy, NO_TAGGED_RECEIVE), tagged && untrusted, "{p:?}");
                assert_eq!(has(p, &policy, PLATFORM_RESTRICTIONS), policy.mach_ipc_restrictions);
            }
        }
        // The default is Safari's choice: tagging in soft mode, Mach restrictions off.
        let d = Policy::default();
        assert_eq!((d.memory_tagging, d.mach_ipc_restrictions), (MemoryTagging::Soft, false));
    }

    #[test]
    fn the_consistency_check_rejects_what_it_should() {
        let ok = Profile::Renderer.entitlements(&Policy::default());
        check_consistent(&ok, false).unwrap();
        let without = |k: &str| {
            let mut d = ok.clone();
            d.remove(k);
            d
        };
        assert!(check_consistent(&without(HARDENED_PROCESS), false).unwrap_err().contains(HARDENED_PROCESS));
        assert!(check_consistent(&without(ENHANCED_SECURITY_VERSION), false).is_err());
        assert!(check_consistent(&without(CHECKED_ALLOCATIONS), false).unwrap_err().contains(CHECKED_ALLOCATIONS));
        for bad in FORBIDDEN.iter().chain(&["com.apple.developer.hardened-process"]) {
            let mut d = ok.clone();
            d.insert((*bad).to_owned(), Value::Boolean(true));
            assert!(check_consistent(&d, false).unwrap_err().contains(bad));
        }
    }

    fn xml(d: &Dictionary) -> Vec<u8> {
        let mut out = Vec::new();
        Value::Dictionary(d.clone()).to_writer_xml(&mut out).unwrap();
        out
    }

    #[test]
    fn signed_entitlements_must_match_the_profile_exactly() {
        let policy = Policy::default();
        check_signed(Profile::Library, &policy, b"").unwrap();
        for p in PROFILES {
            check_signed(p, &policy, &xml(&p.entitlements(&policy))).unwrap();
        }
        let gpu = Profile::Gpu.entitlements(&policy);

        // JIT where the profile has none.
        let mut d = gpu.clone();
        d.insert(ALLOW_JIT.into(), Value::Boolean(true));
        assert!(check_signed(Profile::Gpu, &policy, &xml(&d)).unwrap_err().contains(ALLOW_JIT));
        // Missing entirely, or the right key with the wrong type or value.
        assert!(check_signed(Profile::Gpu, &policy, b"").unwrap_err().contains("missing"));
        let mut d = gpu.clone();
        d.insert(ENHANCED_SECURITY_VERSION.into(), Value::String("1".into()));
        assert!(check_signed(Profile::Gpu, &policy, &xml(&d)).unwrap_err().contains(ENHANCED_SECURITY_VERSION));
        let mut d = gpu.clone();
        d.insert(ENHANCED_SECURITY_VERSION.into(), Value::Integer(2.into()));
        assert!(check_signed(Profile::Gpu, &policy, &xml(&d)).is_err());
        let mut d = gpu.clone();
        d.insert(DYLD_RO.into(), Value::Boolean(false));
        assert!(check_signed(Profile::Gpu, &policy, &xml(&d)).is_err());
        // Signed under a different policy.
        let enforce = Policy { memory_tagging: MemoryTagging::Enforce, ..policy };
        assert!(check_signed(Profile::Gpu, &enforce, &xml(&gpu)).is_err());
        // Every forbidden key is caught, even alongside a correct set.
        for bad in FORBIDDEN {
            let mut d = gpu.clone();
            d.insert((*bad).to_owned(), Value::Boolean(true));
            assert!(check_signed(Profile::Gpu, &policy, &xml(&d)).unwrap_err().contains(bad));
        }
        assert!(check_signed(Profile::Helper, &policy, b"not xml").is_err());
    }
}
