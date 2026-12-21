//! Updates: what a release is and how it's checked before install.
//!
//! A release is tagged `tantalum-b<build>` and carries the disk image,
//! `manifest.json` and `manifest.json.sig`, which holds an ML-DSA-87 and an
//! SLH-DSA-SHAKE-256s signature over the manifest; both must verify. The
//! launcher also requires a newer build, a matching image hash, and an app
//! with the right bundle ID, build number and Team ID. All the decisions are
//! here and tested; `update_io.rs` does the I/O.

use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};

use base64::Engine as _;
use ml_dsa::MlDsa87;
use serde::{Deserialize, Serialize};
use sha2::{Digest as _, Sha256};
use signature::{Keypair as _, SignatureEncoding as _};
use slh_dsa::Shake256s;
use tantalum_patchset::product;
use thiserror::Error;

/// The release-signing public keys, one `<scheme> <base64>` line each, from
/// `macos/update-public-key.txt`. `tantalum-build release keygen` writes it
/// and keeps the private keys outside the repository.
pub const PUBLIC_KEY: &str = include_str!("../../../macos/update-public-key.txt");

/// `owner/name` of the repository whose releases are updates.
pub const REPOSITORY: &str = "cameronaaron/Tantalum";

/// Release tags are this prefix and the build number.
pub const TAG_PREFIX: &str = "tantalum-b";
pub const MANIFEST: &str = "manifest.json";
pub const SIGNATURE: &str = "manifest.json.sig";
/// The release's checksums, in `shasum -a 512` format.
pub const CHECKSUMS: &str = "SHA512SUMS";
pub const CHECKSUMS_SIGNATURE: &str = "SHA512SUMS.sig";
/// Inside the app: the build number, written by `tantalum-build package`.
pub const BUILD_FILE: &str = "Contents/Resources/tantalum-build";
/// Keychain item holding the read-only GitHub token updates are fetched with.
pub const TOKEN_SERVICE: &str = "io.github.cameronaaron.Tantalum.update";
pub const TOKEN_ACCOUNT: &str = "github";

/// Both signatures cover this context too, so they can't be reused from any
/// other thing the keys might sign.
const CONTEXT: &[u8] = b"tantalum-update-manifest-v1";
/// The context for a release's `SHA512SUMS`, so neither signature can stand
/// in for the other.
const CHECKSUMS_CONTEXT: &[u8] = b"tantalum-release-checksums-v1";
const ML_DSA: &str = "ml-dsa-87";
const SLH_DSA: &str = "slh-dsa-shake-256s";

#[derive(Debug, Error, PartialEq, Eq)]
pub enum UpdateError {
    #[error("the update's signature file is malformed")]
    BadSignatureEncoding,
    #[error("the built-in update keys are malformed")]
    BadPublicKey,
    #[error("the update's signatures do not verify: it was not signed with this product's release keys")]
    SignatureMismatch,
    #[error("signing failed")]
    SigningFailed,
    #[error("the update manifest is malformed: {0}")]
    BadManifest(String),
    #[error("the update is for {0:?}, not this product")]
    WrongProduct(String),
    #[error("the disk image is {got} bytes, the manifest says {want}")]
    WrongSize { got: u64, want: u64 },
    #[error("the disk image's SHA-256 is {got}, the manifest says {want}")]
    WrongHash { got: String, want: String },
    #[error("the release has no {0} asset")]
    MissingAsset(String),
    #[error("the GitHub release answer is malformed: {0}")]
    BadRelease(String),
    #[error("the staged app is {0}")]
    BadStagedApp(String),
    #[error("{0}: {1}")]
    Io(PathBuf, String),
}

fn io(path: &Path) -> impl FnOnce(std::io::Error) -> UpdateError + '_ {
    move |e| UpdateError::Io(path.to_path_buf(), e.to_string())
}

/// The disk image a manifest describes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Image {
    pub name: String,
    pub size: u64,
    pub sha256: String,
}

/// What a release says about itself, signed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Manifest {
    pub product: String,
    /// Increases with every release; the only thing compared.
    pub build: u64,
    /// Chromium's version, shown to the user.
    pub version: String,
    /// The commit the app was built from.
    pub commit: String,
    pub image: Image,
    /// The released app's code directory hash (`codesign -dvvv`, `CDHash=`),
    /// lowercase hex. It covers the app's whole sealed contents, so an
    /// installed copy whose hash matches, and whose signature verifies, is
    /// the released app byte for byte, however it got to the disk.
    pub cdhash: String,
    pub notes: String,
}

