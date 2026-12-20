//! Publishing an update: the signing key, the build number, the manifest.
//!
//! The private keys are two seeds (ML-DSA-87 and SLH-DSA-SHAKE-256s), base64,
//! in a file only its owner can read ([`key_path`], outside the repository).
//! The matching public keys are `macos/update-public-key.txt`, built into
//! every app; see `tantalum_launcher::update` for what the app checks.

use std::fs;
use std::io::Write as _;
use std::os::unix::fs::{OpenOptionsExt as _, PermissionsExt as _};
use std::path::{Path, PathBuf};

use base64::Engine as _;
use sha2::{Digest as _, Sha256};
use tantalum_launcher::update::{self, Image, Manifest, ReleaseKeys, TAG_PREFIX};

/// Where the release-signing keys live: `$TANTALUM_UPDATE_KEYS`, else
/// `~/.config/tantalum/update-signing-keys`.
#[must_use]
pub fn key_path(home: &Path) -> PathBuf {
    std::env::var_os("TANTALUM_UPDATE_KEYS")
        .map_or_else(|| home.join(".config/tantalum/update-signing-keys"), PathBuf::from)
}

const ML_DSA_SEED: &str = "ml-dsa-87-seed";
const SLH_DSA_SEED: &str = "slh-dsa-shake-256s-seed";

/// Creates new signing keys at `path` (owner-only) and returns them.
/// Refuses to replace existing keys: apps already shipped trust only those.
///
/// # Errors
/// Existing keys, a failed random source, or I/O.
pub fn create_key(path: &Path) -> Result<ReleaseKeys, String> {
    if path.exists() {
        return Err(format!(
            "{} already exists; apps already released trust it, so it is not replaced",
            path.display()
        ));
    }
    let mut ml = [0u8; 32];
    let mut slh = [0u8; 96];
    getrandom::fill(&mut ml).map_err(|e| format!("random source: {e}"))?;
    getrandom::fill(&mut slh).map_err(|e| format!("random source: {e}"))?;
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        fs::set_permissions(dir, fs::Permissions::from_mode(0o700)).map_err(|e| format!("{}: {e}", dir.display()))?;
    }
    let mut f = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)
        .map_err(|e| format!("{}: {e}", path.display()))?;
    let b64 = |b: &[u8]| base64::engine::general_purpose::STANDARD.encode(b);
    write!(f, "{ML_DSA_SEED} {}\n{SLH_DSA_SEED} {}\n", b64(&ml), b64(&slh))
        .map_err(|e| format!("{}: {e}", path.display()))?;
    Ok(ReleaseKeys::from_seeds(&ml, &slh))
}

/// Reads the signing keys, refusing a file others could read.
///
/// # Errors
/// A missing, unreadable, malformed or group/world-readable key file.
pub fn read_key(path: &Path) -> Result<ReleaseKeys, String> {
    let meta = fs::metadata(path)
        .map_err(|e| format!("{}: {e}; create one with `tantalum-build release keygen`", path.display()))?;
    if meta.permissions().mode() & 0o077 != 0 {
        return Err(format!("{} can be read by others; chmod 600 it", path.display()));
    }
    let text = fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let bad = || format!("{} is not a Tantalum release key file", path.display());
    let field = |name: &str| -> Option<Vec<u8>> {
        let line = text.lines().find_map(|l| l.strip_prefix(name)?.strip_prefix(' '))?;
        base64::engine::general_purpose::STANDARD.decode(line.trim()).ok()
    };
    let ml: [u8; 32] = field(ML_DSA_SEED).and_then(|v| v.try_into().ok()).ok_or_else(bad)?;
    let slh: [u8; 96] = field(SLH_DSA_SEED).and_then(|v| v.try_into().ok()).ok_or_else(bad)?;
    Ok(ReleaseKeys::from_seeds(&ml, &slh))
}

/// The next build number: one more than the highest `tantalum-b<N>` tag.
#[must_use]
pub fn next_build<'a>(tags: impl IntoIterator<Item = &'a str>) -> u64 {
    tags.into_iter().filter_map(|t| t.strip_prefix(TAG_PREFIX)?.parse::<u64>().ok()).max().unwrap_or(0) + 1
}

/// The tag for a build.
#[must_use]
pub fn tag(build: u64) -> String {
    format!("{TAG_PREFIX}{build}")
}

