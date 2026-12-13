use anycli::bundle::{
    export_bundle, import_bundle, resolve_password, BundleSources, BundleTargets, PasswordOptions,
    BUNDLE_AAD,
};
use anycli::core::errors::{AnycliError, AnycliResult};
use anycli::core::paths::AnycliPaths;
use anycli::crypto::{
    decrypt_aes_gcm, derive_key_scrypt, encrypt_aes_gcm, ensure_master_key, has_master_key,
    parse_master_key, rotate_master_key, write_file_atomic_secure, EncryptedPayload,
    EncryptedVault, DEFAULT_SCRYPT_PARAMS,
};
use anycli::types::bundle::{
    BundlePayload, BundleScope, BundleSkillEntry, BundleSkillFile, EncryptedBundleEnvelope,
    ExportOptions, ImportOptions, ImportStrategy, ScryptParams,
};
use anycli::types::mcp::{McpAuthConfig, McpServerConfig, McpTransportType, StoredOAuthCredential};
use anycli::types::output::ErrorCode;
use base64::{engine::general_purpose::STANDARD, Engine as _};
use flate2::{write::GzEncoder, Compression};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::io::{IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use tempfile::TempDir;

/// Serializes tests that read or mutate process-wide environment variables (`ANYCLI_MASTER_KEY`, etc.).
static ENV_LOCK: Mutex<()> = Mutex::new(());

struct EnvGuard {
    key: &'static str,
    prev: Option<String>,
}

impl EnvGuard {
    fn set(key: &'static str, value: &str) -> Self {
        let prev = std::env::var(key).ok();
        std::env::set_var(key, value);
        Self { key, prev }
    }

    fn unset(key: &'static str) -> Self {
        let prev = std::env::var(key).ok();
        std::env::remove_var(key);
        Self { key, prev }
    }
}

impl Drop for EnvGuard {
    fn drop(&mut self) {
        if let Some(ref old) = self.prev {
            std::env::set_var(self.key, old);
        } else {
            std::env::remove_var(self.key);
        }
    }
}

fn sample_server(name: &str, url: &str) -> McpServerConfig {
    McpServerConfig {
        name: name.to_string(),
        transport: McpTransportType::Http,
        enabled: true,
        description: Some(format!("Server {name}")),
        tags: Some(vec!["test".to_string()]),
        command: None,
        args: None,
        env: None,
        cwd: None,
        url: Some(url.to_string()),
        headers: None,
        header_env: None,
        auth: McpAuthConfig::Oauth {
            client_id: Some("cid-123".to_string()),
            client_secret: None,
            scopes: Some(vec!["read".to_string()]),
            callback_port: Some(8080),
        },
        timeout_ms: Some(15_000),
        created_at: "2026-01-01T00:00:00Z".to_string(),
        updated_at: "2026-01-01T00:00:00Z".to_string(),
    }
}

fn sample_credential(server_name: &str, token: &str) -> StoredOAuthCredential {
    StoredOAuthCredential {
        server_name: server_name.to_string(),
        server_url: format!("https://{server_name}.example.com/mcp"),
        access_token: token.to_string(),
        refresh_token: Some(format!("refresh-{token}")),
        token_type: Some("Bearer".to_string()),
        expires_at: Some("2027-01-01T00:00:00Z".to_string()),
        scope: Some("read write".to_string()),
        client_id: Some("cid-123".to_string()),
        client_secret: None,
        token_endpoint: Some("https://auth.example.com/token".to_string()),
        issuer: Some("https://auth.example.com".to_string()),
        updated_at: "2026-01-01T00:00:00Z".to_string(),
    }
}

#[derive(Default)]
struct MockSources {
    servers: Vec<McpServerConfig>,
    credentials: Vec<StoredOAuthCredential>,
    skill_dirs: Vec<(String, PathBuf)>,
}

impl BundleSources for MockSources {
    fn list_servers(&self) -> AnycliResult<Vec<McpServerConfig>> {
        Ok(self.servers.clone())
    }

    fn list_credentials(&self) -> AnycliResult<Vec<StoredOAuthCredential>> {
        Ok(self.credentials.clone())
    }

    fn list_skill_dirs(&self) -> AnycliResult<Vec<(String, PathBuf)>> {
        Ok(self.skill_dirs.clone())
    }
}

#[derive(Default)]
struct MockTargets {
    servers: HashMap<String, McpServerConfig>,
    credentials: HashMap<String, StoredOAuthCredential>,
    skills: HashMap<String, Vec<BundleSkillFile>>,
    skill_overwrites: Vec<(String, bool)>,
    sync_calls: usize,
}

impl BundleTargets for MockTargets {
    fn existing_server_names(&self) -> AnycliResult<HashSet<String>> {
        Ok(self.servers.keys().cloned().collect())
    }

    fn save_server(&mut self, server: McpServerConfig) -> AnycliResult<()> {
        self.servers.insert(server.name.clone(), server);
        Ok(())
    }

    fn existing_credential_servers(&self) -> AnycliResult<HashSet<String>> {
        Ok(self.credentials.keys().cloned().collect())
    }

    fn save_credential(&mut self, cred: StoredOAuthCredential) -> AnycliResult<()> {
        self.credentials.insert(cred.server_name.clone(), cred);
        Ok(())
    }

    fn existing_skill_names(&self) -> AnycliResult<HashSet<String>> {
        Ok(self.skills.keys().cloned().collect())
    }

    fn install_skill_files(
        &mut self,
        name: &str,
        files: &[BundleSkillFile],
        overwrite: bool,
    ) -> AnycliResult<()> {
        self.skill_overwrites.push((name.to_string(), overwrite));
        self.skills.insert(name.to_string(), files.to_vec());
        Ok(())
    }

    fn sync_global_skills(&mut self) -> AnycliResult<()> {
        self.sync_calls += 1;
        Ok(())
    }
}

fn write_forged_bundle(path: &Path, password: &str, payload: &BundlePayload) {
    let json = serde_json::to_vec(payload).unwrap();
    let mut encoder = GzEncoder::new(Vec::new(), Compression::default());
    encoder.write_all(&json).unwrap();
    let compressed = encoder.finish().unwrap();

    let params = ScryptParams {
        n: 1024,
        r: 8,
        p: 1,
        key_len: 32,
    };
    let salt = b"0123456789abcdef";
    let key = derive_key_scrypt(password, salt, &params).unwrap();
    let encrypted = encrypt_aes_gcm(&compressed, &key, Some(BUNDLE_AAD)).unwrap();

    let envelope = EncryptedBundleEnvelope {
        format: "anycli-bundle".to_string(),
        version: 1,
        created_at: "2026-01-01T00:00:00Z".to_string(),
        kdf: "scrypt".to_string(),
        kdf_params: params,
        cipher: "aes-256-gcm".to_string(),
        salt: STANDARD.encode(salt),
        iv: encrypted.iv,
        auth_tag: encrypted.auth_tag,
        ciphertext: encrypted.ciphertext,
    };
    let out = serde_json::to_string_pretty(&envelope).unwrap();
    fs::write(path, out).unwrap();
}

#[test]
fn aes_gcm_roundtrip_and_tamper_detection() {
    let key = [0x42u8; 32];
    let plaintext = b"super secret oauth token and config";
    let aad = b"anycli-test-aad";

    let encrypted = encrypt_aes_gcm(plaintext, &key, Some(aad)).unwrap();
    assert_eq!(STANDARD.decode(&encrypted.iv).unwrap().len(), 12);
    assert_eq!(STANDARD.decode(&encrypted.auth_tag).unwrap().len(), 16);

    let decrypted = decrypt_aes_gcm(&encrypted, &key, Some(aad)).unwrap();
    assert_eq!(decrypted, plaintext);

    // Empty plaintext round-trip without AAD
    let empty_enc = encrypt_aes_gcm(b"", &key, None).unwrap();
    assert_eq!(decrypt_aes_gcm(&empty_enc, &key, None).unwrap(), b"");

    // Distinct nonces on repeated encryption
    let encrypted2 = encrypt_aes_gcm(plaintext, &key, Some(aad)).unwrap();
    assert_ne!(encrypted.iv, encrypted2.iv);

    // Wrong AAD fails
    let err = decrypt_aes_gcm(&encrypted, &key, Some(b"wrong-aad")).unwrap_err();
    assert_eq!(err.code, ErrorCode::CryptoError);
    assert_eq!(
        decrypt_aes_gcm(&encrypted, &key, None).unwrap_err().code,
        ErrorCode::CryptoError
    );

    // Wrong key fails
    let wrong_key = [0x99u8; 32];
    assert_eq!(
        decrypt_aes_gcm(&encrypted, &wrong_key, Some(aad))
            .unwrap_err()
            .code,
        ErrorCode::CryptoError
    );

    // Bad key lengths fail
    assert_eq!(
        encrypt_aes_gcm(plaintext, &[0u8; 16], None)
            .unwrap_err()
            .code,
        ErrorCode::CryptoError
    );
    assert_eq!(
        decrypt_aes_gcm(&encrypted, &[0u8; 31], Some(aad))
            .unwrap_err()
            .code,
        ErrorCode::CryptoError
    );

    // Tampered ciphertext fails
    let mut ct_bytes = STANDARD.decode(&encrypted.ciphertext).unwrap();
    ct_bytes[0] ^= 0xff;
    let tampered_ct = EncryptedPayload {
        ciphertext: STANDARD.encode(ct_bytes),
        ..encrypted.clone()
    };
    assert_eq!(
        decrypt_aes_gcm(&tampered_ct, &key, Some(aad))
            .unwrap_err()
            .code,
        ErrorCode::CryptoError
    );

    // Tampered authTag fails
    let mut tag_bytes = STANDARD.decode(&encrypted.auth_tag).unwrap();
    tag_bytes[0] ^= 0x01;
    let tampered_tag = EncryptedPayload {
        auth_tag: STANDARD.encode(tag_bytes),
        ..encrypted.clone()
    };
    assert_eq!(
        decrypt_aes_gcm(&tampered_tag, &key, Some(aad))
            .unwrap_err()
            .code,
        ErrorCode::CryptoError
    );

    // Invalid base64 or wrong IV/tag lengths fail
    let bad_b64 = EncryptedPayload {
        iv: "!!!not-base64!!!".to_string(),
        ..encrypted.clone()
    };
    assert_eq!(
        decrypt_aes_gcm(&bad_b64, &key, Some(aad)).unwrap_err().code,
        ErrorCode::CryptoError
    );

    let short_iv = EncryptedPayload {
        iv: STANDARD.encode([0u8; 8]),
        ..encrypted
    };
    assert_eq!(
        decrypt_aes_gcm(&short_iv, &key, Some(aad))
            .unwrap_err()
            .code,
        ErrorCode::CryptoError
    );
}

#[test]
fn scrypt_derivation_and_parameter_validation() {
    let salt = b"random-salt-1234";
    let fast_params = ScryptParams {
        n: 1024,
        r: 8,
        p: 1,
        key_len: 32,
    };

    let k1 = derive_key_scrypt("correct-horse", salt, &fast_params).unwrap();
    let k2 = derive_key_scrypt("correct-horse", salt, &fast_params).unwrap();
    let k3 = derive_key_scrypt("wrong-horse", salt, &fast_params).unwrap();
    assert_eq!(k1, k2);
    assert_ne!(k1, k3);

    // Verify DEFAULT_SCRYPT_PARAMS constant values and execution
    assert_eq!(DEFAULT_SCRYPT_PARAMS.n, 32768);
    assert_eq!(DEFAULT_SCRYPT_PARAMS.r, 8);
    assert_eq!(DEFAULT_SCRYPT_PARAMS.p, 1);
    assert_eq!(DEFAULT_SCRYPT_PARAMS.key_len, 32);
    let kd = derive_key_scrypt("pw", salt, &DEFAULT_SCRYPT_PARAMS).unwrap();
    assert_ne!(kd, [0u8; 32]);

    // Non-power-of-two N must be rejected
    let bad_n = ScryptParams {
        n: 1000,
        ..fast_params.clone()
    };
    assert_eq!(
        derive_key_scrypt("pw", salt, &bad_n).unwrap_err().code,
        ErrorCode::CryptoError
    );

    // N < 2 rejected
    let zero_n = ScryptParams {
        n: 1,
        ..fast_params.clone()
    };
    assert_eq!(
        derive_key_scrypt("pw", salt, &zero_n).unwrap_err().code,
        ErrorCode::CryptoError
    );

    // key_len != 32 rejected
    let bad_len = ScryptParams {
        key_len: 16,
        ..fast_params
    };
    assert_eq!(
        derive_key_scrypt("pw", salt, &bad_len).unwrap_err().code,
        ErrorCode::CryptoError
    );
}

#[test]
fn atomic_write_sets_secure_permissions() {
    let tmp = TempDir::new().unwrap();
    let nested = tmp.path().join("secure_dir").join("secret.dat");
    write_file_atomic_secure(&nested, b"secret-v1").unwrap();
    assert_eq!(fs::read(&nested).unwrap(), b"secret-v1");

    write_file_atomic_secure(&nested, b"secret-v2").unwrap();
    assert_eq!(fs::read(&nested).unwrap(), b"secret-v2");

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let dir_mode = fs::metadata(nested.parent().unwrap())
            .unwrap()
            .permissions()
            .mode()
            & 0o777;
        let file_mode = fs::metadata(&nested).unwrap().permissions().mode() & 0o777;
        assert_eq!(dir_mode, 0o700);
        assert_eq!(file_mode, 0o600);
    }

    // No leftover temp files
    let entries: Vec<_> = fs::read_dir(nested.parent().unwrap())
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(entries, vec!["secret.dat".to_string()]);
}