/// Escapes `text` for HTML element content and attribute values.
fn escape_html(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            c => out.push(c),
        }
    }
    out
}

/// The page shown once after an update installs, as a `data:` URL the
/// browser opens at launch: the new version and the release notes from the
/// signed manifest. Every manifest field is escaped, so the page carries no
/// markup or script of the manifest's, and it is written nowhere on disk.
#[must_use]
pub fn whats_new_url(m: &Manifest) -> String {
    let name = escape_html(product::NAME);
    let version = escape_html(&m.version);
    let notes = if m.notes.trim().is_empty() { "No notes for this release.".to_owned() } else { escape_html(&m.notes) };
    let html = format!(
        "<!doctype html><meta charset=utf-8><title>What's new in {name}</title>\
         <style>body{{font:15px -apple-system,system-ui,sans-serif;max-width:40em;margin:3em auto;padding:0 1em;\
         color-scheme:light dark}}pre{{white-space:pre-wrap;font:inherit}}</style>\
         <h1>{name} is up to date</h1><p>Version {version}, build {build}.</p><h2>What's new</h2><pre>{notes}</pre>",
        build = m.build,
    );
    format!("data:text/html;charset=utf-8;base64,{}", base64::engine::general_purpose::STANDARD.encode(html))
}

/// Whether `s` is a code directory hash: 40 (SHA-1) or 64 (SHA-256)
/// lowercase hex digits.
#[must_use]
pub fn is_cdhash(s: &str) -> bool {
    matches!(s.len(), 40 | 64) && s.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// The `CDHash=` line of `codesign -dvvv` output, lowercased.
#[must_use]
pub fn parse_cdhash(codesign_output: &str) -> Option<String> {
    codesign_output
        .lines()
        .find_map(|l| l.strip_prefix("CDHash="))
        .map(|h| h.trim().to_ascii_lowercase())
        .filter(|h| is_cdhash(h))
}

impl Manifest {
    /// The manifest as the bytes that get signed.
    ///
    /// # Errors
    /// Never in practice; serialization of these types cannot fail.
    pub fn to_bytes(&self) -> Result<Vec<u8>, UpdateError> {
        let mut v = serde_json::to_vec_pretty(self).map_err(|e| UpdateError::BadManifest(e.to_string()))?;
        v.push(b'\n');
        Ok(v)
    }
}

/// The release-signing keys. Both sign every manifest.
pub struct ReleaseKeys {
    ml_dsa: ml_dsa::SigningKey<MlDsa87>,
    slh_dsa: slh_dsa::SigningKey<Shake256s>,
}

impl std::fmt::Debug for ReleaseKeys {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("ReleaseKeys(..)")
    }
}

impl ReleaseKeys {
    /// Keys from their seeds: 32 bytes for ML-DSA, and SLH-DSA's secret
    /// seed, PRF key and public seed (32 bytes each).
    #[must_use]
    pub fn from_seeds(ml_dsa: &[u8; 32], slh_dsa: &[u8; 96]) -> Self {
        let (sk_seed, rest) = slh_dsa.split_at(32);
        let (sk_prf, pk_seed) = rest.split_at(32);
        Self {
            ml_dsa: ml_dsa::SigningKey::from_seed(&ml_dsa::Seed::from(*ml_dsa)),
            slh_dsa: slh_dsa::SigningKey::slh_keygen_internal(sk_seed, sk_prf, pk_seed),
        }
    }
}

fn b64(bytes: &[u8]) -> String {
    base64::engine::general_purpose::STANDARD.encode(bytes)
}

/// Splits `ml-dsa-87 <b64>` and `slh-dsa-shake-256s <b64>` lines, in that
/// order and nothing else, into their bytes.
fn two_lines(text: &str) -> Option<(Vec<u8>, Vec<u8>)> {
    let mut lines = text.lines().filter(|l| !l.trim().is_empty());
    let mut field = |scheme: &str| {
        let (name, value) = lines.next()?.trim().split_once(' ')?;
        if name != scheme {
            return None;
        }
        base64::engine::general_purpose::STANDARD.decode(value.trim()).ok()
    };
    let pair = (field(ML_DSA)?, field(SLH_DSA)?);
    lines.next().is_none().then_some(pair)
}

