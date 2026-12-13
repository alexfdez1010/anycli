use base64::{engine::general_purpose::STANDARD, Engine as _};
use flate2::read::GzDecoder;
use regex::Regex;
use std::collections::HashSet;
use std::fs;
use std::io::Read;
use std::sync::OnceLock;

use crate::bundle::exporter::BUNDLE_AAD;
use crate::core::errors::{AnycliError, AnycliResult};
use crate::crypto::cipher::{decrypt_aes_gcm, derive_key_scrypt, EncryptedPayload};
use crate::types::bundle::{
    BundlePayload, BundleScope, BundleSkillEntry, BundleSkillFile, EncryptedBundleEnvelope,
    ImportOptions, ImportReport, ImportSectionReport, ImportStrategy,
};
use crate::types::mcp::{McpServerConfig, StoredOAuthCredential};

const BUNDLE_FORMAT: &str = "anycli-bundle";
const BUNDLE_VERSION: u32 = 1;
const MAX_SCRYPT_N: u32 = 1 << 20;
const MAX_DECOMPRESSED_BYTES: u64 = 256 * 1024 * 1024;

/// Destination abstraction for importing MCP servers, OAuth credentials, and skills.
pub trait BundleTargets {
    fn existing_server_names(&self) -> AnycliResult<HashSet<String>>;
    fn save_server(&mut self, server: McpServerConfig) -> AnycliResult<()>;
    fn existing_credential_servers(&self) -> AnycliResult<HashSet<String>>;
    fn save_credential(&mut self, cred: StoredOAuthCredential) -> AnycliResult<()>;
    fn existing_skill_names(&self) -> AnycliResult<HashSet<String>>;
    fn install_skill_files(
        &mut self,
        name: &str,
        files: &[BundleSkillFile],
        overwrite: bool,
    ) -> AnycliResult<()>;
    fn sync_global_skills(&mut self) -> AnycliResult<()>;
}

fn skill_name_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"^[a-z0-9]+(-[a-z0-9]+)*$")
            .unwrap_or_else(|e| panic!("Invalid static skill name regex: {e}"))
    })
}

fn validate_skill_entry(entry: &BundleSkillEntry) -> AnycliResult<()> {
    if entry.name.len() > 128 || !skill_name_regex().is_match(&entry.name) {
        return Err(AnycliError::bundle(format!(
            "Invalid skill name '{}' in bundle: must match ^[a-z0-9]+(-[a-z0-9]+)*$",
            entry.name
        )));
    }

    let mut seen_paths = HashSet::new();
    for file in &entry.files {
        sanitize_relative_path(&file.relative_path, &entry.name)?;
        if !seen_paths.insert(file.relative_path.as_str()) {
            return Err(AnycliError::bundle(format!(
                "Duplicate relative path '{}' in skill '{}'",
                file.relative_path, entry.name
            )));
        }
        STANDARD.decode(file.content_base64.trim()).map_err(|e| {
            AnycliError::bundle(format!(
                "Invalid base64 content for '{}/{}': {e}",
                entry.name, file.relative_path
            ))
        })?;
    }

    Ok(())
}

fn sanitize_relative_path(rel_path: &str, skill_name: &str) -> AnycliResult<()> {
    if rel_path.is_empty() {
        return Err(AnycliError::bundle(format!(
            "Empty relative path in skill '{}'",
            skill_name
        )));
    }
    if rel_path.contains('\0') {
        return Err(AnycliError::bundle(format!(
            "Null byte in skill file path '{}' for '{}'",
            rel_path, skill_name
        )));
    }
    if rel_path.starts_with('/') || rel_path.starts_with('\\') || rel_path.contains('\\') {
        return Err(AnycliError::bundle(format!(
            "Unsafe path separators or leading slash in '{}' for '{}'",
            rel_path, skill_name
        )));
    }
    let bytes = rel_path.as_bytes();
    if bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
        return Err(AnycliError::bundle(format!(
            "Drive letter prefix is not allowed in skill path '{}' for '{}'",
            rel_path, skill_name
        )));
    }

    for segment in rel_path.split('/') {
        if segment.is_empty() || segment == "." || segment == ".." {
            return Err(AnycliError::bundle(format!(
                "Unsafe path segment '{}' in '{}' for '{}'",
                segment, rel_path, skill_name
            )));
        }
    }

    Ok(())
}