#[test]
fn master_key_parsing_precedence_creation_and_rotation() {
    let _guard = ENV_LOCK.lock().unwrap();
    let _unset = EnvGuard::unset("ANYCLI_MASTER_KEY");

    // Hex and base64 parsing
    let raw_bytes = [0xab_u8; 32];
    let hex_str = hex::encode(raw_bytes);
    let b64_str = STANDARD.encode(raw_bytes);
    assert_eq!(
        parse_master_key(&format!("  {hex_str}\n")).unwrap(),
        raw_bytes
    );
    assert_eq!(
        parse_master_key(&hex_str.to_uppercase()).unwrap(),
        raw_bytes
    );
    assert_eq!(
        parse_master_key(&format!(" {b64_str} ")).unwrap(),
        raw_bytes
    );

    assert!(parse_master_key("").is_err());
    assert!(parse_master_key("abcd").is_err());
    assert!(parse_master_key(&"z".repeat(64)).is_err());
    assert!(parse_master_key(&STANDARD.encode([1u8; 31])).is_err());

    let tmp = TempDir::new().unwrap();
    let paths = AnycliPaths::resolve(Some(tmp.path()));

    assert!(!has_master_key(&paths));
    assert!(ensure_master_key(&paths, false).is_err());

    // Create missing key atomically
    let created = ensure_master_key(&paths, true).unwrap();
    assert!(has_master_key(&paths));
    assert_eq!(ensure_master_key(&paths, false).unwrap(), created);

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = fs::metadata(&paths.master_key_file)
            .unwrap()
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(mode, 0o600);
    }

    // Vault backed by file key + rotation
    let vault_path = paths.vault_dir.join("test.enc");
    let vault =
        EncryptedVault::<BTreeMap<String, String>>::new(vault_path.clone(), "test-vault", created);
    let mut initial = BTreeMap::new();
    initial.insert("api".to_string(), "token-1".to_string());
    vault.write(&initial).unwrap();

    // Failed rotation must leave master.key untouched
    let failed = rotate_master_key(&paths, |_old, _new| {
        Err(AnycliError::internal("simulated re-encrypt failure"))
    });
    assert!(failed.is_err());
    assert_eq!(ensure_master_key(&paths, false).unwrap(), created);

    // Successful rotation re-encrypts vault and updates key file
    rotate_master_key(&paths, |old_key, new_key| {
        assert_eq!(old_key, created);
        assert_ne!(old_key, new_key);
        let old_v = EncryptedVault::<BTreeMap<String, String>>::new(
            vault_path.clone(),
            "test-vault",
            old_key,
        );
        let data = old_v.read_or_default(BTreeMap::new)?;
        let new_v = EncryptedVault::<BTreeMap<String, String>>::new(
            vault_path.clone(),
            "test-vault",
            new_key,
        );
        new_v.write(&data)?;
        Ok(())
    })
    .unwrap();

    let rotated = ensure_master_key(&paths, false).unwrap();
    assert_ne!(rotated, created);
    let new_vault =
        EncryptedVault::<BTreeMap<String, String>>::new(vault_path.clone(), "test-vault", rotated);
    assert_eq!(new_vault.read_or_default(BTreeMap::new).unwrap(), initial);

    // Old key can no longer decrypt rotated vault
    let stale_vault =
        EncryptedVault::<BTreeMap<String, String>>::new(vault_path, "test-vault", created);
    assert_eq!(
        stale_vault.read_or_default(BTreeMap::new).unwrap_err().code,
        ErrorCode::CryptoError
    );

    // ANYCLI_MASTER_KEY env var takes precedence and blocks rotation
    let env_key = [0x11u8; 32];
    let _set = EnvGuard::set("ANYCLI_MASTER_KEY", &STANDARD.encode(env_key));
    assert_eq!(ensure_master_key(&paths, false).unwrap(), env_key);
    assert!(rotate_master_key(&paths, |_, _| Ok(())).is_err());
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct VaultState {
    items: Vec<String>,
}

