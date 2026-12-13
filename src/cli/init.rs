use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

use clap::Args;
use serde::Serialize;
use serde_json::{json, Value};

use crate::core::config::ConfigStore;
use crate::core::errors::AnycliResult;
use crate::core::paths::AnycliPaths;
use crate::crypto::{ensure_master_key, has_master_key, rotate_master_key, EncryptedVault};
use crate::mcp::catalog::ToolCatalog;
use crate::mcp::store::{CredentialStore, ServerStore};
use crate::skills::scanner::{resolve_effective_skill_roots, scan_skill_roots};
use crate::types::mcp::{McpServerConfig, StoredOAuthCredential};
use crate::types::skills::SkillIndexCache;

const SERVERS_VAULT_AAD: &str = "anycli-vault:servers";
const CREDENTIALS_VAULT_AAD: &str = "anycli-vault:credentials";

#[derive(Debug, Args)]
pub struct InitArgs {
    /// Generate a new master key (rotating existing encrypted vaults if present)
    #[arg(long)]
    pub force_new_key: bool,
}

#[derive(Debug, Args)]
pub struct StatusArgs {}

#[derive(Debug, Args)]
pub struct DoctorArgs {}

#[derive(Debug, Serialize)]
struct InitResult {
    #[serde(rename = "homeDir")]
    home_dir: String,
    #[serde(rename = "masterKeyCreated")]
    master_key_created: bool,
    #[serde(rename = "configFile")]
    config_file: String,
    #[serde(rename = "serversVault")]
    servers_vault: String,
    #[serde(rename = "credentialsVault")]
    credentials_vault: String,
}

#[derive(Debug, Serialize)]
struct DoctorCheck {
    name: String,
    ok: bool,
    status: &'static str,
    message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    detail: Option<Value>,
}

#[derive(Debug, Serialize)]
struct DoctorReport {
    healthy: bool,
    checks: Vec<DoctorCheck>,
}

pub fn run_init(paths: &AnycliPaths, args: InitArgs) -> AnycliResult<Value> {
    paths.ensure_base_dirs()?;

    let master_key_created = if args.force_new_key {
        if paths.master_key_file.exists() {
            rotate_master_key(paths, |old_key, new_key| {
                if paths.servers_vault_file.exists() {
                    let old_vault: EncryptedVault<BTreeMap<String, McpServerConfig>> =
                        EncryptedVault::new(
                            paths.servers_vault_file.clone(),
                            SERVERS_VAULT_AAD,
                            old_key,
                        );
                    let data = old_vault.read_or_default(BTreeMap::new)?;
                    let new_vault = EncryptedVault::new(
                        paths.servers_vault_file.clone(),
                        SERVERS_VAULT_AAD,
                        new_key,
                    );
                    new_vault.write(&data)?;
                }
                if paths.credentials_vault_file.exists() {
                    let old_vault: EncryptedVault<BTreeMap<String, StoredOAuthCredential>> =
                        EncryptedVault::new(
                            paths.credentials_vault_file.clone(),
                            CREDENTIALS_VAULT_AAD,
                            old_key,
                        );
                    let data = old_vault.read_or_default(BTreeMap::new)?;
                    let new_vault = EncryptedVault::new(
                        paths.credentials_vault_file.clone(),
                        CREDENTIALS_VAULT_AAD,
                        new_key,
                    );
                    new_vault.write(&data)?;
                }
                Ok(())
            })?;
            true
        } else {
            let existed = has_master_key(paths);
            ensure_master_key(paths, true)?;
            !existed
        }
    } else {
        let existed = has_master_key(paths);
        ensure_master_key(paths, true)?;
        !existed
    };

    ConfigStore::new(paths.clone()).ensure_initialized()?;

    if !paths.servers_vault_file.exists() {
        let server_store = ServerStore::new(paths)?;
        let _ = server_store.remove("__init__")?;
    }
    if !paths.credentials_vault_file.exists() {
        let cred_store = CredentialStore::new(paths)?;
        cred_store.clear_all()?;
    }

    let result = InitResult {
        home_dir: paths.home_dir.to_string_lossy().into_owned(),
        master_key_created,
        config_file: paths.config_file.to_string_lossy().into_owned(),
        servers_vault: paths.servers_vault_file.to_string_lossy().into_owned(),
        credentials_vault: paths.credentials_vault_file.to_string_lossy().into_owned(),
    };

    Ok(serde_json::to_value(result)?)
}