fn validate_envelope(envelope: &EncryptedBundleEnvelope) -> AnycliResult<()> {
    if envelope.format != BUNDLE_FORMAT {
        return Err(AnycliError::bundle(format!(
            "Unsupported bundle format '{}': expected '{BUNDLE_FORMAT}'",
            envelope.format
        )));
    }
    if envelope.version != BUNDLE_VERSION {
        return Err(AnycliError::bundle(format!(
            "Unsupported bundle version {}: expected {BUNDLE_VERSION}",
            envelope.version
        )));
    }
    if envelope.kdf != "scrypt" {
        return Err(AnycliError::bundle(format!(
            "Unsupported bundle KDF '{}': expected 'scrypt'",
            envelope.kdf
        )));
    }
    if envelope.cipher != "aes-256-gcm" {
        return Err(AnycliError::bundle(format!(
            "Unsupported bundle cipher '{}': expected 'aes-256-gcm'",
            envelope.cipher
        )));
    }
    if envelope.kdf_params.n > MAX_SCRYPT_N {
        return Err(AnycliError::bundle(format!(
            "Unsupported scrypt cost N={}: exceeds maximum {MAX_SCRYPT_N}",
            envelope.kdf_params.n
        )));
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn apply_item_strategy<F>(
    name: &str,
    existing: &mut HashSet<String>,
    strategy: ImportStrategy,
    dry_run: bool,
    kind_label: &str,
    section: &mut ImportSectionReport,
    warnings: &mut Vec<String>,
    persist: F,
) -> AnycliResult<bool>
where
    F: FnOnce(bool) -> AnycliResult<()>,
{
    if existing.contains(name) {
        match strategy {
            ImportStrategy::Overwrite => {
                if !dry_run {
                    persist(true)?;
                }
                section.overwritten.push(name.to_string());
                Ok(true)
            }
            ImportStrategy::Merge => {
                section.skipped.push(name.to_string());
                warnings.push(format!(
                    "Skipped existing {kind_label} '{name}' (merge strategy)"
                ));
                Ok(false)
            }
            ImportStrategy::Skip => {
                section.skipped.push(name.to_string());
                Ok(false)
            }
        }
    } else {
        if !dry_run {
            persist(false)?;
        }
        existing.insert(name.to_string());
        section.imported.push(name.to_string());
        Ok(true)
    }
}

/// Validates, decrypts, decompresses, and imports an encrypted `anycli` bundle.
pub fn import_bundle(
    targets: &mut dyn BundleTargets,
    options: &ImportOptions,
) -> AnycliResult<ImportReport> {
    if !options.bundle_path.exists() {
        return Err(AnycliError::not_found(format!(
            "Bundle file not found: {}",
            options.bundle_path.display()
        )));
    }

    let raw = fs::read_to_string(&options.bundle_path).map_err(|e| {
        AnycliError::bundle(format!(
            "Failed to read bundle {}: {e}",
            options.bundle_path.display()
        ))
    })?;

    let envelope: EncryptedBundleEnvelope = serde_json::from_str(&raw).map_err(|e| {
        AnycliError::bundle(format!(
            "Invalid encrypted bundle envelope at {}: {e}",
            options.bundle_path.display()
        ))
    })?;
    validate_envelope(&envelope)?;

    let salt = STANDARD
        .decode(envelope.salt.trim())
        .map_err(|e| AnycliError::bundle(format!("Invalid base64 bundle salt: {e}")))?;

    let key = derive_key_scrypt(&options.password, &salt, &envelope.kdf_params)
        .map_err(|e| AnycliError::bundle(format!("Bundle key derivation failed: {e}")))?;

    let compressed = decrypt_aes_gcm(
        &EncryptedPayload {
            iv: envelope.iv,
            auth_tag: envelope.auth_tag,
            ciphertext: envelope.ciphertext,
        },
        &key,
        Some(BUNDLE_AAD),
    )
    .map_err(|_| {
        AnycliError::bundle("Failed to decrypt bundle: wrong password or tampered bundle")
    })?;

    let decoder = GzDecoder::new(&compressed[..]);
    let mut decompressed = Vec::new();
    decoder
        .take(MAX_DECOMPRESSED_BYTES + 1)
        .read_to_end(&mut decompressed)
        .map_err(|e| AnycliError::bundle(format!("Failed to decompress bundle payload: {e}")))?;

    if (decompressed.len() as u64) > MAX_DECOMPRESSED_BYTES {
        return Err(AnycliError::bundle(format!(
            "Decompressed bundle payload exceeds maximum allowed size ({MAX_DECOMPRESSED_BYTES} bytes)"
        )));
    }

    let payload: BundlePayload = serde_json::from_slice(&decompressed)
        .map_err(|e| AnycliError::bundle(format!("Invalid bundle payload JSON: {e}")))?;

    if payload.version != BUNDLE_VERSION {
        return Err(AnycliError::bundle(format!(
            "Unsupported bundle payload version {}: expected {BUNDLE_VERSION}",
            payload.version
        )));
    }

    // Validate all skill names and relative paths up front before mutating targets.
    for skill in &payload.skills {
        validate_skill_entry(skill)?;
    }

    let mut report = ImportReport {
        dry_run: options.dry_run,
        only: options.only,
        strategy: options.strategy,
        servers: ImportSectionReport::default(),
        credentials: ImportSectionReport::default(),
        skills: ImportSectionReport::default(),
        warnings: Vec::new(),
    };

    let apply_mcps = matches!(options.only, BundleScope::All | BundleScope::Mcps);
    let apply_skills = matches!(options.only, BundleScope::All | BundleScope::Skills);

    if apply_mcps {
        let mut existing_servers = targets.existing_server_names()?;
        for server in payload.servers {
            let name = server.name.clone();
            apply_item_strategy(
                &name,
                &mut existing_servers,
                options.strategy,
                options.dry_run,
                "MCP server",
                &mut report.servers,
                &mut report.warnings,
                |_| targets.save_server(server),
            )?;
        }

        let mut existing_creds = targets.existing_credential_servers()?;
        for cred in payload.credentials {
            let server_name = cred.server_name.clone();
            apply_item_strategy(
                &server_name,
                &mut existing_creds,
                options.strategy,
                options.dry_run,
                "credential",
                &mut report.credentials,
                &mut report.warnings,
                |_| targets.save_credential(cred),
            )?;
        }
    }

    if apply_skills {
        let mut existing_skills = targets.existing_skill_names()?;
        let mut any_skill_written = false;
        for skill in payload.skills {
            let wrote = apply_item_strategy(
                &skill.name,
                &mut existing_skills,
                options.strategy,
                options.dry_run,
                "skill",
                &mut report.skills,
                &mut report.warnings,
                |overwrite| targets.install_skill_files(&skill.name, &skill.files, overwrite),
            )?;
            if wrote {
                any_skill_written = true;
            }
        }

        if !options.dry_run && options.sync_global_skills && any_skill_written {
            targets.sync_global_skills()?;
        }
    }

    Ok(report)
}