#[test]
fn encrypted_vault_envelope_aad_and_update() {
    let tmp = TempDir::new().unwrap();
    let vault_path = tmp.path().join("vault").join("items.enc");
    let key = [0x77u8; 32];

    let vault = EncryptedVault::<VaultState>::new(vault_path.clone(), "servers-v1", key);

    // Missing file returns default without creating file
    let def = vault
        .read_or_default(|| VaultState { items: vec![] })
        .unwrap();
    assert_eq!(def.items, Vec::<String>::new());
    assert!(!vault_path.exists());

    // Update creates file and returns transformed state
    let updated = vault
        .update(
            || VaultState { items: vec![] },
            |mut s| {
                s.items.push("alpha".to_string());
                s
            },
        )
        .unwrap();
    assert_eq!(updated.items, vec!["alpha".to_string()]);
    assert!(vault_path.exists());

    // Check raw JSON envelope shape on disk
    let raw: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&vault_path).unwrap()).unwrap();
    assert_eq!(raw["version"], 1);
    assert_eq!(raw["cipher"], "aes-256-gcm");
    assert!(raw["iv"].is_string());
    assert!(raw["authTag"].is_string());
    assert!(raw["ciphertext"].is_string());

    // Reading with a different AAD label fails (cross-vault swap defense)
    let wrong_aad_vault =
        EncryptedVault::<VaultState>::new(vault_path.clone(), "credentials-v1", key);
    assert_eq!(
        wrong_aad_vault
            .read_or_default(|| VaultState { items: vec![] })
            .unwrap_err()
            .code,
        ErrorCode::CryptoError
    );

    // Unsupported version fails
    let mut bad_ver = raw.clone();
    bad_ver["version"] = serde_json::json!(99);
    fs::write(&vault_path, serde_json::to_string(&bad_ver).unwrap()).unwrap();
    assert_eq!(
        vault
            .read_or_default(|| VaultState { items: vec![] })
            .unwrap_err()
            .code,
        ErrorCode::CryptoError
    );
}

