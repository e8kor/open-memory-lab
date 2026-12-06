//! `oml admin journal-key rotate`, the cross-sign helper (ADR-0002, the note
//! of 2026-12-05, d7h): on the host that holds the old keyring, with no
//! server, it signs d7c's rotation message
//! `oml-signing-key-rotation:<new_key_id>:<new_public_key_hex>` with the old
//! key, verifies the signature under the old public key, and renders the two
//! settings the lead reads, `journal.previous_public_key` and
//! `journal.previous_key_cross_sig`.
//!
//! It reads no setting, no `OML_URL` and no API key, and opens no
//! connection. No private key, old or new, reaches any string this module
//! returns; a refusal names the file and the fault, never the file's
//! content. The only file it writes is a new keyring that did not exist,
//! made as the lead makes one (ADR-0023 d4: 32 random bytes as hex, mode
//! 0600, created new and never overwritten).

use std::fs::OpenOptions;
use std::io::Write as _;
use std::path::Path;

use ed25519_dalek::{Signer as _, SigningKey, Verifier as _, VerifyingKey};
use serde_json::json;
use zeroize::Zeroizing;

use crate::verify::fingerprint;

/// The one line on stderr after a rotation is printed: the next step.
pub const NEXT_STEP: &str = "Set both settings for the server, run oml doctor --journal-key --rotation <file> against the running server, then install the new keyring and restart.";

/// How the two settings are printed (`--format`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Format {
    /// Three lines an `EnvironmentFile` reads as they stand.
    Env,
    /// The comment and a `[journal]` table, a configuration file's form.
    Toml,
    /// One JSON object of the six fields.
    Json,
}

/// A refusal of d7h, by its name: the helper exits 1 with the reason on
/// stderr and nothing on stdout.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Refusal {
    /// `keyring_unreadable`, `keyring_permissions`, `keyring_corrupt`,
    /// `new_key_ambiguous`, `public_key_invalid` or `same_key`.
    pub reason: &'static str,
    /// What was refused, naming the file and the fault, never its content.
    pub message: String,
}

impl std::fmt::Display for Refusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.reason, self.message)
    }
}

impl Refusal {
    fn new(reason: &'static str, message: impl Into<String>) -> Self {
        Self {
            reason,
            message: message.into(),
        }
    }
}

/// A verified rotation: public keys and the cross-signature only.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rotation {
    old: VerifyingKey,
    new: VerifyingKey,
    /// The old key's signature over the new key's rotation message, as 128
    /// lowercase hex characters.
    cross_sig: String,
}

/// The rotation message of d7c naming `new`.
fn rotation_message(new: &VerifyingKey) -> Vec<u8> {
    format!(
        "oml-signing-key-rotation:{}:{}",
        fingerprint(new),
        hex::encode(new.to_bytes())
    )
    .into_bytes()
}

/// Reads `old` and the new key, exactly one of `new_keyring` (a keyring
/// file, read when it exists and created when it does not) and
/// `new_public_key` (the new key's 64 hex characters, its private key on
/// another host), signs the rotation message with the old key, and verifies
/// the signature under the old public key before anything is returned
/// (d7h).
///
/// # Errors
/// The [`Refusal`] that names why.
pub fn rotate(
    old: &Path,
    new_keyring: Option<&Path>,
    new_public_key: Option<&str>,
) -> Result<Rotation, Refusal> {
    if new_keyring.is_some() == new_public_key.is_some() {
        return Err(Refusal::new(
            "new_key_ambiguous",
            "name exactly one of --new-keyring and --new-public-key",
        ));
    }
    let old_key = read_keyring(old)?;
    let new_public = match new_keyring {
        Some(path) if path.exists() => read_keyring(path)?.verifying_key(),
        Some(path) => create_keyring(path)?.verifying_key(),
        None => parse_public_key(new_public_key.unwrap_or_default())?,
    };
    let old_public = old_key.verifying_key();
    if old_public == new_public {
        return Err(Refusal::new(
            "same_key",
            "the new key is the old key; a rotation names a different key",
        ));
    }
    let message = rotation_message(&new_public);
    let sig = old_key.sign(&message);
    // Printed only once the old public key verifies it (d7h).
    if old_public.verify(&message, &sig).is_err() {
        return Err(Refusal::new(
            "keyring_corrupt",
            format!(
                "{}: the cross-signature made with its key does not verify",
                old.display()
            ),
        ));
    }
    Ok(Rotation {
        old: old_public,
        new: new_public,
        cross_sig: hex::encode(sig.to_bytes()),
    })
}

impl Rotation {
    /// The old key's 64 hex characters, `journal.previous_public_key`.
    #[must_use]
    pub fn previous_public_key(&self) -> String {
        hex::encode(self.old.to_bytes())
    }

    /// `journal.previous_key_cross_sig`, 128 hex characters.
    #[must_use]
    pub fn cross_sig(&self) -> &str {
        &self.cross_sig
    }