fn count_canonical_skills(skills_dir: &Path) -> usize {
    if !skills_dir.is_dir() {
        return 0;
    }
    let Ok(entries) = fs::read_dir(skills_dir) else {
        return 0;
    };
    entries
        .filter_map(|e| e.ok())
        .filter(|entry| {
            let p = entry.path();
            p.is_dir() && p.join("SKILL.md").is_file()
        })
        .count()
}

pub fn run_status(paths: &AnycliPaths) -> AnycliResult<Value> {
    let config_exists = paths.config_file.is_file();
    let config = ConfigStore::new(paths.clone()).load()?;
    let master_key_present = has_master_key(paths);
    let servers_vault_exists = paths.servers_vault_file.is_file();
    let credentials_vault_exists = paths.credentials_vault_file.is_file();

    let (server_total, server_enabled, credentials_count) = if master_key_present {
        match ensure_master_key(paths, false) {
            Ok(key) => {
                let servers_map: BTreeMap<String, McpServerConfig> = if servers_vault_exists {
                    EncryptedVault::new(paths.servers_vault_file.clone(), SERVERS_VAULT_AAD, key)
                        .read_or_default(BTreeMap::new)?
                } else {
                    BTreeMap::new()
                };
                let creds_map: BTreeMap<String, StoredOAuthCredential> = if credentials_vault_exists
                {
                    EncryptedVault::new(
                        paths.credentials_vault_file.clone(),
                        CREDENTIALS_VAULT_AAD,
                        key,
                    )
                    .read_or_default(BTreeMap::new)?
                } else {
                    BTreeMap::new()
                };
                let total = servers_map.len();
                let enabled = servers_map.values().filter(|s| s.enabled).count();
                (total, enabled, creds_map.len())
            }
            Err(_) => (0, 0, 0),
        }
    } else {
        (0, 0, 0)
    };

    let catalog = ToolCatalog::new(paths).load().ok();
    let (catalog_servers, catalog_tools, catalog_resources, catalog_prompts, catalog_updated_at) =
        match catalog {
            Some(idx) => {
                let tools: usize = idx.servers.values().map(|s| s.tools.len()).sum();
                let resources: usize = idx.servers.values().map(|s| s.resources.len()).sum();
                let prompts: usize = idx.servers.values().map(|s| s.prompts.len()).sum();
                let updated = if paths.tools_cache_file.is_file() {
                    Some(idx.updated_at)
                } else {
                    None
                };
                (idx.servers.len(), tools, resources, prompts, updated)
            }
            None => (0, 0, 0, 0, None),
        };

    let canonical_skills = count_canonical_skills(&paths.skills_dir);
    let roots = resolve_effective_skill_roots(&config.skill_roots, None);
    let discovered_skills = scan_skill_roots(&roots)?.len();

    let initialized = paths.home_dir.is_dir()
        && master_key_present
        && config_exists
        && servers_vault_exists
        && credentials_vault_exists;

    Ok(json!({
        "initialized": initialized,
        "homeDir": paths.home_dir.to_string_lossy(),
        "vault": {
            "masterKeyPresent": master_key_present,
            "configExists": config_exists,
            "serversVaultExists": servers_vault_exists,
            "credentialsVaultExists": credentials_vault_exists,
        },
        "servers": {
            "total": server_total,
            "enabled": server_enabled,
        },
        "credentialsCount": credentials_count,
        "catalog": {
            "cacheExists": paths.tools_cache_file.is_file(),
            "servers": catalog_servers,
            "tools": catalog_tools,
            "resources": catalog_resources,
            "prompts": catalog_prompts,
            "updatedAt": catalog_updated_at,
        },
        "skills": {
            "canonical": canonical_skills,
            "discovered": discovered_skills,
            "cacheExists": paths.skills_cache_file.is_file(),
        }
    }))
}