#[test]
fn password_resolution_sources_and_non_interactive_error() {
    let _guard = ENV_LOCK.lock().unwrap();
    let tmp = TempDir::new().unwrap();
    let pw_file = tmp.path().join("pass.txt");
    fs::write(&pw_file, "file-secret-pw\r\n").unwrap();

    let _env_pw = EnvGuard::set("ANYCLI_TEST_BUNDLE_PW", "env-secret-pw");

    // Direct password wins
    let direct = resolve_password(
        &PasswordOptions {
            password: Some("direct-pw".to_string()),
            password_env: Some("ANYCLI_TEST_BUNDLE_PW".to_string()),
            password_file: Some(pw_file.clone()),
        },
        "export",
    )
    .unwrap();
    assert_eq!(direct, "direct-pw");

    // Env var next
    let from_env = resolve_password(
        &PasswordOptions {
            password: None,
            password_env: Some("ANYCLI_TEST_BUNDLE_PW".to_string()),
            password_file: Some(pw_file.clone()),
        },
        "export",
    )
    .unwrap();
    assert_eq!(from_env, "env-secret-pw");

    // File next (trailing newline trimmed)
    let from_file = resolve_password(
        &PasswordOptions {
            password: None,
            password_env: None,
            password_file: Some(pw_file),
        },
        "import",
    )
    .unwrap();
    assert_eq!(from_file, "file-secret-pw");

    // Missing env var fails
    let missing_env = resolve_password(
        &PasswordOptions {
            password: None,
            password_env: Some("ANYCLI_NONEXISTENT_PW_VAR_12345".to_string()),
            password_file: None,
        },
        "export",
    )
    .unwrap_err();
    assert_eq!(missing_env.code, ErrorCode::ValidationError);

    // Non-interactive mode without password fails cleanly with hint
    if !std::io::stdin().is_terminal() || !std::io::stderr().is_terminal() {
        let err = resolve_password(&PasswordOptions::default(), "export").unwrap_err();
        assert_eq!(err.code, ErrorCode::ValidationError);
        assert!(err.message.contains("non-interactive"));
        assert!(err.hint.as_deref().unwrap_or("").contains("--password-env"));
    }
}

