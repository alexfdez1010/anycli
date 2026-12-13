use serde::{de::DeserializeOwned, Deserialize, Serialize};
use std::fs;
use std::marker::PhantomData;
use std::path::{Path, PathBuf};

use crate::core::errors::{AnycliError, AnycliResult};
use crate::crypto::cipher::{
    decrypt_aes_gcm, encrypt_aes_gcm, write_file_atomic_secure, EncryptedPayload,
};

const VAULT_VERSION: u32 = 1;
const VAULT_CIPHER: &str = "aes-256-gcm";

#[derive(Debug, Serialize, Deserialize)]
struct VaultFileEnvelope {
    version: u32,
    cipher: String,
    iv: String,
    #[serde(rename = "authTag")]
    auth_tag: String,
    ciphertext: String,
}

/// AES-256-GCM encrypted JSON vault backed by an atomic `0o600` file on disk.
#[derive(Debug, Clone)]
pub struct EncryptedVault<T> {
    file_path: PathBuf,
    aad_label: String,
    key: [u8; 32],
    _marker: PhantomData<T>,
}

impl<T: Serialize + DeserializeOwned> EncryptedVault<T> {
    /// Creates a new vault handle bound to `file_path`, `aad_label`, and `key`.
    pub fn new(file_path: PathBuf, aad_label: impl Into<String>, key: [u8; 32]) -> Self {
        Self {
            file_path,
            aad_label: aad_label.into(),
            key,
            _marker: PhantomData,
        }
    }

    /// Returns the underlying vault file path.
    pub fn file_path(&self) -> &Path {
        &self.file_path
    }

    /// Reads and decrypts the vault value, or returns `default_fn()` if the file does not exist.
    pub fn read_or_default<D: FnOnce() -> T>(&self, default_fn: D) -> AnycliResult<T> {
        if !self.file_path.exists() {
            return Ok(default_fn());
        }

        let raw = fs::read_to_string(&self.file_path).map_err(|e| {
            AnycliError::io(format!(
                "Failed to read encrypted vault {}: {e}",
                self.file_path.display()
            ))
        })?;

        let envelope: VaultFileEnvelope = serde_json::from_str(&raw).map_err(|e| {
            AnycliError::crypto(format!(
                "Invalid encrypted vault format at {}: {e}",
                self.file_path.display()
            ))
        })?;

        if envelope.version != VAULT_VERSION {
            return Err(AnycliError::crypto(format!(
                "Unsupported vault version {} at {}",
                envelope.version,
                self.file_path.display()
            )));
        }
        if envelope.cipher != VAULT_CIPHER {
            return Err(AnycliError::crypto(format!(
                "Unsupported vault cipher '{}' at {}",
                envelope.cipher,
                self.file_path.display()
            )));
        }

        let payload = EncryptedPayload {
            iv: envelope.iv,
            auth_tag: envelope.auth_tag,
            ciphertext: envelope.ciphertext,
        };
        let plaintext = decrypt_aes_gcm(&payload, &self.key, Some(self.aad_label.as_bytes()))?;

        serde_json::from_slice::<T>(&plaintext).map_err(|e| {
            AnycliError::crypto(format!(
                "Failed to parse decrypted vault JSON at {}: {e}",
                self.file_path.display()
            ))
        })
    }

    /// Serializes, encrypts, and atomically writes `value` to disk.
    pub fn write(&self, value: &T) -> AnycliResult<()> {
        let plaintext = serde_json::to_vec(value)?;
        let encrypted = encrypt_aes_gcm(&plaintext, &self.key, Some(self.aad_label.as_bytes()))?;

        let envelope = VaultFileEnvelope {
            version: VAULT_VERSION,
            cipher: VAULT_CIPHER.to_string(),
            iv: encrypted.iv,
            auth_tag: encrypted.auth_tag,
            ciphertext: encrypted.ciphertext,
        };

        let json = serde_json::to_string_pretty(&envelope)? + "\n";
        write_file_atomic_secure(&self.file_path, json.as_bytes())
    }

    /// Reads the current vault value (or `default_fn()`), transforms it with `f`,
    /// writes it back atomically, and returns the updated value.
    pub fn update<D: FnOnce() -> T, F: FnOnce(T) -> T>(
        &self,
        default_fn: D,
        f: F,
    ) -> AnycliResult<T> {
        let current = self.read_or_default(default_fn)?;
        let updated = f(current);
        self.write(&updated)?;
        Ok(updated)
    }
}