/// Signs manifest bytes; returns the signature file's contents.
///
/// # Errors
/// [`UpdateError::SigningFailed`], which a fixed short context never causes.
pub fn sign(manifest: &[u8], keys: &ReleaseKeys) -> Result<String, UpdateError> {
    sign_with(manifest, CONTEXT, keys)
}

/// Signs a release's `SHA512SUMS`; returns the `.sig` file's contents.
///
/// # Errors
/// As for [`sign`].
pub fn sign_checksums(checksums: &[u8], keys: &ReleaseKeys) -> Result<String, UpdateError> {
    sign_with(checksums, CHECKSUMS_CONTEXT, keys)
}

fn sign_with(bytes: &[u8], context: &[u8], keys: &ReleaseKeys) -> Result<String, UpdateError> {
    let ml = keys.ml_dsa.expanded_key().sign_deterministic(bytes, context).map_err(|_| UpdateError::SigningFailed)?;
    let slh = keys.slh_dsa.try_sign_with_context(bytes, context, None).map_err(|_| UpdateError::SigningFailed)?;
    Ok(format!("{ML_DSA} {}\n{SLH_DSA} {}\n", b64(&ml.to_bytes()), b64(&slh.to_vec())))
}

/// The public keys, in the format of `macos/update-public-key.txt`.
#[must_use]
pub fn public_key_text(keys: &ReleaseKeys) -> String {
    format!(
        "{ML_DSA} {}\n{SLH_DSA} {}\n",
        b64(&keys.ml_dsa.verifying_key().encode()),
        b64(&keys.slh_dsa.verifying_key().to_bytes())
    )
}

/// Verifies `signature` (the `.sig` file's text) over `manifest` with
/// `public_key`, then parses the manifest. Both signatures must verify, and
/// nothing in an unverified manifest is read.
///
/// # Errors
/// Any [`UpdateError`] about the keys, the signatures or the manifest.
pub fn verify(manifest: &[u8], signature: &str, public_key: &str) -> Result<Manifest, UpdateError> {
    verify_with(manifest, signature, public_key, CONTEXT)?;
    let m: Manifest = serde_json::from_slice(manifest).map_err(|e| UpdateError::BadManifest(e.to_string()))?;
    if m.product != product::NAME {
        return Err(UpdateError::WrongProduct(m.product));
    }
    if m.image.name.contains('/')
        || m.image.name.starts_with('.')
        || m.image.sha256.len() != 64
        || !is_cdhash(&m.cdhash)
    {
        return Err(UpdateError::BadManifest(format!("image {:?}", m.image)));
    }
    Ok(m)
}

/// Verifies a release's `SHA512SUMS` against its `.sig` text; both
/// signatures must verify.
///
/// # Errors
/// As for [`verify`], before any manifest is read.
pub fn verify_checksums(checksums: &[u8], signature: &str, public_key: &str) -> Result<(), UpdateError> {
    verify_with(checksums, signature, public_key, CHECKSUMS_CONTEXT)
}

fn verify_with(bytes: &[u8], signature: &str, public_key: &str, context: &[u8]) -> Result<(), UpdateError> {
    let (ml_key, slh_key) = two_lines(public_key).ok_or(UpdateError::BadPublicKey)?;
    let ml_key = ml_dsa::EncodedVerifyingKey::<MlDsa87>::try_from(ml_key.as_slice())
        .map(|k| ml_dsa::VerifyingKey::decode(&k))
        .map_err(|_| UpdateError::BadPublicKey)?;
    let slh_key =
        slh_dsa::VerifyingKey::<Shake256s>::try_from(slh_key.as_slice()).map_err(|_| UpdateError::BadPublicKey)?;
    let (ml_sig, slh_sig) = two_lines(signature).ok_or(UpdateError::BadSignatureEncoding)?;
    let ml_sig =
        ml_dsa::Signature::<MlDsa87>::try_from(ml_sig.as_slice()).map_err(|_| UpdateError::BadSignatureEncoding)?;
    let slh_sig =
        slh_dsa::Signature::<Shake256s>::try_from(slh_sig.as_slice()).map_err(|_| UpdateError::BadSignatureEncoding)?;
    let ml_ok = ml_key.verify_with_context(bytes, context, &ml_sig);
    let slh_ok = slh_key.try_verify_with_context(bytes, context, &slh_sig).is_ok();
    if ml_ok && slh_ok { Ok(()) } else { Err(UpdateError::SignatureMismatch) }
}

