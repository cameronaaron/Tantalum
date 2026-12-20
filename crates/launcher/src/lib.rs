//! The macOS replacement for `build/install/trivalent.sh` and its config.
//!
//! It keeps the shell launcher's behaviour where it applies on macOS, with
//! three changes: config is TOML data rather than sourced bash, system config
//! is ignored unless root owns it, and user settings can only toggle features
//! our patches add. The environment is rebuilt from an allowlist.
//! Linux-only bits (Wayland/X11 detection, bubblewrap, glibc tunables) have
//! no macOS counterpart and are left out.
#![forbid(unsafe_code)]

pub mod config;
pub mod filters;
pub mod labels;
pub mod plan;
pub mod settings;
pub mod update;

pub use config::{SystemConfig, UserSettings};
pub use plan::{LaunchInputs, LaunchPlan, filter_args, plan};