#[test]
fn bundle_export_import_roundtrip_scopes_and_strategies() {
    let tmp = TempDir::new().unwrap();
    let skill_root = tmp.path().join("skills").join("code-review");
    fs::create_dir_all(skill_root.join("scripts")).unwrap();
    fs::create_dir_all(skill_root.join("references")).unwrap();
    fs::write(skill_root.join("SKILL.md"), "# Code Review\nCheck diffs.\n").unwrap();
    let script_path = skill_root.join("scripts").join("lint.sh");
    fs::write(&script_path, "#!/bin/sh\necho ok\n").unwrap();
    fs::write(skill_root.join("references").join("guide.md"), "Guide\n").unwrap();

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&script_path, fs::Permissions::from_mode(0o755)).unwrap();
    }

    let sources = MockSources {
        servers: vec![
            sample_server("github", "https://api.github.com/mcp"),
            sample_server("linear", "https://mcp.linear.app/sse"),
        ],
        credentials: vec![sample_credential("github", "tok-abc")],
        skill_dirs: vec![("code-review".to_string(), skill_root)],
    };

    let bundle_path = tmp.path().join("backup.anycli-bundle");
    let export_res = export_bundle(
        &sources,
        &ExportOptions {
            out_path: bundle_path.clone(),
            password: "strong-bundle-password".to_string(),
            include_credentials: true,
            only: BundleScope::All,
            anycli_version: "0.1.0".to_string(),
        },
    )
    .unwrap();

    assert_eq!(export_res.servers_count, 2);
    assert_eq!(export_res.credentials_count, 1);
    assert_eq!(export_res.skills_count, 1);
    assert!(export_res.bytes_written > 0);

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = fs::metadata(&bundle_path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
    }

    // Wrong password fails with BundleError
    let mut empty_targets = MockTargets::default();
    let wrong_pw_err = import_bundle(
        &mut empty_targets,
        &ImportOptions {
            bundle_path: bundle_path.clone(),
            password: "wrong-password".to_string(),
            only: BundleScope::All,
            strategy: ImportStrategy::Merge,
            dry_run: false,
            sync_global_skills: false,
        },
    )
    .unwrap_err();
    assert_eq!(wrong_pw_err.code, ErrorCode::BundleError);

    // Dry run does not mutate targets
    let dry_report = import_bundle(
        &mut empty_targets,
        &ImportOptions {
            bundle_path: bundle_path.clone(),
            password: "strong-bundle-password".to_string(),
            only: BundleScope::All,
            strategy: ImportStrategy::Merge,
            dry_run: true,
            sync_global_skills: true,
        },
    )
    .unwrap();
    assert!(dry_report.dry_run);
    assert_eq!(dry_report.servers.imported, vec!["github", "linear"]);
    assert_eq!(dry_report.credentials.imported, vec!["github"]);
    assert_eq!(dry_report.skills.imported, vec!["code-review"]);
    assert!(empty_targets.servers.is_empty());
    assert!(empty_targets.credentials.is_empty());
    assert!(empty_targets.skills.is_empty());
    assert_eq!(empty_targets.sync_calls, 0);

    // Merge strategy with existing github server, github cred, and code-review skill
    let mut merge_targets = MockTargets::default();
    merge_targets
        .servers
        .insert("github".to_string(), sample_server("github", "https://old"));
    merge_targets
        .credentials
        .insert("github".to_string(), sample_credential("github", "old-tok"));
    merge_targets
        .skills
        .insert("code-review".to_string(), vec![]);

    let merge_report = import_bundle(
        &mut merge_targets,
        &ImportOptions {
            bundle_path: bundle_path.clone(),
            password: "strong-bundle-password".to_string(),
            only: BundleScope::All,
            strategy: ImportStrategy::Merge,
            dry_run: false,
            sync_global_skills: true,
        },
    )
    .unwrap();

    assert_eq!(merge_report.servers.imported, vec!["linear"]);
    assert_eq!(merge_report.servers.skipped, vec!["github"]);
    assert_eq!(merge_report.credentials.skipped, vec!["github"]);
    assert_eq!(merge_report.skills.skipped, vec!["code-review"]);
    assert_eq!(merge_report.warnings.len(), 3);
    assert_eq!(
        merge_targets.servers["github"].url.as_deref(),
        Some("https://old")
    );
    assert_eq!(merge_targets.credentials["github"].access_token, "old-tok");
    assert_eq!(merge_targets.sync_calls, 0);

    // Skip strategy skips without warnings
    let mut skip_targets = MockTargets::default();
    skip_targets
        .servers
        .insert("github".to_string(), sample_server("github", "https://old"));
    let skip_report = import_bundle(
        &mut skip_targets,
        &ImportOptions {
            bundle_path: bundle_path.clone(),
            password: "strong-bundle-password".to_string(),
            only: BundleScope::Mcps,
            strategy: ImportStrategy::Skip,
            dry_run: false,
            sync_global_skills: true,
        },
    )
    .unwrap();
    assert!(skip_report.warnings.is_empty());
    assert_eq!(skip_report.servers.imported, vec!["linear"]);
    assert_eq!(skip_report.servers.skipped, vec!["github"]);
    assert!(skip_report.skills.imported.is_empty());

    // Overwrite strategy replaces existing and triggers global skill sync
    let mut overwrite_targets = MockTargets::default();
    overwrite_targets
        .servers
        .insert("github".to_string(), sample_server("github", "https://old"));
    overwrite_targets
        .credentials
        .insert("github".to_string(), sample_credential("github", "old-tok"));
    overwrite_targets
        .skills
        .insert("code-review".to_string(), vec![]);

    let ow_report = import_bundle(
        &mut overwrite_targets,
        &ImportOptions {
            bundle_path: bundle_path.clone(),
            password: "strong-bundle-password".to_string(),
            only: BundleScope::All,
            strategy: ImportStrategy::Overwrite,
            dry_run: false,
            sync_global_skills: true,
        },
    )
    .unwrap();

    assert!(ow_report.warnings.is_empty());
    assert_eq!(ow_report.servers.overwritten, vec!["github"]);
    assert_eq!(ow_report.servers.imported, vec!["linear"]);
    assert_eq!(ow_report.credentials.overwritten, vec!["github"]);
    assert_eq!(ow_report.skills.overwritten, vec!["code-review"]);
    assert_eq!(
        overwrite_targets.servers["github"].url.as_deref(),
        Some("https://api.github.com/mcp")
    );
    assert_eq!(
        overwrite_targets.credentials["github"].access_token,
        "tok-abc"
    );
    assert_eq!(
        overwrite_targets.skill_overwrites,
        vec![("code-review".to_string(), true)]
    );
    assert_eq!(overwrite_targets.sync_calls, 1);

    // Check POSIX relative paths and modes preserved in imported skill
    let imported_files = &overwrite_targets.skills["code-review"];
    let paths: Vec<&str> = imported_files
        .iter()
        .map(|f| f.relative_path.as_str())
        .collect();
    assert_eq!(
        paths,
        vec!["SKILL.md", "references/guide.md", "scripts/lint.sh"]
    );
    #[cfg(unix)]
    {
        let sh = imported_files
            .iter()
            .find(|f| f.relative_path == "scripts/lint.sh")
            .unwrap();
        assert_eq!(sh.mode & 0o777, 0o755);
    }

    // Export with include_credentials=false and only=Skills
    let skills_only_path = tmp.path().join("skills-only.bundle");
    let skills_res = export_bundle(
        &sources,
        &ExportOptions {
            out_path: skills_only_path.clone(),
            password: "pw".to_string(),
            include_credentials: false,
            only: BundleScope::Skills,
            anycli_version: "0.1.0".to_string(),
        },
    )
    .unwrap();
    assert_eq!(skills_res.servers_count, 0);
    assert_eq!(skills_res.credentials_count, 0);
    assert_eq!(skills_res.skills_count, 1);

    let mut no_cred_targets = MockTargets::default();
    let skills_report = import_bundle(
        &mut no_cred_targets,
        &ImportOptions {
            bundle_path: skills_only_path,
            password: "pw".to_string(),
            only: BundleScope::All,
            strategy: ImportStrategy::Merge,
            dry_run: false,
            sync_global_skills: false,
        },
    )
    .unwrap();
    assert!(skills_report.servers.imported.is_empty());
    assert!(skills_report.credentials.imported.is_empty());
    assert_eq!(skills_report.skills.imported, vec!["code-review"]);
}