/// Whether the app with this bundle ID takes updates. Only the product's own
/// ID does: a test copy or a build renamed to another ID keeps the code it
/// was built from, so it is never swapped for a release.
#[must_use]
pub fn updates_bundle(bundle_id: Option<&str>) -> bool {
    bundle_id == Some(product::BUNDLE_ID)
}

/// Whether a verified manifest is an update for `installed_build`.
#[must_use]
pub fn is_newer(m: &Manifest, installed_build: u64) -> bool {
    m.build > installed_build
}

/// Checks a downloaded image against its manifest.
///
/// # Errors
/// [`UpdateError::WrongSize`], [`UpdateError::WrongHash`] or I/O.
pub fn check_image(path: &Path, image: &Image) -> Result<(), UpdateError> {
    check_image_bytes(&fs::read(path).map_err(io(path))?, image)
}

/// Checks an image's bytes, already in memory, against its manifest; the
/// same bytes can then be written somewhere only this process uses.
///
/// # Errors
/// [`UpdateError::WrongSize`] or [`UpdateError::WrongHash`].
pub fn check_image_bytes(bytes: &[u8], image: &Image) -> Result<(), UpdateError> {
    let got = bytes.len() as u64;
    if got != image.size {
        return Err(UpdateError::WrongSize { got, want: image.size });
    }
    let hash = hex(&Sha256::digest(bytes));
    if !hash.eq_ignore_ascii_case(&image.sha256) {
        return Err(UpdateError::WrongHash { got: hash, want: image.sha256.clone() });
    }
    Ok(())
}

#[must_use]
pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().fold(String::with_capacity(bytes.len() * 2), |mut s, b| {
        let _ = write!(s, "{b:02x}");
        s
    })
}

/// The build number recorded in an app, or 0 for an app without one (a
/// development build: any release replaces it only when asked to check).
#[must_use]
pub fn installed_build(app: &Path) -> u64 {
    fs::read_to_string(app.join(BUILD_FILE)).ok().and_then(|s| s.trim().parse().ok()).unwrap_or(0)
}

/// Asset IDs of a release, from the GitHub API's release object.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Assets {
    pub tag: String,
    pub manifest: u64,
    pub signature: u64,
    /// Every asset by name, to find the image the manifest names.
    pub all: Vec<(String, u64)>,
}

impl Assets {
    /// Parses `GET /repos/{repo}/releases/latest`.
    ///
    /// # Errors
    /// [`UpdateError::BadRelease`] or [`UpdateError::MissingAsset`].
    pub fn parse(json: &[u8]) -> Result<Self, UpdateError> {
        let v: serde_json::Value = serde_json::from_slice(json).map_err(|e| UpdateError::BadRelease(e.to_string()))?;
        let tag = v["tag_name"].as_str().ok_or_else(|| UpdateError::BadRelease("no tag_name".into()))?.to_owned();
        let mut all = Vec::new();
        for a in v["assets"].as_array().ok_or_else(|| UpdateError::BadRelease("no assets".into()))? {
            let (Some(name), Some(id)) = (a["name"].as_str(), a["id"].as_u64()) else {
                return Err(UpdateError::BadRelease("an asset without name or id".into()));
            };
            all.push((name.to_owned(), id));
        }
        let find = |n: &str| all.iter().find(|(name, _)| name == n).map(|(_, id)| *id);
        Ok(Self {
            manifest: find(MANIFEST).ok_or_else(|| UpdateError::MissingAsset(MANIFEST.into()))?,
            signature: find(SIGNATURE).ok_or_else(|| UpdateError::MissingAsset(SIGNATURE.into()))?,
            tag,
            all,
        })
    }

    /// The ID of the asset called `name`.
    ///
    /// # Errors
    /// [`UpdateError::MissingAsset`].
    pub fn id_of(&self, name: &str) -> Result<u64, UpdateError> {
        self.all
            .iter()
            .find(|(n, _)| n == name)
            .map(|(_, id)| *id)
            .ok_or_else(|| UpdateError::MissingAsset(name.into()))
    }
}

