use aes_gcm::{
    aead::{Aead, Payload},
    Aes256Gcm, KeyInit, Nonce,
};
use base64::{engine::general_purpose::STANDARD, Engine as _};
use rand::{rngs::OsRng, RngCore};
use serde::{Deserialize, Serialize};
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::Path;

use crate::core::errors::{AnycliError, AnycliResult};
use crate::core::paths::ensure_dir_secure;
use crate::types::bundle::ScryptParams;

const AES_KEY_LEN: usize = 32;
const AES_NONCE_LEN: usize = 12;
const AES_TAG_LEN: usize = 16;

/// Default scrypt parameters used for password-based bundle encryption.
pub const DEFAULT_SCRYPT_PARAMS: ScryptParams = ScryptParams {
    n: 32768,
    r: 8,
    p: 1,
    key_len: 32,
};

/// Base64-encoded AES-256-GCM ciphertext, IV, and authentication tag.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EncryptedPayload {
    pub iv: String,
    #[serde(rename = "authTag", alias = "auth_tag")]
    pub auth_tag: String,
    pub ciphertext: String,
}

fn validate_aes_key(key: &[u8]) -> AnycliResult<()> {
    if key.len() != AES_KEY_LEN {
        return Err(AnycliError::crypto(format!(
            "Invalid AES-256 key length: expected {AES_KEY_LEN} bytes, got {}",
            key.len()
        )));
    }
    Ok(())
}

/// Encrypts `plaintext` with AES-256-GCM using a random 12-byte nonce and optional AAD.
pub fn encrypt_aes_gcm(
    plaintext: &[u8],
    key: &[u8],
    aad: Option<&[u8]>,
) -> AnycliResult<EncryptedPayload> {
    validate_aes_key(key)?;

    let cipher = Aes256Gcm::new_from_slice(key)
        .map_err(|e| AnycliError::crypto(format!("Failed to initialize AES-256-GCM: {e}")))?;

    let mut nonce_bytes = [0u8; AES_NONCE_LEN];
    OsRng.fill_bytes(&mut nonce_bytes);
    let nonce = Nonce::from_slice(&nonce_bytes);

    let sealed = cipher
        .encrypt(
            nonce,
            Payload {
                msg: plaintext,
                aad: aad.unwrap_or(&[]),
            },
        )
        .map_err(|e| AnycliError::crypto(format!("AES-256-GCM encryption failed: {e}")))?;

    if sealed.len() < AES_TAG_LEN {
        return Err(AnycliError::crypto(
            "AES-256-GCM produced truncated output without authentication tag",
        ));
    }

    let split_idx = sealed.len() - AES_TAG_LEN;
    let (ciphertext_bytes, tag_bytes) = sealed.split_at(split_idx);

    Ok(EncryptedPayload {
        iv: STANDARD.encode(nonce_bytes),
        auth_tag: STANDARD.encode(tag_bytes),
        ciphertext: STANDARD.encode(ciphertext_bytes),
    })
}