#[cfg(unix)]
#[test]
fn export_rejects_escaping_and_broken_symlinks() {
    use std::os::unix::fs::symlink;

    let tmp = TempDir::new().unwrap();
    let outside_secret = tmp.path().join("outside-secret.txt");
    fs::write(&outside_secret, "top-secret").unwrap();

    let skill_dir = tmp.path().join("my-skill");
    fs::create_dir_all(&skill_dir).unwrap();
    fs::write(skill_dir.join("SKILL.md"), "# My Skill\n").unwrap();
    symlink(&outside_secret, skill_dir.join("leak.txt")).unwrap();

    let sources = MockSources {
        servers: vec![],
        credentials: vec![],
        skill_dirs: vec![("my-skill".to_string(), skill_dir.clone())],
    };

    let err = export_bundle(
        &sources,
        &ExportOptions {
            out_path: tmp.path().join("out.bundle"),
            password: "pw".to_string(),
            include_credentials: false,
            only: BundleScope::Skills,
            anycli_version: "0.1.0".to_string(),
        },
    )
    .unwrap_err();
    assert_eq!(err.code, ErrorCode::BundleError);
    assert!(err.message.contains("escapes skill root"));

    // Broken symlink is also rejected
    fs::remove_file(skill_dir.join("leak.txt")).unwrap();
    symlink(tmp.path().join("does-not-exist"), skill_dir.join("broken")).unwrap();
    let err2 = export_bundle(
        &sources,
        &ExportOptions {
            out_path: tmp.path().join("out2.bundle"),
            password: "pw".to_string(),
            include_credentials: false,
            only: BundleScope::Skills,
            anycli_version: "0.1.0".to_string(),
        },
    )
    .unwrap_err();
    assert_eq!(err2.code, ErrorCode::BundleError);
}