/// A curl config (read with `curl -K -`) for one GitHub API request. A
/// public repository needs no token; one is sent only if the user stored
/// it, and it never appears in a command line other processes can read.
///
/// # Errors
/// [`UpdateError::BadRelease`] for a token, URL or media type containing a
/// character that could break out of the config line.
pub fn curl_config(url: &str, token: Option<&str>, accept: &str) -> Result<String, UpdateError> {
    let plain =
        |s: &str, extra: &str| !s.is_empty() && s.chars().all(|c| c.is_ascii_alphanumeric() || extra.contains(c));
    if !plain(url, ":/._-") || !url.starts_with("https://") || !plain(accept, "/.+-") {
        return Err(UpdateError::BadRelease(format!("refusing to request {url:?} as {accept:?}")));
    }
    let mut config = format!("url = \"{url}\"\n");
    if let Some(token) = token.map(str::trim) {
        if !plain(token, "_") {
            return Err(UpdateError::BadRelease("the update token has characters a GitHub token cannot".into()));
        }
        let _ = writeln!(config, "header = \"Authorization: Bearer {token}\"");
    }
    let _ = write!(config, "header = \"Accept: {accept}\"\nheader = \"X-GitHub-Api-Version: 2022-11-28\"\n");
    Ok(config)
}

/// Where updates are staged for the app at `app`: beside it, so the final
/// swap is two renames on one volume.
#[must_use]
pub fn staging_dir(app: &Path) -> PathBuf {
    let name = app.file_name().map_or_else(|| product::APP_BUNDLE.into(), |n| n.to_string_lossy().into_owned());
    app.with_file_name(format!(".{name}.update"))
}

/// Where a staged update keeps the signed files it was fetched as. Nothing
/// else in the staging folder is trusted: it sits beside the app, outside the
/// bundle macOS protects, so anything running as the user could write there.
pub const STAGED_IMAGE: &str = "image.dmg";

/// Puts `new` in place of `current`, keeping the old app at the returned
/// path until the caller has checked the result and calls [`finish_swap`]
/// or [`undo_swap`]. If the second rename fails, the first is undone, so the
/// installed app is never left missing.
///
/// # Errors
/// [`UpdateError::BadStagedApp`] for a `new` that is not an app bundle;
/// [`UpdateError::Io`] for a rename that failed (after rolling back).
pub fn swap(new: &Path, current: &Path) -> Result<PathBuf, UpdateError> {
    if !new.join("Contents/Info.plist").is_file() {
        return Err(UpdateError::BadStagedApp(format!("{} has no Contents/Info.plist", new.display())));
    }
    let aside = current.with_file_name(format!(
        ".{}.old",
        current.file_name().map_or_else(String::new, |n| n.to_string_lossy().into_owned())
    ));
    if aside.exists() {
        fs::remove_dir_all(&aside).map_err(io(&aside))?;
    }
    fs::rename(current, &aside).map_err(io(current))?;
    if let Err(e) = fs::rename(new, current) {
        let _ = fs::rename(&aside, current);
        return Err(UpdateError::Io(new.to_path_buf(), e.to_string()));
    }
    Ok(aside)
}

/// Removes the old app once the new one checked out.
pub fn finish_swap(aside: &Path) {
    let _ = fs::remove_dir_all(aside);
}

/// Puts the old app back after the new one failed its check.
///
/// # Errors
/// [`UpdateError::Io`] if a rename fails.
pub fn undo_swap(aside: &Path, current: &Path) -> Result<(), UpdateError> {
    let failed = current.with_file_name(format!(
        ".{}.failed",
        current.file_name().map_or_else(String::new, |n| n.to_string_lossy().into_owned())
    ));
    let _ = fs::remove_dir_all(&failed);
    fs::rename(current, &failed).map_err(io(current))?;
    fs::rename(aside, current).map_err(io(aside))?;
    let _ = fs::remove_dir_all(&failed);
    Ok(())
}

#[cfg(test)]
mod bundle_tests {
    use super::*;