#[cfg(unix)]
fn posix_mode(path: &Path) -> Option<u32> {
    use std::os::unix::fs::PermissionsExt;
    fs::metadata(path)
        .ok()
        .map(|m| m.permissions().mode() & 0o777)
}

#[cfg(not(unix))]
fn posix_mode(_path: &Path) -> Option<u32> {
    None
}

fn find_broken_symlinks(dir: &Path) -> Vec<String> {
    let mut broken = Vec::new();
    let Ok(entries) = fs::read_dir(dir) else {
        return broken;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if let Ok(meta) = fs::symlink_metadata(&path) {
            if meta.file_type().is_symlink() && !path.exists() {
                broken.push(path.to_string_lossy().into_owned());
            }
        }
    }
    broken.sort();
    broken
}

pub fn run_doctor(paths: &AnycliPaths) -> AnycliResult<Value> {
    let mut checks = Vec::new();

    // 1. homeDir check
    if !paths.home_dir.is_dir() {
        checks.push(DoctorCheck {
            name: "homeDir".to_string(),
            ok: false,
            status: "fail",
            message: format!(
                "Home directory does not exist: {}",
                paths.home_dir.display()
            ),
            detail: None,
        });
    } else if let Some(mode) = posix_mode(&paths.home_dir) {
        let too_open = (mode & 0o077) != 0;
        checks.push(DoctorCheck {
            name: "homeDir".to_string(),
            ok: !too_open,
            status: if too_open { "fail" } else { "pass" },
            message: if too_open {
                format!(
                    "Home directory {} has overly permissive mode {:04o} (expected 0700)",
                    paths.home_dir.display(),
                    mode
                )
            } else {
                format!(
                    "Home directory {} exists with mode {:04o}",
                    paths.home_dir.display(),
                    mode
                )
            },
            detail: Some(
                json!({ "path": paths.home_dir.to_string_lossy(), "mode": format!("{mode:04o}") }),
            ),
        });
    } else {
        checks.push(DoctorCheck {
            name: "homeDir".to_string(),
            ok: true,
            status: "pass",
            message: format!("Home directory {} exists", paths.home_dir.display()),
            detail: Some(json!({ "path": paths.home_dir.to_string_lossy() })),
        });
    }

    // 2. masterKey check
    let env_key_set = std::env::var("ANYCLI_MASTER_KEY")
        .ok()
        .is_some_and(|v| !v.trim().is_empty());
    let key_result = ensure_master_key(paths, false);

    if env_key_set {
        match &key_result {
            Ok(_) => checks.push(DoctorCheck {
                name: "masterKey".to_string(),
                ok: true,
                status: "pass",
                message: "Valid master key loaded from ANYCLI_MASTER_KEY".to_string(),
                detail: Some(json!({ "source": "env" })),
            }),
            Err(err) => checks.push(DoctorCheck {
                name: "masterKey".to_string(),
                ok: false,
                status: "fail",
                message: format!("Invalid ANYCLI_MASTER_KEY: {err}"),
                detail: Some(json!({ "source": "env" })),
            }),
        }
    } else if !paths.master_key_file.is_file() {
        checks.push(DoctorCheck {
            name: "masterKey".to_string(),
            ok: false,
            status: "fail",
            message: format!(
                "Master key file not found at {}",
                paths.master_key_file.display()
            ),
            detail: Some(json!({ "path": paths.master_key_file.to_string_lossy() })),
        });
    } else {
        let mode_opt = posix_mode(&paths.master_key_file);
        let bad_mode = mode_opt.is_some_and(|m| m != 0o600);
        match (&key_result, bad_mode) {
            (Err(err), _) => checks.push(DoctorCheck {
                name: "masterKey".to_string(),
                ok: false,
                status: "fail",
                message: format!("Failed to load master key: {err}"),
                detail: Some(json!({ "path": paths.master_key_file.to_string_lossy() })),
            }),
            (Ok(_), true) => {
                let mode = mode_opt.unwrap_or(0);
                checks.push(DoctorCheck {
                    name: "masterKey".to_string(),
                    ok: false,
                    status: "fail",
                    message: format!(
                        "Master key {} has mode {:04o}; expected 0600",
                        paths.master_key_file.display(),
                        mode
                    ),
                    detail: Some(json!({
                        "path": paths.master_key_file.to_string_lossy(),
                        "mode": format!("{mode:04o}"),
                    })),
                });
            }
            (Ok(_), false) => checks.push(DoctorCheck {
                name: "masterKey".to_string(),
                ok: true,
                status: "pass",
                message: format!(
                    "Master key {} is valid with 0600 permissions",
                    paths.master_key_file.display()
                ),
                detail: Some(json!({
                    "path": paths.master_key_file.to_string_lossy(),
                    "mode": "0600",
                })),
            }),
        }
    }

    // 3. configFile check
    if !paths.config_file.is_file() {
        checks.push(DoctorCheck {
            name: "configFile".to_string(),
            ok: false,
            status: "fail",
            message: format!("Config file not found at {}", paths.config_file.display()),
            detail: None,
        });
    } else {
        match ConfigStore::new(paths.clone()).load() {
            Ok(cfg) => checks.push(DoctorCheck {
                name: "configFile".to_string(),
                ok: true,
                status: "pass",
                message: "Configuration file is valid".to_string(),
                detail: Some(json!({
                    "version": cfg.version,
                    "skillRoots": cfg.skill_roots.len(),
                    "globalSyncTargets": cfg.global_sync_targets,
                })),
            }),
            Err(err) => checks.push(DoctorCheck {
                name: "configFile".to_string(),
                ok: false,
                status: "fail",
                message: format!("Invalid config file: {err}"),
                detail: None,
            }),
        }
    }

    // 4. serversVault check
    match (&key_result, paths.servers_vault_file.is_file()) {
        (_, false) => checks.push(DoctorCheck {
            name: "serversVault".to_string(),
            ok: false,
            status: "fail",
            message: format!(
                "Servers vault not found at {}",
                paths.servers_vault_file.display()
            ),
            detail: None,
        }),
        (Err(_), true) => checks.push(DoctorCheck {
            name: "serversVault".to_string(),
            ok: false,
            status: "fail",
            message: "Cannot decrypt servers vault without a valid master key".to_string(),
            detail: None,
        }),
        (Ok(key), true) => {
            let vault: EncryptedVault<BTreeMap<String, McpServerConfig>> =
                EncryptedVault::new(paths.servers_vault_file.clone(), SERVERS_VAULT_AAD, *key);
            match vault.read_or_default(BTreeMap::new) {
                Ok(map) => checks.push(DoctorCheck {
                    name: "serversVault".to_string(),
                    ok: true,
                    status: "pass",
                    message: format!("Servers vault decrypted ({} servers)", map.len()),
                    detail: Some(json!({ "serverCount": map.len() })),
                }),
                Err(err) => checks.push(DoctorCheck {
                    name: "serversVault".to_string(),
                    ok: false,
                    status: "fail",
                    message: format!("Failed to decrypt servers vault: {err}"),
                    detail: None,
                }),
            }
        }
    }

    // 5. credentialsVault check
    match (&key_result, paths.credentials_vault_file.is_file()) {
        (_, false) => checks.push(DoctorCheck {
            name: "credentialsVault".to_string(),
            ok: false,
            status: "fail",
            message: format!(
                "Credentials vault not found at {}",
                paths.credentials_vault_file.display()
            ),
            detail: None,
        }),
        (Err(_), true) => checks.push(DoctorCheck {
            name: "credentialsVault".to_string(),
            ok: false,
            status: "fail",
            message: "Cannot decrypt credentials vault without a valid master key".to_string(),
            detail: None,
        }),
        (Ok(key), true) => {
            let vault: EncryptedVault<BTreeMap<String, StoredOAuthCredential>> =
                EncryptedVault::new(
                    paths.credentials_vault_file.clone(),
                    CREDENTIALS_VAULT_AAD,
                    *key,
                );
            match vault.read_or_default(BTreeMap::new) {
                Ok(map) => checks.push(DoctorCheck {
                    name: "credentialsVault".to_string(),
                    ok: true,
                    status: "pass",
                    message: format!("Credentials vault decrypted ({} entries)", map.len()),
                    detail: Some(json!({ "credentialCount": map.len() })),
                }),
                Err(err) => checks.push(DoctorCheck {
                    name: "credentialsVault".to_string(),
                    ok: false,
                    status: "fail",
                    message: format!("Failed to decrypt credentials vault: {err}"),
                    detail: None,
                }),
            }
        }
    }

    // 6. toolsCache check
    if !paths.tools_cache_file.exists() {
        checks.push(DoctorCheck {
            name: "toolsCache".to_string(),
            ok: true,
            status: "warn",
            message: "Tool catalog cache has not been created yet (run: anycli sync)".to_string(),
            detail: Some(json!({ "exists": false })),
        });
    } else {
        match ToolCatalog::new(paths).load() {
            Ok(cat) => {
                let tool_count: usize = cat.servers.values().map(|s| s.tools.len()).sum();
                checks.push(DoctorCheck {
                    name: "toolsCache".to_string(),
                    ok: true,
                    status: "pass",
                    message: format!(
                        "Tool catalog cache is readable ({} servers, {} tools)",
                        cat.servers.len(),
                        tool_count
                    ),
                    detail: Some(json!({
                        "exists": true,
                        "servers": cat.servers.len(),
                        "tools": tool_count,
                    })),
                });
            }
            Err(err) => checks.push(DoctorCheck {
                name: "toolsCache".to_string(),
                ok: false,
                status: "fail",
                message: format!("Tool catalog cache is unreadable: {err}"),
                detail: Some(json!({ "exists": true })),
            }),
        }
    }

    // 7. skillsCache check
    if !paths.skills_cache_file.exists() {
        checks.push(DoctorCheck {
            name: "skillsCache".to_string(),
            ok: true,
            status: "warn",
            message: "Skills index cache has not been created yet (run: anycli skills index)"
                .to_string(),
            detail: Some(json!({ "exists": false })),
        });
    } else {
        match fs::read_to_string(&paths.skills_cache_file)
            .map_err(|e| e.to_string())
            .and_then(|raw| {
                serde_json::from_str::<SkillIndexCache>(&raw).map_err(|e| e.to_string())
            }) {
            Ok(cache) => checks.push(DoctorCheck {
                name: "skillsCache".to_string(),
                ok: true,
                status: "pass",
                message: format!(
                    "Skills index cache is readable ({} skills)",
                    cache.documents.len()
                ),
                detail: Some(json!({
                    "exists": true,
                    "skills": cache.documents.len(),
                })),
            }),
            Err(err) => checks.push(DoctorCheck {
                name: "skillsCache".to_string(),
                ok: false,
                status: "fail",
                message: format!("Skills index cache is unreadable: {err}"),
                detail: Some(json!({ "exists": true })),
            }),
        }
    }

    // 8. globalSkillTargets check
    let mut target_details = Vec::new();
    let mut broken_links_total = Vec::new();
    for target in &paths.global_agent_targets {
        let exists = target.skills_dir.is_dir();
        let broken = if exists {
            find_broken_symlinks(&target.skills_dir)
        } else {
            Vec::new()
        };
        let count = if exists {
            count_canonical_skills(&target.skills_dir)
        } else {
            0
        };
        broken_links_total.extend(broken.clone());
        target_details.push(json!({
            "agent": target.agent,
            "skillsDir": target.skills_dir.to_string_lossy(),
            "exists": exists,
            "preferCopy": target.prefer_copy,
            "skillCount": count,
            "brokenSymlinks": broken,
        }));
    }

    let targets_ok = broken_links_total.is_empty();
    checks.push(DoctorCheck {
        name: "globalSkillTargets".to_string(),
        ok: targets_ok,
        status: if targets_ok { "pass" } else { "fail" },
        message: if targets_ok {
            "Global agent skill sync targets are healthy".to_string()
        } else {
            format!(
                "Found {} broken symlink(s) in global skill targets",
                broken_links_total.len()
            )
        },
        detail: Some(Value::Array(target_details)),
    });

    let healthy = checks.iter().all(|c| c.ok);
    Ok(serde_json::to_value(DoctorReport { healthy, checks })?)
}
