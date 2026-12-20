//! Publishing an update: the signing key, the version, the manifest and the
//! signed checksums.
//!
//! Versions follow Vanadium's: Chromium's version plus a revision counted
//! from 0 for each Chromium version (`159.0.8154.112.1`), and the release's
//! git tag is that version. The build number underneath only ever grows; it
//! is what an installed app compares.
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
use sha2::{Digest as _, Sha256, Sha512};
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

/// A published release, as `gh release list` gives it.
#[derive(Debug, Clone, Copy)]
pub struct Published<'a> {
    pub tag: &'a str,
    pub title: &'a str,
}

/// Parses `gh release list --json tagName,name --jq '.[] | [.tagName, .name] | @tsv'`.
#[must_use]
pub fn parse_published(tsv: &str) -> Vec<Published<'_>> {
    tsv.lines().filter_map(|l| l.split_once('\t')).map(|(tag, title)| Published { tag, title }).collect()
}

/// The build number in a title such as "Tantalum 159.0.8154.112.1 (build 2)".
fn title_build(title: &str) -> Option<u64> {
    title.rsplit_once("(build ")?.1.strip_suffix(')')?.parse().ok()
}

/// The version in a title such as "Tantalum 159.0.8154.112.1 (build 2)".
fn title_version(title: &str) -> Option<&str> {
    title.strip_prefix(tantalum_patchset::product::NAME)?.trim_start().split(' ').next()
}

