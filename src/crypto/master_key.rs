use base64::{engine::general_purpose::STANDARD, Engine as _};
use rand::{rngs::OsRng, RngCore};
use std::fs;
use std::path::Path;

use crate::core::errors::{AnycliError, AnycliResult};
use crate::core::paths::AnycliPaths;
use crate::crypto::cipher::write_file_atomic_secure;

const MASTER_KEY_ENV: &str = "ANYCLI_MASTER_KEY";
const MASTER_KEY_LEN: usize = 32;

fn generate_random_key() -> [u8; MASTER_KEY_LEN] {
    let mut key = [0u8; MASTER_KEY_LEN];
    OsRng.fill_bytes(&mut key);
    key
}

fn write_master_key_file(path: &Path, key: &[u8; MASTER_KEY_LEN]) -> AnycliResult<()> {
    let encoded = format!("{}\n", hex::encode(key));
    write_file_atomic_secure(path, encoded.as_bytes())
}

fn env_master_key() -> Option<String> {
    std::env::var(MASTER_KEY_ENV)
        .ok()
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
}

/// Parses a 32-byte master key encoded as either 64 hex characters or standard base64.
pub fn parse_master_key(raw: &str) -> AnycliResult<[u8; 32]> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(AnycliError::crypto("Master key cannot be empty"));
    }

    if trimmed.len() == 64 && trimmed.bytes().all(|b| b.is_ascii_hexdigit()) {
        let decoded = hex::decode(trimmed)
            .map_err(|e| AnycliError::crypto(format!("Invalid hex master key: {e}")))?;
        let key: [u8; 32] = decoded
            .try_into()
            .map_err(|_| AnycliError::crypto("Hex master key did not decode to 32 bytes"))?;
        return Ok(key);
    }

    if let Ok(decoded) = STANDARD.decode(trimmed) {
        if decoded.len() == MASTER_KEY_LEN {
            let key: [u8; 32] = decoded
                .try_into()
                .map_err(|_| AnycliError::crypto("Base64 master key did not decode to 32 bytes"))?;
            return Ok(key);
        }
    }

    Err(AnycliError::crypto(
        "Invalid master key: expected 64 hex characters or base64 encoding 32 bytes",
    ))
}

/// Returns `true` if a master key is available via `ANYCLI_MASTER_KEY` or the key file.
pub fn has_master_key(paths: &AnycliPaths) -> bool {
    env_master_key().is_some() || paths.master_key_file.exists()
}

/// Loads the 32-byte master key from `ANYCLI_MASTER_KEY` or `paths.master_key_file`,
/// optionally creating a new random hex key file atomically with `0o600` permissions.
pub fn ensure_master_key(paths: &AnycliPaths, create_if_missing: bool) -> AnycliResult<[u8; 32]> {
    if let Some(env_val) = env_master_key() {
        return parse_master_key(&env_val);
    }

    if paths.master_key_file.exists() {
        let raw = fs::read_to_string(&paths.master_key_file).map_err(|e| {
            AnycliError::io(format!(
                "Failed to read master key file {}: {e}",
                paths.master_key_file.display()
            ))
        })?;
        return parse_master_key(&raw);
    }

    if !create_if_missing {
        return Err(AnycliError::not_found(format!(
            "Master key not found at {}",
            paths.master_key_file.display()
        ))
        .with_hint("Run initialization or set ANYCLI_MASTER_KEY"));
    }

    let new_key = generate_random_key();
    write_master_key_file(&paths.master_key_file, &new_key)?;
    Ok(new_key)
}

/// Rotates the file-backed master key, invoking `on_rotate(old_key, new_key)` before
/// committing the new master key file atomically.
pub fn rotate_master_key<F>(paths: &AnycliPaths, on_rotate: F) -> AnycliResult<()>
where
    F: FnOnce([u8; 32], [u8; 32]) -> AnycliResult<()>,
{
    if env_master_key().is_some() {
        return Err(AnycliError::validation(
            "Cannot rotate master key while ANYCLI_MASTER_KEY environment variable is set",
        )
        .with_hint("Unset ANYCLI_MASTER_KEY or update the external secret directly"));
    }

    let old_key = ensure_master_key(paths, false)?;
    let new_key = generate_random_key();

    on_rotate(old_key, new_key)?;
    write_master_key_file(&paths.master_key_file, &new_key)?;
    Ok(())
}