    /// The comment line every form but `json` starts with: it carries the
    /// new key's id and public key, so the pre-flight reads the new key from
    /// any form (d7i, 605-13).
    #[must_use]
    pub fn comment(&self) -> String {
        format!(
            "# journal key rotation: old {} -> new {} {}",
            fingerprint(&self.old),
            fingerprint(&self.new),
            hex::encode(self.new.to_bytes())
        )
    }

    /// The rotation printed in `format`, ending with a newline.
    #[must_use]
    pub fn render(&self, format: Format) -> String {
        let previous = self.previous_public_key();
        match format {
            Format::Env => format!(
                "{}\nOML_JOURNAL__PREVIOUS_PUBLIC_KEY={previous}\nOML_JOURNAL__PREVIOUS_KEY_CROSS_SIG={}\n",
                self.comment(),
                self.cross_sig
            ),
            Format::Toml => format!(
                "{}\n[journal]\nprevious_public_key = \"{previous}\"\nprevious_key_cross_sig = \"{}\"\n",
                self.comment(),
                self.cross_sig
            ),
            Format::Json => {
                let doc = json!({
                    "old_key_id": fingerprint(&self.old),
                    "old_public_key": previous,
                    "new_key_id": fingerprint(&self.new),
                    "new_public_key": hex::encode(self.new.to_bytes()),
                    "previous_public_key": previous,
                    "previous_key_cross_sig": self.cross_sig,
                });
                format!(
                    "{}\n",
                    serde_json::to_string_pretty(&doc).unwrap_or_default()
                )
            }
        }
    }
}

/// A keyring file as the lead reads one (ADR-0023 d4): refused when group
/// or others can read it, or when it is not 64 hex characters.
fn read_keyring(path: &Path) -> Result<SigningKey, Refusal> {
    let meta = std::fs::metadata(path).map_err(|e| {
        Refusal::new(
            "keyring_unreadable",
            format!("{}: {}", path.display(), e.kind()),
        )
    })?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let mode = meta.permissions().mode();
        if mode & 0o077 != 0 {
            return Err(Refusal::new(
                "keyring_permissions",
                format!(
                    "{} has mode {:o}; a keyring is read only when its owner alone can read it (chmod 600)",
                    path.display(),
                    mode & 0o777
                ),
            ));
        }
    }
    #[cfg(not(unix))]
    let _ = &meta;
    let text = Zeroizing::new(std::fs::read(path).map_err(|e| {
        Refusal::new(
            "keyring_unreadable",
            format!("{}: {}", path.display(), e.kind()),
        )
    })?);
    let corrupt = || {
        Refusal::new(
            "keyring_corrupt",
            format!("{}: not 64 hex characters", path.display()),
        )
    };
    let trimmed = text.trim_ascii();
    if trimmed.len() != 64 {
        return Err(corrupt());
    }
    let mut seed = Zeroizing::new([0_u8; 32]);
    hex::decode_to_slice(trimmed, seed.as_mut_slice()).map_err(|_| corrupt())?;
    Ok(SigningKey::from_bytes(&seed))
}

/// A new keyring at `path`, as the lead creates one: 32 random bytes as hex,
/// mode 0600, created new, so an existing file is never overwritten.
fn create_keyring(path: &Path) -> Result<SigningKey, Refusal> {
    let unwritable = |e: std::io::Error| {
        Refusal::new(
            "keyring_unreadable",
            format!("{}: cannot be created: {}", path.display(), e.kind()),
        )
    };
    let mut seed = Zeroizing::new([0_u8; 32]);
    getrandom::getrandom(seed.as_mut_slice()).map_err(|e| {
        Refusal::new(
            "keyring_unreadable",
            format!("{}: no random bytes for a new key: {e}", path.display()),
        )
    })?;
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    crate::owner_only::open_options(&mut options);
    let mut file = options.open(path).map_err(unwritable)?;
    crate::owner_only::restrict(&file).map_err(unwritable)?;
    let mut text = Zeroizing::new(hex::encode(seed.as_slice()));
    text.push('\n');
    file.write_all(text.as_bytes()).map_err(unwritable)?;
    file.sync_all().map_err(unwritable)?;
    Ok(SigningKey::from_bytes(&seed))
}

/// `--new-public-key`: 64 hex characters naming an Ed25519 point.
fn parse_public_key(value: &str) -> Result<VerifyingKey, Refusal> {
    let invalid = || {
        Refusal::new(
            "public_key_invalid",
            "--new-public-key is not an Ed25519 public key in 64 hex characters",
        )
    };
    let value = value.trim();
    if value.len() != 64 {
        return Err(invalid());
    }
    let mut raw = [0_u8; 32];
    hex::decode_to_slice(value, &mut raw).map_err(|_| invalid())?;
    VerifyingKey::from_bytes(&raw).map_err(|_| invalid())
}