/// Decrypts an `EncryptedPayload` with AES-256-GCM and verifies the tag and optional AAD.
pub fn decrypt_aes_gcm(
    payload: &EncryptedPayload,
    key: &[u8],
    aad: Option<&[u8]>,
) -> AnycliResult<Vec<u8>> {
    validate_aes_key(key)?;

    let iv_bytes = STANDARD
        .decode(payload.iv.trim())
        .map_err(|e| AnycliError::crypto(format!("Invalid base64 IV: {e}")))?;
    if iv_bytes.len() != AES_NONCE_LEN {
        return Err(AnycliError::crypto(format!(
            "Invalid IV length: expected {AES_NONCE_LEN} bytes, got {}",
            iv_bytes.len()
        )));
    }

    let tag_bytes = STANDARD
        .decode(payload.auth_tag.trim())
        .map_err(|e| AnycliError::crypto(format!("Invalid base64 authTag: {e}")))?;
    if tag_bytes.len() != AES_TAG_LEN {
        return Err(AnycliError::crypto(format!(
            "Invalid authTag length: expected {AES_TAG_LEN} bytes, got {}",
            tag_bytes.len()
        )));
    }

    let ct_bytes = STANDARD
        .decode(payload.ciphertext.trim())
        .map_err(|e| AnycliError::crypto(format!("Invalid base64 ciphertext: {e}")))?;

    let mut combined = Vec::with_capacity(ct_bytes.len() + AES_TAG_LEN);
    combined.extend_from_slice(&ct_bytes);
    combined.extend_from_slice(&tag_bytes);

    let cipher = Aes256Gcm::new_from_slice(key)
        .map_err(|e| AnycliError::crypto(format!("Failed to initialize AES-256-GCM: {e}")))?;
    let nonce = Nonce::from_slice(&iv_bytes);

    cipher
        .decrypt(
            nonce,
            Payload {
                msg: &combined,
                aad: aad.unwrap_or(&[]),
            },
        )
        .map_err(|_| {
            AnycliError::crypto(
                "AES-256-GCM decryption failed: invalid key, tampered payload, or AAD mismatch",
            )
        })
}

/// Derives a 32-byte key from a password and salt using scrypt.
pub fn derive_key_scrypt(
    password: &str,
    salt: &[u8],
    params: &ScryptParams,
) -> AnycliResult<[u8; 32]> {
    if params.n < 2 || !params.n.is_power_of_two() {
        return Err(AnycliError::crypto(format!(
            "Invalid scrypt N parameter {}: must be a power of two >= 2",
            params.n
        )));
    }
    if params.r == 0 || params.p == 0 {
        return Err(AnycliError::crypto(format!(
            "Invalid scrypt r={} or p={} parameter: must be > 0",
            params.r, params.p
        )));
    }
    if params.key_len != AES_KEY_LEN {
        return Err(AnycliError::crypto(format!(
            "Invalid scrypt key_len {}: expected {AES_KEY_LEN}",
            params.key_len
        )));
    }

    let log_n = params.n.trailing_zeros() as u8;
    let scrypt_params = scrypt::Params::new(log_n, params.r, params.p, params.key_len)
        .map_err(|e| AnycliError::crypto(format!("Invalid scrypt parameters: {e}")))?;

    let mut derived = [0u8; AES_KEY_LEN];
    scrypt::scrypt(password.as_bytes(), salt, &scrypt_params, &mut derived)
        .map_err(|e| AnycliError::crypto(format!("scrypt key derivation failed: {e}")))?;

    Ok(derived)
}

/// Atomically writes `bytes` to `path` with secure permissions (`0o700` parent dir, `0o600` file).
pub fn write_file_atomic_secure(path: &Path, bytes: &[u8]) -> AnycliResult<()> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            ensure_dir_secure(parent)?;
        }
    }

    let file_name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "file".to_string());
    let tmp_path = path.with_file_name(format!(
        ".{}.{}.{}.tmp",
        file_name,
        std::process::id(),
        rand::random::<u32>()
    ));

    let write_result = (|| -> AnycliResult<()> {
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }

        let mut file = options.open(&tmp_path).map_err(|e| {
            AnycliError::io(format!(
                "Failed to create temporary file {}: {e}",
                tmp_path.display()
            ))
        })?;

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&tmp_path, fs::Permissions::from_mode(0o600)).map_err(|e| {
                AnycliError::io(format!(
                    "Failed to set permissions on {}: {e}",
                    tmp_path.display()
                ))
            })?;
        }

        file.write_all(bytes)?;
        file.sync_all()?;
        drop(file);

        fs::rename(&tmp_path, path).map_err(|e| {
            AnycliError::io(format!(
                "Failed to move temporary file {} to {}: {e}",
                tmp_path.display(),
                path.display()
            ))
        })?;

        Ok(())
    })();

    if write_result.is_err() {
        let _ = fs::remove_file(&tmp_path);
    }

    write_result
}