#[test]
fn import_rejects_tampered_envelope_bad_skill_names_and_path_traversal() {
    let tmp = TempDir::new().unwrap();
    let bundle_path = tmp.path().join("forged.bundle");
    let mut targets = MockTargets::default();

    // 1. Invalid skill names
    for bad_name in [
        "../evil",
        "BadName",
        "-leading",
        "trailing-",
        "bad_name",
        "two--dashes",
        "",
    ] {
        let payload = BundlePayload {
            version: 1,
            exported_at: "2026-01-01T00:00:00Z".to_string(),
            anycli_version: "0.1.0".to_string(),
            servers: vec![sample_server("good", "https://example.com")],
            credentials: vec![],
            skills: vec![BundleSkillEntry {
                name: bad_name.to_string(),
                files: vec![BundleSkillFile {
                    relative_path: "SKILL.md".to_string(),
                    content_base64: STANDARD.encode(b"# skill"),
                    mode: 0o644,
                }],
            }],
        };
        write_forged_bundle(&bundle_path, "pw", &payload);

        let err = import_bundle(
            &mut targets,
            &ImportOptions {
                bundle_path: bundle_path.clone(),
                password: "pw".to_string(),
                only: BundleScope::All,
                strategy: ImportStrategy::Merge,
                dry_run: false,
                sync_global_skills: false,
            },
        )
        .unwrap_err();
        assert_eq!(err.code, ErrorCode::BundleError, "name={bad_name}");
        // Fail-fast guarantee: server wasn't saved before skill validation failed
        assert!(targets.servers.is_empty());
    }

    // 2. Path traversal / unsafe relative_path payloads
    for bad_path in [
        "../etc/passwd",
        "sub/../../etc/passwd",
        "/abs/path.txt",
        "\\windows\\path.txt",
        "dir\\file.txt",
        "C:drive.txt",
        "C:/drive.txt",
        "./dot.txt",
        "a/./b.txt",
        "a//b.txt",
        "trailing/",
        "",
        "null\0byte.txt",
    ] {
        let payload = BundlePayload {
            version: 1,
            exported_at: "2026-01-01T00:00:00Z".to_string(),
            anycli_version: "0.1.0".to_string(),
            servers: vec![],
            credentials: vec![],
            skills: vec![BundleSkillEntry {
                name: "valid-skill".to_string(),
                files: vec![BundleSkillFile {
                    relative_path: bad_path.to_string(),
                    content_base64: STANDARD.encode(b"x"),
                    mode: 0o644,
                }],
            }],
        };
        write_forged_bundle(&bundle_path, "pw", &payload);

        let err = import_bundle(
            &mut targets,
            &ImportOptions {
                bundle_path: bundle_path.clone(),
                password: "pw".to_string(),
                only: BundleScope::All,
                strategy: ImportStrategy::Merge,
                dry_run: false,
                sync_global_skills: false,
            },
        )
        .unwrap_err();
        assert_eq!(err.code, ErrorCode::BundleError, "path={bad_path}");
    }

    // 3. Tampered bundle envelope ciphertext / format
    let valid_payload = BundlePayload {
        version: 1,
        exported_at: "2026-01-01T00:00:00Z".to_string(),
        anycli_version: "0.1.0".to_string(),
        servers: vec![],
        credentials: vec![],
        skills: vec![],
    };
    write_forged_bundle(&bundle_path, "pw", &valid_payload);
    let mut env: EncryptedBundleEnvelope =
        serde_json::from_str(&fs::read_to_string(&bundle_path).unwrap()).unwrap();
    let mut tag = STANDARD.decode(&env.auth_tag).unwrap();
    tag[0] ^= 0xff;
    env.auth_tag = STANDARD.encode(tag);
    fs::write(&bundle_path, serde_json::to_string(&env).unwrap()).unwrap();

    let tamper_err = import_bundle(
        &mut targets,
        &ImportOptions {
            bundle_path: bundle_path.clone(),
            password: "pw".to_string(),
            only: BundleScope::All,
            strategy: ImportStrategy::Merge,
            dry_run: false,
            sync_global_skills: false,
        },
    )
    .unwrap_err();
    assert_eq!(tamper_err.code, ErrorCode::BundleError);

    // Unsupported format
    env.format = "other-format".to_string();
    fs::write(&bundle_path, serde_json::to_string(&env).unwrap()).unwrap();
    let fmt_err = import_bundle(
        &mut targets,
        &ImportOptions {
            bundle_path,
            password: "pw".to_string(),
            only: BundleScope::All,
            strategy: ImportStrategy::Merge,
            dry_run: false,
            sync_global_skills: false,
        },
    )
    .unwrap_err();
    assert_eq!(fmt_err.code, ErrorCode::BundleError);
}
