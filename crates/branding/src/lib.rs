//! Rebrands a patched Chromium source tree as Trivalent.
//!
//! * [`strings`]: the string rewrite `build/trivalent.spec` does with `sed`
//!   over `.grd`, `.grdp` and `.xtb` files.
//! * [`macos`]: macOS identifiers the Linux patches leave as Chromium's.
//! * [`icons`]: product logos, plus the macOS `app.icns`.
#![forbid(unsafe_code)]

pub mod icons;
pub mod macos;
pub mod strings;

use std::path::PathBuf;

use thiserror::Error;

#[derive(Debug, Error)]
pub enum Error {
    #[error("{path}: {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error(
        "{path}: expected exactly one occurrence of {needle:?}, found {found}; upstream changed this file, so the edit must be reviewed"
    )]
    EditMismatch { path: PathBuf, needle: String, found: usize },
    #[error("{path}: {message}")]
    Image { path: PathBuf, message: String },
    #[error("walking {path}: {message}")]
    Walk { path: PathBuf, message: String },
}

/// Writes `bytes` to `path` unless it already holds them, and reports whether
/// it wrote. `brand` runs again after `patch --reset`, and a rewrite with the
/// same bytes still gets a new mtime, so ninja would rebuild everything from it.
pub(crate) fn write_if_changed(path: &std::path::Path, bytes: &[u8]) -> Result<bool, Error> {
    if std::fs::read(path).is_ok_and(|old| old == bytes) {
        return Ok(false);
    }
    std::fs::write(path, bytes).map_err(io_err(path))?;
    Ok(true)
}

pub(crate) fn io_err(path: impl Into<PathBuf>) -> impl FnOnce(std::io::Error) -> Error {
    let path = path.into();
    move |source| Error::Io { path, source }
}