    #[test]
    fn only_the_products_own_bundle_takes_updates() {
        assert!(updates_bundle(Some(product::BUNDLE_ID)));
        assert!(!updates_bundle(Some(&format!("{}.test", product::BUNDLE_ID))));
        assert!(!updates_bundle(Some("org.example.Fork")));
        assert!(!updates_bundle(None));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(seed: u8) -> ReleaseKeys {
        ReleaseKeys::from_seeds(&[seed; 32], &[seed; 96])
    }

    fn manifest(build: u64) -> Manifest {
        Manifest {
            product: product::NAME.into(),
            build,
            version: "159.0.8154.112".into(),
            commit: "c".repeat(40),
            image: Image {
                name: "Tantalum-159.0.8154.112-b7.dmg".into(),
                size: 3,
                sha256: hex(&Sha256::digest(b"dmg")),
            },
            cdhash: "ab".repeat(20),
            notes: "Fixes.".into(),
        }
    }

    #[test]
    fn a_signed_manifest_verifies_and_round_trips() {
        let k = key(1);
        let bytes = manifest(7).to_bytes().unwrap();
        let m = verify(&bytes, &sign(&bytes, &k).unwrap(), &public_key_text(&k)).unwrap();
        assert_eq!(m, manifest(7));
    }

    #[test]
    fn a_changed_byte_or_another_key_is_refused() {
        let k = key(1);
        let bytes = manifest(7).to_bytes().unwrap();
        let sig = sign(&bytes, &k).unwrap();
        let mut tampered = bytes.clone();
        let i = tampered.iter().position(|b| *b == b'7').unwrap();
        tampered[i] = b'9';
        assert_eq!(verify(&tampered, &sig, &public_key_text(&k)), Err(UpdateError::SignatureMismatch));
        assert_eq!(verify(&bytes, &sig, &public_key_text(&key(2))), Err(UpdateError::SignatureMismatch));
        // Each context only verifies its own kind of file.
        let sums = sign_checksums(&bytes, &k).unwrap();
        assert_eq!(verify(&bytes, &sums, &public_key_text(&k)), Err(UpdateError::SignatureMismatch));
        assert_eq!(verify_checksums(&bytes, &sig, &public_key_text(&k)), Err(UpdateError::SignatureMismatch));
        verify_checksums(&bytes, &sums, &public_key_text(&k)).unwrap();
        assert_eq!(verify(&bytes, "not base64!", &public_key_text(&k)), Err(UpdateError::BadSignatureEncoding));
        assert_eq!(verify(&bytes, &sig, "AAAA"), Err(UpdateError::BadPublicKey));
    }

    #[test]
    fn each_signature_is_required_on_its_own() {
        let (k, other) = (key(1), key(2));
        let bytes = manifest(7).to_bytes().unwrap();
        let ours = sign(&bytes, &k).unwrap();
        let theirs = sign(&bytes, &other).unwrap();
        let line = |sig: &str, n: usize| sig.lines().nth(n).unwrap().to_owned();
        let public = public_key_text(&k);
        // One valid signature beside one from another key is refused, either way round.
        for mixed in [
            format!("{}\n{}\n", line(&ours, 0), line(&theirs, 1)),
            format!("{}\n{}\n", line(&theirs, 0), line(&ours, 1)),
        ] {
            assert_eq!(verify(&bytes, &mixed, &public), Err(UpdateError::SignatureMismatch));
        }
        // So is a file missing a line, with the lines swapped, or with an extra line.
        for broken in [
            line(&ours, 0),
            line(&ours, 1),
            format!("{}\n{}\n", line(&ours, 1), line(&ours, 0)),
            format!("{ours}{}\n", line(&ours, 1)),
        ] {
            assert_eq!(verify(&bytes, &broken, &public), Err(UpdateError::BadSignatureEncoding), "{broken:.40}");
        }
    }

    #[test]
    fn a_signature_made_for_something_else_is_refused() {
        // The same keys signing the same bytes under another context must not verify.
        let k = key(1);
        let bytes = manifest(7).to_bytes().unwrap();
        let ml = k.ml_dsa.expanded_key().sign_deterministic(&bytes, b"other").unwrap();
        let slh = k.slh_dsa.try_sign_with_context(&bytes, b"other", None).unwrap();
        let sig = format!("{ML_DSA} {}\n{SLH_DSA} {}\n", b64(&ml.to_bytes()), b64(&slh.to_vec()));
        assert_eq!(verify(&bytes, &sig, &public_key_text(&k)), Err(UpdateError::SignatureMismatch));
    }

    #[test]
    fn a_signed_manifest_for_another_product_or_with_a_path_is_refused() {
        let k = key(1);
        let mut other = manifest(7);
        other.product = "Trivalent".into();
        let b = other.to_bytes().unwrap();
        assert!(matches!(verify(&b, &sign(&b, &k).unwrap(), &public_key_text(&k)), Err(UpdateError::WrongProduct(_))));
        let mut path = manifest(7);
        path.image.name = "../../Applications/x.dmg".into();
        let b = path.to_bytes().unwrap();
        assert!(matches!(verify(&b, &sign(&b, &k).unwrap(), &public_key_text(&k)), Err(UpdateError::BadManifest(_))));
    }

    #[test]
    fn the_code_directory_hash_is_parsed_and_required() {
        let out = "Executable=/x\nIdentifier=io.github.cameronaaron.Tantalum\nCDHash=0123456789ABCDEF0123456789abcdef01234567\nTeamIdentifier=not set\n";
        assert_eq!(parse_cdhash(out).as_deref(), Some("0123456789abcdef0123456789abcdef01234567"));
        assert_eq!(parse_cdhash("CDHash=xyz\n"), None);
        let k = key(1);
        let mut m = manifest(7);
        m.cdhash = "not a hash".into();
        let b = m.to_bytes().unwrap();
        assert!(matches!(verify(&b, &sign(&b, &k).unwrap(), &public_key_text(&k)), Err(UpdateError::BadManifest(_))));
    }

    #[test]
    fn only_a_newer_build_is_an_update() {
        assert!(is_newer(&manifest(8), 7));
        assert!(!is_newer(&manifest(7), 7));
        assert!(!is_newer(&manifest(6), 7), "no downgrades");
    }

    #[test]
    fn the_image_must_match_size_and_hash() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("x.dmg");
        fs::write(&p, b"dmg").unwrap();
        let m = manifest(7);
        check_image(&p, &m.image).unwrap();
        fs::write(&p, b"dmh").unwrap();
        assert!(matches!(check_image(&p, &m.image), Err(UpdateError::WrongHash { .. })));
        fs::write(&p, b"dmgx").unwrap();
        assert!(matches!(check_image(&p, &m.image), Err(UpdateError::WrongSize { got: 4, want: 3 })));
    }

