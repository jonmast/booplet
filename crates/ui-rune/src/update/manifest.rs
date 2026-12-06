//! The update manifest (`latest.json`) and the one message its signature covers.
//!
//! Everything here is pure: parse, decide, verify. The worker fetches the bytes
//! and the archive; this module decides whether they may be installed. See
//! `docs/research/auto-update.md` for the format and the threat model.

use base64::Engine as _;
use ed25519_dalek::{Signature, VerifyingKey};
use serde::Deserialize;
use sha2::{Digest, Sha256};

/// The only schema this build reads. A newer one is ignored (no update offered),
/// never half-read.
pub const SCHEMA: u32 = 1;

/// The largest manifest the worker will read. `latest.json` is a few hundred
/// bytes; the cap only bounds a hostile or broken response.
pub const MAX_MANIFEST_BYTES: usize = 64 * 1024;

/// The largest archive the updater will download. The .app zip is ~20-40 MB;
/// the signed size is the real bound, this caps what a signature can claim.
pub const MAX_ARCHIVE_BYTES: u64 = 1024 * 1024 * 1024;

/// The first line of the signed message: a domain separator, so a signature
/// made for this purpose can never be read as one for anything else.
pub const SIGNED_PREFIX: &str = "booplet-update-v1";

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Manifest {
    pub schema: u32,
    pub channel: String,
    pub build: u64,
    #[serde(default)]
    pub version: String,
    #[serde(default)]
    pub commit: String,
    #[serde(default)]
    pub published: String,
    #[serde(default)]
    pub notes: String,
    #[serde(default)]
    pub assets: std::collections::BTreeMap<String, Asset>,
}

/// One platform's archive. `url` is a hint (any HTTPS URL serving the same
/// bytes is fine); `size`, `sha256` and `signature` are what is trusted.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Asset {
    pub url: String,
    pub size: u64,
    pub sha256: String,
    pub signature: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ManifestError {
    Parse(String),
    Schema(u32),
}

impl std::fmt::Display for ManifestError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ManifestError::Parse(why) => write!(f, "the update manifest could not be read ({why})"),
            ManifestError::Schema(v) => {
                write!(
                    f,
                    "the update manifest uses schema {v}; this build reads {SCHEMA}"
                )
            }
        }
    }
}

pub fn parse(bytes: &[u8]) -> Result<Manifest, ManifestError> {
    if bytes.len() > MAX_MANIFEST_BYTES {
        return Err(ManifestError::Parse("too large".into()));
    }
    let manifest: Manifest =
        serde_json::from_slice(bytes).map_err(|e| ManifestError::Parse(e.to_string()))?;
    if manifest.schema != SCHEMA {
        return Err(ManifestError::Schema(manifest.schema));
    }
    Ok(manifest)
}

/// The exact bytes the publish job signs for one asset. Every field is one
/// `key=value` line in a fixed order, so there is no canonicalisation question.
pub fn signed_message(channel: &str, target: &str, build: u64, size: u64, sha256: &str) -> String {
    format!(
        "{SIGNED_PREFIX}\nchannel={channel}\ntarget={target}\nbuild={build}\nsize={size}\nsha256={}\n",
        sha256.to_ascii_lowercase()
    )
}

/// What a manifest means for this installation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Decision {
    /// Same or older build (including a replayed old manifest).
    UpToDate,
    /// A newer build exists, but not for this platform.
    NoAsset,
    /// The manifest is for another channel (a misconfigured URL).
    WrongChannel,
    /// A newer build whose signature checks out: download `asset`.
    Install { build: u64, asset: Asset },
    /// A newer build whose asset is not signed by our key, or is malformed.
    Rejected(String),
}

