use base64::{engine::general_purpose::STANDARD, Engine as _};
use flate2::{write::GzEncoder, Compression};
use rand::{rngs::OsRng, RngCore};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use walkdir::WalkDir;

use crate::core::errors::{AnycliError, AnycliResult};
use crate::crypto::cipher::{
    derive_key_scrypt, encrypt_aes_gcm, write_file_atomic_secure, DEFAULT_SCRYPT_PARAMS,
};
use crate::types::bundle::{
    BundlePayload, BundleScope, BundleSkillEntry, BundleSkillFile, EncryptedBundleEnvelope,
    ExportOptions, ExportResult,
};
use crate::types::mcp::{McpServerConfig, StoredOAuthCredential};

/// Associated authenticated data (AAD) bound to every `anycli` encrypted bundle.
pub const BUNDLE_AAD: &[u8] = b"anycli-bundle-v1";

const BUNDLE_FORMAT: &str = "anycli-bundle";
const BUNDLE_VERSION: u32 = 1;
const BUNDLE_SALT_LEN: usize = 16;

/// Data source abstraction for exporting servers, credentials, and skills into a bundle.
pub trait BundleSources {
    fn list_servers(&self) -> AnycliResult<Vec<McpServerConfig>>;
    fn list_credentials(&self) -> AnycliResult<Vec<StoredOAuthCredential>>;
    fn list_skill_dirs(&self) -> AnycliResult<Vec<(String, PathBuf)>>;
}

fn to_posix_relative_path(rel: &Path) -> AnycliResult<String> {
    let mut parts = Vec::new();
    for component in rel.components() {
        match component {
            std::path::Component::Normal(seg) => {
                parts.push(seg.to_string_lossy().into_owned());
            }
            _ => {
                return Err(AnycliError::bundle(format!(
                    "Invalid relative path component in skill file: {}",
                    rel.display()
                )));
            }
        }
    }
    if parts.is_empty() {
        return Err(AnycliError::bundle("Empty relative path for skill file"));
    }
    Ok(parts.join("/"))
}

fn read_skill_file_entry(
    file_path: &Path,
    rel_path: &Path,
    skill_name: &str,
) -> AnycliResult<BundleSkillFile> {
    let relative_path = to_posix_relative_path(rel_path)?;
    let bytes = fs::read(file_path).map_err(|e| {
        AnycliError::bundle(format!(
            "Failed to read skill file '{}' in '{}': {e}",
            relative_path, skill_name
        ))
    })?;

    let mode = {
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::metadata(file_path)
                .map(|m| m.permissions().mode() & 0o777)
                .unwrap_or(0o644)
        }
        #[cfg(not(unix))]
        {
            0o644
        }
    };

    Ok(BundleSkillFile {
        relative_path,
        content_base64: STANDARD.encode(bytes),
        mode,
    })
}

fn collect_skill_files(skill_name: &str, skill_dir: &Path) -> AnycliResult<Vec<BundleSkillFile>> {
    let canonical_root = fs::canonicalize(skill_dir).map_err(|e| {
        AnycliError::bundle(format!(
            "Failed to access skill directory {} for '{}': {e}",
            skill_dir.display(),
            skill_name
        ))
    })?;

    if !canonical_root.is_dir() {
        return Err(AnycliError::bundle(format!(
            "Skill path {} for '{}' is not a directory",
            skill_dir.display(),
            skill_name
        )));
    }

    let mut files = Vec::new();
    for entry_res in WalkDir::new(&canonical_root)
        .follow_links(false)
        .sort_by_file_name()
    {
        let entry = entry_res.map_err(|e| {
            AnycliError::bundle(format!(
                "Failed while walking skill '{}' at {}: {e}",
                skill_name,
                skill_dir.display()
            ))
        })?;

        let entry_path = entry.path();
        if entry_path == canonical_root {
            continue;
        }

        let rel_path = entry_path.strip_prefix(&canonical_root).map_err(|e| {
            AnycliError::bundle(format!(
                "Failed to compute relative path for {} in '{}': {e}",
                entry_path.display(),
                skill_name
            ))
        })?;

        if entry.file_type().is_symlink() {
            let resolved = fs::canonicalize(entry_path).map_err(|e| {
                AnycliError::bundle(format!(
                    "Broken or unreadable symlink in skill '{}': {} ({e})",
                    skill_name,
                    entry_path.display()
                ))
            })?;
            if !resolved.starts_with(&canonical_root) {
                return Err(AnycliError::bundle(format!(
                    "Symlink escapes skill root for '{}': {} -> {}",
                    skill_name,
                    entry_path.display(),
                    resolved.display()
                )));
            }
            if resolved.is_file() {
                files.push(read_skill_file_entry(&resolved, rel_path, skill_name)?);
            }
        } else if entry.file_type().is_file() {
            files.push(read_skill_file_entry(entry_path, rel_path, skill_name)?);
        }
    }

    files.sort_by(|a, b| a.relative_path.cmp(&b.relative_path));
    Ok(files)
}