/// The manifest for a packaged image.
///
/// # Errors
/// An unreadable image.
pub fn manifest(
    image: &Path,
    build: u64,
    version: &str,
    commit: &str,
    cdhash: &str,
    notes: &str,
) -> Result<Manifest, String> {
    let bytes = fs::read(image).map_err(|e| format!("{}: {e}", image.display()))?;
    let name = image.file_name().and_then(|n| n.to_str()).ok_or("image has no file name")?.to_owned();
    Ok(Manifest {
        product: tantalum_patchset::product::NAME.into(),
        build,
        version: version.into(),
        commit: commit.into(),
        image: Image { name, size: bytes.len() as u64, sha256: update::hex(&Sha256::digest(&bytes)) },
        cdhash: cdhash.into(),
        notes: notes.into(),
    })
}

/// Checks the release assets in `dir` as the launcher does: both signatures
/// against the built-in keys, then the image's size and SHA-256.
///
/// # Errors
/// A missing asset or any failed check.
pub fn verify_dir(dir: &Path) -> Result<Manifest, String> {
    let read = |name: &str| fs::read(dir.join(name)).map_err(|e| format!("{}: {e}", dir.join(name).display()));
    let manifest = read(update::MANIFEST)?;
    let signature = String::from_utf8(read(update::SIGNATURE)?).map_err(|_| "the signature file is not text")?;
    let m = update::verify(&manifest, &signature, update::PUBLIC_KEY).map_err(|e| e.to_string())?;
    update::check_image(&dir.join(&m.image.name), &m.image).map_err(|e| e.to_string())?;
    Ok(m)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn build_numbers_follow_the_highest_tag() {
        assert_eq!(next_build([]), 1);
        assert_eq!(next_build(["tantalum-b3", "tantalum-b12", "v1.0", "tantalum-bx"]), 13);
        assert_eq!(tag(13), "tantalum-b13");
    }

    #[test]
    fn a_key_is_created_once_owner_only_and_reads_back() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("cfg/update-signing-key");
        let key = create_key(&path).unwrap();
        assert_eq!(fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600);
        assert_eq!(update::public_key_text(&read_key(&path).unwrap()), update::public_key_text(&key));
        assert!(create_key(&path).unwrap_err().contains("already exists"), "never replaced");
        fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
        assert!(read_key(&path).unwrap_err().contains("read by others"));
    }

    #[test]
    fn a_manifest_signed_here_verifies_in_the_app() {
        let dir = tempfile::tempdir().unwrap();
        let image = dir.path().join("Tantalum-159.0.8154.112-b2.dmg");
        fs::write(&image, b"image bytes").unwrap();
        let m = manifest(&image, 2, "159.0.8154.112", &"a".repeat(40), &"cd".repeat(20), "Notes.").unwrap();
        let key = ReleaseKeys::from_seeds(&[7; 32], &[7; 96]);
        let bytes = m.to_bytes().unwrap();
        let verified =
            update::verify(&bytes, &update::sign(&bytes, &key).unwrap(), &update::public_key_text(&key)).unwrap();
        assert_eq!(verified, m);
        update::check_image(&image, &verified.image).unwrap();
    }

    #[test]
    fn a_release_folder_verifies_only_with_the_built_in_keys_and_its_image() {
        let dir = tempfile::tempdir().unwrap();
        let image = dir.path().join("Tantalum-159.0.8154.112-b2.dmg");
        fs::write(&image, b"image bytes").unwrap();
        let m = manifest(&image, 2, "159.0.8154.112", &"a".repeat(40), &"cd".repeat(20), "").unwrap();
        let bytes = m.to_bytes().unwrap();
        fs::write(dir.path().join(update::MANIFEST), &bytes).unwrap();
        // Signed with a key the app doesn't carry: refused.
        let stranger = ReleaseKeys::from_seeds(&[9; 32], &[9; 96]);
        fs::write(dir.path().join(update::SIGNATURE), update::sign(&bytes, &stranger).unwrap()).unwrap();
        assert!(verify_dir(dir.path()).unwrap_err().contains("do not verify"));
        // Missing pieces are named.
        fs::remove_file(dir.path().join(update::SIGNATURE)).unwrap();
        assert!(verify_dir(dir.path()).unwrap_err().contains(update::SIGNATURE));
    }
}