/// Decide what to do with `manifest`. The signature is checked here, before
/// a single archive byte is downloaded.
pub fn decide(
    manifest: &Manifest,
    channel: &str,
    target: &str,
    current_build: u64,
    key: &VerifyingKey,
) -> Decision {
    if manifest.channel != channel {
        return Decision::WrongChannel;
    }
    if manifest.build <= current_build {
        return Decision::UpToDate;
    }
    let Some(asset) = manifest.assets.get(target) else {
        return Decision::NoAsset;
    };
    if !asset.url.starts_with("https://") {
        return Decision::Rejected("the archive URL is not HTTPS".into());
    }
    if asset.size == 0 || asset.size > MAX_ARCHIVE_BYTES {
        return Decision::Rejected(format!("implausible archive size {}", asset.size));
    }
    if parse_sha256(&asset.sha256).is_none() {
        return Decision::Rejected("malformed archive hash".into());
    }
    let message = signed_message(channel, target, manifest.build, asset.size, &asset.sha256);
    match verify(key, message.as_bytes(), &asset.signature) {
        Ok(()) => Decision::Install {
            build: manifest.build,
            asset: asset.clone(),
        },
        Err(why) => Decision::Rejected(why),
    }
}

/// A base64 raw 32-byte Ed25519 public key (what `scripts/update-keygen`
/// prints). Whitespace and `#` comment lines are ignored, so the committed key
/// file can carry a note.
pub fn parse_public_key(text: &str) -> Option<VerifyingKey> {
    let body: String = text
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
        .collect();
    if body.is_empty() {
        return None;
    }
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(body.as_bytes())
        .ok()?;
    let bytes: [u8; 32] = bytes.try_into().ok()?;
    VerifyingKey::from_bytes(&bytes).ok()
}

/// Check a base64 Ed25519 signature over `message`. `verify_strict` rejects the
/// malleable and small-order edge cases plain `verify` accepts.
pub fn verify(key: &VerifyingKey, message: &[u8], signature_b64: &str) -> Result<(), String> {
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(signature_b64.trim().as_bytes())
        .map_err(|_| "the update signature is not base64".to_string())?;
    let bytes: [u8; 64] = bytes
        .try_into()
        .map_err(|_| "the update signature has the wrong length".to_string())?;
    let signature = Signature::from_bytes(&bytes);
    key.verify_strict(message, &signature)
        .map_err(|_| "the update is not signed by Booplet's release key".to_string())
}

/// 64 hex digits → 32 bytes.
pub fn parse_sha256(hex: &str) -> Option<[u8; 32]> {
    let hex = hex.trim();
    if hex.len() != 64 {
        return None;
    }
    let mut out = [0u8; 32];
    for (i, byte) in out.iter_mut().enumerate() {
        *byte = u8::from_str_radix(hex.get(i * 2..i * 2 + 2)?, 16).ok()?;
    }
    Some(out)
}

/// Lowercase hex of a finished SHA-256.
pub fn hex(digest: &[u8]) -> String {
    use std::fmt::Write as _;
    let mut out = String::with_capacity(digest.len() * 2);
    for byte in digest {
        let _ = write!(out, "{byte:02x}");
    }
    out
}

/// A streaming hash plus a byte count, for the download.
#[derive(Default)]
pub struct ArchiveHash {
    hasher: Sha256,
    len: u64,
}

impl ArchiveHash {
    pub fn update(&mut self, chunk: &[u8]) {
        self.hasher.update(chunk);
        self.len += chunk.len() as u64;
    }