    #[test]
    fn release_assets_are_found_by_name() {
        let json = br#"{"tag_name":"tantalum-b7","assets":[
            {"name":"manifest.json","id":11},{"name":"manifest.json.sig","id":12},
            {"name":"Tantalum-159.0.8154.112-b7.dmg","id":13}]}"#;
        let a = Assets::parse(json).unwrap();
        assert_eq!((a.tag.as_str(), a.manifest, a.signature), ("tantalum-b7", 11, 12));
        assert_eq!(a.id_of("Tantalum-159.0.8154.112-b7.dmg"), Ok(13));
        assert!(a.id_of("other.dmg").is_err());
        let no_sig = br#"{"tag_name":"t","assets":[{"name":"manifest.json","id":1}]}"#;
        assert_eq!(Assets::parse(no_sig), Err(UpdateError::MissingAsset(SIGNATURE.into())));
    }

    #[test]
    fn a_token_cannot_inject_curl_config() {
        let url = "https://api.github.com/repos/a/b/releases/latest";
        let ok = curl_config(url, Some("github_pat_ABC123"), "application/vnd.github+json").unwrap();
        assert_eq!(ok.lines().count(), 4);
        assert!(ok.contains("Bearer github_pat_ABC123\""));
        for bad in ["tok\"\nurl = \"https://evil\"", "tok en", "tok\\", ""] {
            assert!(curl_config("https://api.github.com/x", Some(bad), "application/json").is_err(), "{bad:?}");
        }
        assert!(curl_config("http://api.github.com/x", Some("t"), "application/json").is_err(), "https only");
    }

    #[test]
    fn without_a_token_no_authorization_is_sent() {
        let anon = curl_config("https://api.github.com/repos/a/b/releases/latest", None, "application/json").unwrap();
        assert_eq!(anon.lines().count(), 3);
        assert!(!anon.to_ascii_lowercase().contains("authorization"), "{anon}");
        assert!(curl_config("http://api.github.com/x", None, "application/json").is_err(), "https only");
        assert!(curl_config("https://x/\"\nurl = \"https://evil", None, "application/json").is_err());
    }

    fn app(path: &Path, v: &str) {
        fs::create_dir_all(path.join("Contents")).unwrap();
        fs::write(path.join("Contents/Info.plist"), v).unwrap();
    }

    fn version(path: &Path) -> String {
        fs::read_to_string(path.join("Contents/Info.plist")).unwrap()
    }

    #[test]
    fn swap_keeps_the_old_app_until_finished_and_can_be_undone() {
        let dir = tempfile::tempdir().unwrap();
        let current = dir.path().join("Tantalum.app");
        let new = dir.path().join(".Tantalum.app.new");
        app(&current, "old");
        app(&new, "new");
        let aside = swap(&new, &current).unwrap();
        assert_eq!((version(&current), version(&aside)), ("new".into(), "old".into()));
        undo_swap(&aside, &current).unwrap();
        assert_eq!(version(&current), "old", "a new app that fails its check is rolled back");
        assert!(!aside.exists());

        app(&new, "new");
        let aside = swap(&new, &current).unwrap();
        finish_swap(&aside);
        assert_eq!(version(&current), "new");
        assert!(!aside.exists(), "the old copy is removed once the new one is checked");

        let empty = dir.path().join(".Tantalum.app.empty");
        fs::create_dir_all(&empty).unwrap();
        assert!(matches!(swap(&empty, &current), Err(UpdateError::BadStagedApp(_))));
        assert_eq!(version(&current), "new", "untouched");
    }

    #[test]
    fn the_staging_folder_is_a_hidden_sibling() {
        assert_eq!(
            staging_dir(Path::new("/Applications/Tantalum.app")),
            Path::new("/Applications/.Tantalum.app.update")
        );
    }

    #[test]
    fn the_built_in_keys_parse() {
        let (ml, slh) = two_lines(PUBLIC_KEY).expect("macos/update-public-key.txt holds both keys");
        ml_dsa::EncodedVerifyingKey::<MlDsa87>::try_from(ml.as_slice()).expect("an ML-DSA-87 key");
        slh_dsa::VerifyingKey::<Shake256s>::try_from(slh.as_slice()).expect("an SLH-DSA-SHAKE-256s key");
    }

    #[test]
    fn a_missing_build_file_reads_as_zero() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(installed_build(dir.path()), 0);
        fs::create_dir_all(dir.path().join("Contents/Resources")).unwrap();
        fs::write(dir.path().join(BUILD_FILE), "12\n").unwrap();
        assert_eq!(installed_build(dir.path()), 12);
    }

    fn page(url: &str) -> String {
        let b64 = url.strip_prefix("data:text/html;charset=utf-8;base64,").expect("a base64 HTML data URL");
        String::from_utf8(base64::engine::general_purpose::STANDARD.decode(b64).unwrap()).unwrap()
    }

    #[test]
    fn the_whats_new_page_shows_the_version_and_notes() {
        let mut m = manifest(9);
        m.notes = "Tabs sleep after half an hour.\nNew: little window.".into();
        let html = page(&whats_new_url(&m));
        assert!(html.contains("Version 159.0.8154.112, build 9."));
        assert!(html.contains("<pre>Tabs sleep after half an hour.\nNew: little window.</pre>"));
    }

    #[test]
    fn the_whats_new_page_escapes_every_manifest_field() {
        let mut m = manifest(9);
        m.notes = "<script>alert(1)</script> & \"quoted\" 'single'".into();
        m.version = "<img src=x onerror=alert(1)>".into();
        let html = page(&whats_new_url(&m));
        assert!(!html.contains("<script"), "{html}");
        assert!(!html.contains("<img"), "{html}");
        assert!(html.contains("&lt;script&gt;alert(1)&lt;/script&gt; &amp; &quot;quoted&quot; &#39;single&#39;"));
        assert!(html.contains("Version &lt;img src=x onerror=alert(1)&gt;"));
    }

    #[test]
    fn a_release_without_notes_says_so() {
        let mut m = manifest(9);
        m.notes = "  \n".into();
        assert!(page(&whats_new_url(&m)).contains("No notes for this release."));
    }
}
