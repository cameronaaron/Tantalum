//! The state behind Tantalum Control. It lives in the launcher's
//! [`tantalum_launcher::settings`], which Tantalum's Settings page also
//! uses through `--tantalum-settings`, so the window and the browser apply
//! one set of rules.
#![forbid(unsafe_code)]

pub use tantalum_launcher::settings::*;