/// The next build number: one more than any published, read from the old
/// `tantalum-b<N>` tags and from every title's "(build N)".
#[must_use]
pub fn next_build(published: &[Published<'_>]) -> u64 {
    published
        .iter()
        .filter_map(|p| p.tag.strip_prefix(TAG_PREFIX).and_then(|n| n.parse().ok()).or_else(|| title_build(p.title)))
        .max()
        .unwrap_or(0)
        + 1
}

/// The next version for `chromium`: Chromium's version and the next revision,
/// from 0. A release titled with the bare Chromium version (build 1) counts
/// as revision 0.
#[must_use]
pub fn next_version(chromium: &str, published: &[Published<'_>]) -> String {
    let revision = published
        .iter()
        .filter_map(|p| title_version(p.title))
        .filter_map(|v| {
            if v == chromium { Some(0) } else { v.strip_prefix(chromium)?.strip_prefix('.')?.parse::<u32>().ok() }
        })
        .max()
        .map_or(0, |r| r + 1);
    format!("{chromium}.{revision}")
}

/// The release's title.
#[must_use]
pub fn title(version: &str, build: u64) -> String {
    format!("{} {version} (build {build})", tantalum_patchset::product::NAME)
}

/// The name of the remote in `git remote -v` output that points at GitHub's
/// `repository` (`owner/name`).
#[must_use]
pub fn remote_for(remotes: &str, repository: &str) -> Option<String> {
    remotes.lines().find_map(|line| {
        let mut parts = line.split_whitespace();
        let (name, url) = (parts.next()?, parts.next()?);
        let path = url.strip_prefix("https://github.com/").or_else(|| url.strip_prefix("git@github.com:"))?;
        (path.trim_end_matches(".git").trim_end_matches('/') == repository).then(|| name.to_owned())
    })
}

/// `SHA512SUMS` for `files`, in the format `shasum -a 512 -c` reads.
///
/// # Errors
/// An unreadable file.
pub fn checksums(files: &[&Path]) -> Result<String, String> {
    let mut out = String::new();
    for f in files {
        let bytes = fs::read(f).map_err(|e| format!("{}: {e}", f.display()))?;
        let name = f.file_name().and_then(|n| n.to_str()).ok_or("file has no name")?;
        out.push_str(&format!("{}  {name}\n", update::hex(&Sha512::digest(&bytes))));
    }
    Ok(out)
}

/// Checks every line of a verified `SHA512SUMS` against the files in `dir`.
fn check_sums(dir: &Path, sums: &str) -> Result<Vec<String>, String> {
    let mut names = Vec::new();
    for line in sums.lines() {
        let (hash, name) = line.split_once("  ").ok_or_else(|| format!("bad {} line: {line}", update::CHECKSUMS))?;
        if name.contains('/') || name.starts_with('.') {
            return Err(format!("{} names {name}", update::CHECKSUMS));
        }
        let bytes = fs::read(dir.join(name)).map_err(|e| format!("{name}: {e}"))?;
        if update::hex(&Sha512::digest(&bytes)) != hash {
            return Err(format!("{name} does not match its SHA-512 in {}", update::CHECKSUMS));
        }
        names.push(name.to_owned());
    }
    Ok(names)
}

/// The public keys as PEM, which `openssl pkeyutl` (3.5 or later) reads:
/// `(ml-dsa-87.pem, slh-dsa-shake-256s.pem)`.
///
/// # Errors
/// A key file not in the format of `macos/update-public-key.txt`.
pub fn public_keys_pem(text: &str) -> Result<(String, String), String> {
    const OIDS: [(&str, &[u8]); 2] = [
        // 2.16.840.1.101.3.4.3.19 and .30 (RFC 9881 and 9909).
        ("ml-dsa-87", &[0x60, 0x86, 0x48, 0x01, 0x65, 0x03, 0x04, 0x03, 0x13]),
        ("slh-dsa-shake-256s", &[0x60, 0x86, 0x48, 0x01, 0x65, 0x03, 0x04, 0x03, 0x1e]),
    ];
    let lines: Vec<&str> = text.lines().filter(|l| !l.trim().is_empty()).collect();
    let [ml, slh] = lines.as_slice() else { return Err("expected two key lines".into()) };
    let pem = |line: &str, (scheme, oid): (&str, &[u8])| -> Result<String, String> {
        let (name, value) = line.split_once(' ').ok_or("bad key line")?;
        if name != scheme {
            return Err(format!("expected {scheme}, found {name}"));
        }
        let raw = base64::engine::general_purpose::STANDARD.decode(value.trim()).map_err(|e| e.to_string())?;
        let algorithm = der(0x30, &der(0x06, oid));
        let key = der(0x03, &[&[0u8][..], &raw].concat());
        let spki = der(0x30, &[algorithm, key].concat());
        let body = base64::engine::general_purpose::STANDARD.encode(spki);
        let wrapped: Vec<&str> =
            body.as_bytes().chunks(64).map(|c| std::str::from_utf8(c).unwrap_or_default()).collect();
        Ok(format!("-----BEGIN PUBLIC KEY-----\n{}\n-----END PUBLIC KEY-----\n", wrapped.join("\n")))
    };
    Ok((pem(ml, OIDS[0])?, pem(slh, OIDS[1])?))
}

/// One DER element.
fn der(tag: u8, value: &[u8]) -> Vec<u8> {
    let mut out = vec![tag];
    let len = value.len();
    if len < 0x80 {
        out.push(u8::try_from(len).unwrap_or_default());
    } else {
        let bytes: Vec<u8> = len.to_be_bytes().into_iter().skip_while(|b| *b == 0).collect();
        out.push(0x80 | u8::try_from(bytes.len()).unwrap_or_default());
        out.extend(bytes);
    }
    out.extend_from_slice(value);
    out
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
/// against the built-in keys, then the image's size and SHA-256. Then the
/// signed `SHA512SUMS`, which every release after build 1 carries.
///
/// # Errors
/// A missing asset or any failed check.
pub fn verify_dir(dir: &Path) -> Result<Manifest, String> {
    verify_dir_with(dir, update::PUBLIC_KEY)
}

fn verify_dir_with(dir: &Path, public_key: &str) -> Result<Manifest, String> {
    let read = |name: &str| fs::read(dir.join(name)).map_err(|e| format!("{}: {e}", dir.join(name).display()));
    let text = |name: &str| String::from_utf8(read(name)?).map_err(|_| format!("{name} is not text"));
    let manifest = read(update::MANIFEST)?;
    let m = update::verify(&manifest, &text(update::SIGNATURE)?, public_key).map_err(|e| e.to_string())?;
    update::check_image(&dir.join(&m.image.name), &m.image).map_err(|e| e.to_string())?;
    if m.build == 1 && !dir.join(update::CHECKSUMS).exists() {
        return Ok(m);
    }
    let sums = text(update::CHECKSUMS)?;
    update::verify_checksums(sums.as_bytes(), &text(update::CHECKSUMS_SIGNATURE)?, public_key)
        .map_err(|e| format!("{}: {e}", update::CHECKSUMS))?;
    let names = check_sums(dir, &sums)?;
    for needed in [m.image.name.as_str(), update::MANIFEST] {
        if !names.iter().any(|n| n == needed) {
            return Err(format!("{} does not list {needed}", update::CHECKSUMS));
        }
    }
    Ok(m)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn published(rows: &[(&'static str, &'static str)]) -> Vec<Published<'static>> {
        rows.iter().map(|&(tag, title)| Published { tag, title }).collect()
    }

    #[test]
    fn build_numbers_keep_growing_across_the_tag_change() {
        assert_eq!(next_build(&[]), 1);
        let b1 = ("tantalum-b1", "Tantalum 159.0.8154.112 (build 1)");
        assert_eq!(next_build(&published(&[b1])), 2);
        let b2 = ("159.0.8154.112.1", "Tantalum 159.0.8154.112.1 (build 2)");
        assert_eq!(next_build(&published(&[b2, b1])), 3);
        let b3 = ("159.0.8154.112.2", "Tantalum 159.0.8154.112.2 (build 3)");
        assert_eq!(next_build(&published(&[b3, b2, b1])), 4, "two new-style releases in a row");
        assert_eq!(parse_published("159.0.8154.112.1\tTantalum 159.0.8154.112.1 (build 2)\n").len(), 1);
    }

    #[test]
    fn versions_count_revisions_per_chromium_version() {
        let b1 = ("tantalum-b1", "Tantalum 159.0.8154.112 (build 1)");
        assert_eq!(next_version("159.0.8154.112", &[]), "159.0.8154.112.0");
        assert_eq!(next_version("159.0.8154.112", &published(&[b1])), "159.0.8154.112.1", "build 1 is .0");
        let b2 = ("159.0.8154.112.1", "Tantalum 159.0.8154.112.1 (build 2)");
        assert_eq!(next_version("159.0.8154.112", &published(&[b2, b1])), "159.0.8154.112.2");
        assert_eq!(next_version("160.0.8200.10", &published(&[b2, b1])), "160.0.8200.10.0", "new Chromium starts at 0");
        // A longer version that merely starts with the same digits is another version.
        let other = ("159.0.8154.1120.4", "Tantalum 159.0.8154.1120.4 (build 9)");
        assert_eq!(next_version("159.0.8154.112", &published(&[other])), "159.0.8154.112.0");
        assert_eq!(title("159.0.8154.112.1", 2), "Tantalum 159.0.8154.112.1 (build 2)");
    }

    #[test]
    fn the_tag_goes_to_the_remote_for_the_repository() {
        let remotes = "origin\thttps://github.com/secureblue/Trivalent.git (push)\n\
                       private\tgit@github.com:cameronaaron/Tantalum-private.git (push)\n\
                       public\tgit@github.com:cameronaaron/Tantalum.git (push)\n";
        assert_eq!(remote_for(remotes, "cameronaaron/Tantalum").as_deref(), Some("public"));
        assert_eq!(remote_for(remotes, "cameronaaron/Nope"), None);
        assert_eq!(
            remote_for("p https://github.com/cameronaaron/Tantalum (push)", "cameronaaron/Tantalum").as_deref(),
            Some("p")
        );
    }

    #[test]
    fn the_pem_keys_are_the_built_in_keys() {
        let (ml, slh) = public_keys_pem(update::PUBLIC_KEY).unwrap();
        let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../macos/update-keys");
        assert_eq!(fs::read_to_string(dir.join("ml-dsa-87.pem")).unwrap(), ml, "regenerate with `release pem-keys`");
        assert_eq!(fs::read_to_string(dir.join("slh-dsa-shake-256s.pem")).unwrap(), slh);
        // SubjectPublicKeyInfo lengths: 2592- and 64-byte keys.
        let der = |pem: &str| {
            let body: String = pem.lines().filter(|l| !l.starts_with("-----")).collect();
            base64::engine::general_purpose::STANDARD.decode(body).unwrap()
        };
        assert_eq!(der(&ml).len(), 2592 + 22);
        assert_eq!(der(&slh).len(), 64 + 18);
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

    /// A release folder for `build`, signed with `key`; returns its public key.
    fn release_folder(dir: &Path, build: u64, key: &ReleaseKeys) -> String {
        let image = dir.join("Tantalum-159.0.8154.112.1.dmg");
        fs::write(&image, b"image bytes").unwrap();
        let m = manifest(&image, build, "159.0.8154.112.1", &"a".repeat(40), &"cd".repeat(20), "").unwrap();
        let bytes = m.to_bytes().unwrap();
        fs::write(dir.join(update::MANIFEST), &bytes).unwrap();
        fs::write(dir.join(update::SIGNATURE), update::sign(&bytes, key).unwrap()).unwrap();
        let sums = checksums(&[&image, &dir.join(update::MANIFEST)]).unwrap();
        fs::write(dir.join(update::CHECKSUMS), &sums).unwrap();
        fs::write(dir.join(update::CHECKSUMS_SIGNATURE), update::sign_checksums(sums.as_bytes(), key).unwrap())
            .unwrap();
        update::public_key_text(key)
    }

    #[test]
    fn later_releases_need_signed_checksums_that_match() {
        let key = ReleaseKeys::from_seeds(&[5; 32], &[5; 96]);
        let dir = tempfile::tempdir().unwrap();
        let public = release_folder(dir.path(), 2, &key);
        verify_dir_with(dir.path(), &public).unwrap();
        let sums = fs::read_to_string(dir.path().join(update::CHECKSUMS)).unwrap();
        assert!(sums.lines().all(|l| l.split_once("  ").is_some_and(|(h, _)| h.len() == 128)), "{sums}");

        // A line changed after signing.
        fs::write(dir.path().join(update::CHECKSUMS), sums.replacen('a', "b", 1)).unwrap();
        assert!(verify_dir_with(dir.path(), &public).unwrap_err().contains("do not verify"));
        // Sums that don't list the image, signed properly.
        let only_manifest: String =
            sums.lines().filter(|l| l.ends_with(update::MANIFEST)).map(|l| format!("{l}\n")).collect();
        fs::write(dir.path().join(update::CHECKSUMS), &only_manifest).unwrap();
        fs::write(
            dir.path().join(update::CHECKSUMS_SIGNATURE),
            update::sign_checksums(only_manifest.as_bytes(), &key).unwrap(),
        )
        .unwrap();
        assert!(verify_dir_with(dir.path(), &public).unwrap_err().contains("does not list"));
        // No sums at all: only build 1 may go without.
        fs::remove_file(dir.path().join(update::CHECKSUMS)).unwrap();
        assert!(verify_dir_with(dir.path(), &public).unwrap_err().contains(update::CHECKSUMS));
        let old = tempfile::tempdir().unwrap();
        release_folder(old.path(), 1, &key);
        fs::remove_file(old.path().join(update::CHECKSUMS)).unwrap();
        verify_dir_with(old.path(), &public).unwrap();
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
