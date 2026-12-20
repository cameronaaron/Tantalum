//! Keeps modification times on files a re-patch leaves byte-for-byte the same,
//! so ninja doesn't rebuild everything that includes them.

use std::collections::BTreeSet;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use sha2::{Digest, Sha256};

/// The content hash and mtime of each file, as captured.
#[derive(Debug, Default)]
pub struct Times {
    entries: Vec<(PathBuf, [u8; 32], SystemTime)>,
}

/// Records the files in `rels` (relative to `src`) that exist now.
///
/// # Errors
/// I/O errors other than a missing file.
pub fn capture(src: &Path, rels: &BTreeSet<String>) -> io::Result<Times> {
    let mut entries = Vec::new();
    for rel in rels {
        let path = src.join(rel);
        match fs::read(&path) {
            Ok(bytes) => {
                let mtime = fs::metadata(&path)?.modified()?;
                entries.push((path, Sha256::digest(&bytes).into(), mtime));
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(e),
        }
    }
    Ok(Times { entries })
}

impl Times {
    /// Gives each captured file whose bytes are unchanged its old mtime
    /// back. Returns how many it restored.
    ///
    /// # Errors
    /// I/O errors other than a file that is gone.
    pub fn restore_unchanged(&self) -> io::Result<usize> {
        let mut n = 0;
        for (path, hash, mtime) in &self.entries {
            let bytes = match fs::read(path) {
                Ok(b) => b,
                Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
                Err(e) => return Err(e),
            };
            if <[u8; 32]>::from(Sha256::digest(&bytes)) == *hash {
                fs::File::options().write(true).open(path)?.set_modified(*mtime)?;
                n += 1;
            }
        }
        Ok(n)
    }
}