/// Exports MCP servers, optional OAuth credentials, and skills into a gzipped,
/// scrypt + AES-256-GCM encrypted bundle file written atomically with `0o600` permissions.
pub fn export_bundle(
    sources: &dyn BundleSources,
    options: &ExportOptions,
) -> AnycliResult<ExportResult> {
    if options.password.is_empty() {
        return Err(AnycliError::validation(
            "Bundle encryption password cannot be empty",
        ));
    }

    let include_mcps = matches!(options.only, BundleScope::All | BundleScope::Mcps);
    let include_skills = matches!(options.only, BundleScope::All | BundleScope::Skills);

    let servers = if include_mcps {
        sources.list_servers()?
    } else {
        Vec::new()
    };

    let credentials = if include_mcps && options.include_credentials {
        sources.list_credentials()?
    } else {
        Vec::new()
    };

    let skills = if include_skills {
        let dirs = sources.list_skill_dirs()?;
        let mut entries = Vec::with_capacity(dirs.len());
        for (name, dir) in dirs {
            let files = collect_skill_files(&name, &dir)?;
            entries.push(BundleSkillEntry { name, files });
        }
        entries
    } else {
        Vec::new()
    };

    let servers_count = servers.len();
    let credentials_count = credentials.len();
    let skills_count = skills.len();

    let payload = BundlePayload {
        version: BUNDLE_VERSION,
        exported_at: chrono::Utc::now().to_rfc3339(),
        anycli_version: options.anycli_version.clone(),
        servers,
        credentials,
        skills,
    };

    let json_bytes = serde_json::to_vec(&payload)?;
    let mut encoder = GzEncoder::new(Vec::new(), Compression::default());
    encoder
        .write_all(&json_bytes)
        .map_err(|e| AnycliError::bundle(format!("Failed to compress bundle payload: {e}")))?;
    let compressed = encoder
        .finish()
        .map_err(|e| AnycliError::bundle(format!("Failed to finalize gzip bundle stream: {e}")))?;

    let mut salt = [0u8; BUNDLE_SALT_LEN];
    OsRng.fill_bytes(&mut salt);

    let kdf_params = DEFAULT_SCRYPT_PARAMS;
    let key = derive_key_scrypt(&options.password, &salt, &kdf_params)?;
    let encrypted = encrypt_aes_gcm(&compressed, &key, Some(BUNDLE_AAD))?;

    let envelope = EncryptedBundleEnvelope {
        format: BUNDLE_FORMAT.to_string(),
        version: BUNDLE_VERSION,
        created_at: chrono::Utc::now().to_rfc3339(),
        kdf: "scrypt".to_string(),
        kdf_params,
        cipher: "aes-256-gcm".to_string(),
        salt: STANDARD.encode(salt),
        iv: encrypted.iv,
        auth_tag: encrypted.auth_tag,
        ciphertext: encrypted.ciphertext,
    };

    let envelope_json = serde_json::to_string_pretty(&envelope)? + "\n";
    write_file_atomic_secure(&options.out_path, envelope_json.as_bytes())?;

    Ok(ExportResult {
        out_path: options.out_path.to_string_lossy().into_owned(),
        bytes_written: envelope_json.len(),
        servers_count,
        credentials_count,
        skills_count,
        only: options.only,
    })
}