    pub fn len(&self) -> u64 {
        self.len
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// Whether the bytes seen are exactly the signed archive.
    pub fn matches(self, asset: &Asset) -> Result<(), String> {
        if self.len != asset.size {
            return Err(format!(
                "the download is {} bytes; the signed archive is {}",
                self.len, asset.size
            ));
        }
        let got = hex(&self.hasher.finalize());
        if !got.eq_ignore_ascii_case(asset.sha256.trim()) {
            return Err("the download does not match the signed hash".into());
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ed25519_dalek::{Signer, SigningKey};

    // Produced once with OpenSSL 3, exactly as the publish job signs:
    //   openssl genpkey -algorithm ed25519 -out k.pem
    //   openssl pkey -in k.pem -pubout -outform DER | tail -c 32 | base64
    //   openssl pkeyutl -sign -rawin -inkey k.pem -in msg | base64
    // The key was thrown away; this vector proves CI's signer and this verifier
    // agree on the raw Ed25519 format.
    const OPENSSL_PUB: &str = "aleIptqNm44GQ4wU2d1XusvTLPwznf1aebYXoIGfWp8=";
    const OPENSSL_SIG: &str =
        "zpOghw/pwj7pwoT0On4uElQnReAkSRoQtixXixH/iwvvNJbZmqctP3vgs05g85KzJQKiF0L4NeTWifsjhyoxBg==";
    const OPENSSL_SHA: &str = "9f86d081884c7d659a2feaa0c55ad015a3bf4f1b2b0b822cd15d6c15b0f00a08";

    fn signing() -> SigningKey {
        SigningKey::from_bytes(&[7u8; 32])
    }

    fn b64(bytes: &[u8]) -> String {
        base64::engine::general_purpose::STANDARD.encode(bytes)
    }

    fn signed_manifest(build: u64, size: u64, sha: &str, key: &SigningKey) -> Manifest {
        let message = signed_message("edge", "macos-aarch64", build, size, sha);
        let signature = key.sign(message.as_bytes());
        let json = format!(
            r#"{{"schema":1,"channel":"edge","build":{build},"version":"0.1.0",
                "assets":{{"macos-aarch64":{{"url":"https://github.com/x/y/z.zip",
                "size":{size},"sha256":"{sha}","signature":"{}"}}}}}}"#,
            b64(&signature.to_bytes())
        );
        parse(json.as_bytes()).unwrap()
    }

    #[test]
    fn an_openssl_signature_verifies() {
        let key = parse_public_key(OPENSSL_PUB).unwrap();
        let message = signed_message("edge", "macos-aarch64", 1234, 42, OPENSSL_SHA);
        assert_eq!(verify(&key, message.as_bytes(), OPENSSL_SIG), Ok(()));
        // One changed field breaks it.
        let other = signed_message("edge", "macos-aarch64", 1235, 42, OPENSSL_SHA);
        assert!(verify(&key, other.as_bytes(), OPENSSL_SIG).is_err());
    }

    #[test]
    fn the_signed_message_is_line_oriented_and_lowercases_the_hash() {
        let message = signed_message("edge", "macos-aarch64", 7, 9, "ABCDEF");
        assert_eq!(
            message,
            "booplet-update-v1\nchannel=edge\ntarget=macos-aarch64\nbuild=7\nsize=9\nsha256=abcdef\n"
        );
    }

    #[test]
    fn the_key_file_tolerates_comments_and_rejects_junk() {
        let text = format!("# Booplet update key\n{OPENSSL_PUB}\n\n");
        assert!(parse_public_key(&text).is_some());
        assert!(parse_public_key("").is_none(), "an empty file means no key");
        assert!(parse_public_key("# only a comment\n").is_none());
        assert!(parse_public_key("not base64!").is_none());
        assert!(parse_public_key("AAAA").is_none(), "wrong length");
    }

    #[test]
    fn a_newer_signed_build_is_installed_and_an_older_one_is_not() {
        let key = signing();
        let public = key.verifying_key();
        let manifest = signed_manifest(1300, 42, OPENSSL_SHA, &key);
        match decide(&manifest, "edge", "macos-aarch64", 1299, &public) {
            Decision::Install { build, asset } => {
                assert_eq!(build, 1300);
                assert_eq!(asset.size, 42);
            }
            other => panic!("expected install, got {other:?}"),
        }
        assert_eq!(
            decide(&manifest, "edge", "macos-aarch64", 1300, &public),
            Decision::UpToDate,
            "the same build is not an update"
        );
        assert_eq!(
            decide(&manifest, "edge", "macos-aarch64", 5000, &public),
            Decision::UpToDate,
            "a replayed old manifest never rolls back"
        );
        assert_eq!(
            decide(&manifest, "stable", "macos-aarch64", 1, &public),
            Decision::WrongChannel
        );
        assert_eq!(
            decide(&manifest, "edge", "linux-x86_64", 1, &public),
            Decision::NoAsset
        );
    }

    #[test]
    fn a_forged_build_number_or_foreign_key_is_rejected() {
        let key = signing();
        let mut manifest = signed_manifest(1300, 42, OPENSSL_SHA, &key);
        // An attacker bumps the build to force an install of a signed old zip.
        manifest.build = 9999;
        assert!(matches!(
            decide(&manifest, "edge", "macos-aarch64", 1, &key.verifying_key()),
            Decision::Rejected(_)
        ));
        let manifest = signed_manifest(1300, 42, OPENSSL_SHA, &key);
        let stranger = SigningKey::from_bytes(&[9u8; 32]).verifying_key();
        assert!(matches!(
            decide(&manifest, "edge", "macos-aarch64", 1, &stranger),
            Decision::Rejected(_)
        ));
    }

    #[test]
    fn unsafe_assets_are_rejected_before_any_signature_check() {
        let key = signing();
        let mut manifest = signed_manifest(2, 42, OPENSSL_SHA, &key);
        if let Some(asset) = manifest.assets.get_mut("macos-aarch64") {
            asset.url = "http://example.com/a.zip".into();
        }
        assert!(matches!(
            decide(&manifest, "edge", "macos-aarch64", 1, &key.verifying_key()),
            Decision::Rejected(why) if why.contains("HTTPS")
        ));
        let manifest = signed_manifest(2, 0, OPENSSL_SHA, &key);
        assert!(matches!(
            decide(&manifest, "edge", "macos-aarch64", 1, &key.verifying_key()),
            Decision::Rejected(_)
        ));
        let manifest = signed_manifest(2, 42, "abc", &key);
        assert!(matches!(
            decide(&manifest, "edge", "macos-aarch64", 1, &key.verifying_key()),
            Decision::Rejected(_)
        ));
    }

    #[test]
    fn manifests_from_another_schema_or_garbage_are_refused() {
        assert!(matches!(parse(b"{"), Err(ManifestError::Parse(_))));
        assert_eq!(
            parse(br#"{"schema":2,"channel":"edge","build":1}"#),
            Err(ManifestError::Schema(2))
        );
        let big = vec![b' '; MAX_MANIFEST_BYTES + 1];
        assert!(parse(&big).is_err());
        // Unknown fields are fine: a later schema-1 manifest may add some.
        let m = parse(br#"{"schema":1,"channel":"edge","build":3,"extra":true}"#).unwrap();
        assert_eq!(m.build, 3);
        assert!(m.assets.is_empty());
    }

    #[test]
    fn the_streaming_hash_matches_only_the_exact_bytes() {
        let asset = Asset {
            url: "https://x/y.zip".into(),
            size: 4,
            sha256: OPENSSL_SHA.into(), // sha256("test")
            signature: String::new(),
        };
        let mut hash = ArchiveHash::default();
        hash.update(b"te");
        hash.update(b"st");
        assert_eq!(hash.len(), 4);
        assert_eq!(hash.matches(&asset), Ok(()));

        let mut short = ArchiveHash::default();
        short.update(b"tes");
        assert!(short.matches(&asset).is_err());
        let mut wrong = ArchiveHash::default();
        wrong.update(b"tesT");
        assert!(wrong.matches(&asset).is_err());
    }

    #[test]
    fn sha256_hex_round_trips() {
        let bytes = parse_sha256(OPENSSL_SHA).unwrap();
        assert_eq!(hex(&bytes), OPENSSL_SHA);
        assert!(parse_sha256(&OPENSSL_SHA.replace('a', "g")).is_none());
    }
}
