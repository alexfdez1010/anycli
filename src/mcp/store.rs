use std::collections::BTreeMap;

use chrono::Utc;

use crate::core::errors::{AnycliError, AnycliResult};
use crate::core::paths::AnycliPaths;
use crate::crypto::{ensure_master_key, EncryptedVault};
use crate::types::mcp::{
    AuthStatusState, McpAuthConfig, McpAuthStatus, McpServerConfig, RedactedMcpAuth,
    RedactedMcpServerConfig, StoredOAuthCredential,
};

const SERVERS_VAULT_AAD: &str = "anycli-vault:servers";
const CREDENTIALS_VAULT_AAD: &str = "anycli-vault:credentials";

#[derive(Debug, Clone)]
pub struct ServerStore {
    vault: EncryptedVault<BTreeMap<String, McpServerConfig>>,
}

impl ServerStore {
    pub fn new(paths: &AnycliPaths) -> AnycliResult<Self> {
        paths.ensure_base_dirs()?;
        let key = ensure_master_key(paths, true)?;
        let vault = EncryptedVault::new(paths.servers_vault_file.clone(), SERVERS_VAULT_AAD, key);
        Ok(Self { vault })
    }

    pub fn list(&self) -> AnycliResult<Vec<McpServerConfig>> {
        let map = self.vault.read_or_default(BTreeMap::new)?;
        Ok(map.into_values().collect())
    }

    pub fn get(&self, name: &str) -> AnycliResult<Option<McpServerConfig>> {
        let map = self.vault.read_or_default(BTreeMap::new)?;
        Ok(map.get(name).cloned())
    }

    pub fn require(&self, name: &str) -> AnycliResult<McpServerConfig> {
        self.get(name)?.ok_or_else(|| {
            AnycliError::not_found(format!("MCP server '{name}' is not registered."))
                .with_hint("Run: anycli mcp list")
        })
    }

    pub fn upsert(&self, mut server: McpServerConfig) -> AnycliResult<McpServerConfig> {
        let name = server.name.trim().to_string();
        if name.is_empty() {
            return Err(AnycliError::validation("MCP server name cannot be empty."));
        }
        server.name = name.clone();
        let now = Utc::now().to_rfc3339();
        if server.updated_at.trim().is_empty() {
            server.updated_at = now.clone();
        }

        let updated = self.vault.update(BTreeMap::new, |mut map| {
            if server.created_at.trim().is_empty() {
                server.created_at = map
                    .get(&name)
                    .map(|existing| existing.created_at.clone())
                    .unwrap_or_else(|| now.clone());
            }
            map.insert(name.clone(), server.clone());
            map
        })?;

        Ok(updated.get(&name).cloned().unwrap_or(server))
    }

    pub fn remove(&self, name: &str) -> AnycliResult<bool> {
        let mut removed = false;
        self.vault.update(BTreeMap::new, |mut map| {
            removed = map.remove(name).is_some();
            map
        })?;
        Ok(removed)
    }

    pub fn set_enabled(&self, name: &str, enabled: bool) -> AnycliResult<McpServerConfig> {
        let _existing = self.require(name)?;
        let now = Utc::now().to_rfc3339();
        let updated = self.vault.update(BTreeMap::new, |mut map| {
            if let Some(entry) = map.get_mut(name) {
                entry.enabled = enabled;
                entry.updated_at = now.clone();
            }
            map
        })?;
        updated.get(name).cloned().ok_or_else(|| {
            AnycliError::not_found(format!("MCP server '{name}' is not registered."))
                .with_hint("Run: anycli mcp list")
        })
    }
}

/// Redacts all secret material (bearer tokens, OAuth client secrets/IDs,
/// raw header values, and raw environment variable values) from a server config.
pub fn redact_server(server: &McpServerConfig) -> RedactedMcpServerConfig {
    let env_keys = server
        .env
        .as_ref()
        .map(|env| env.keys().cloned().collect::<Vec<_>>());
    let header_keys = server
        .headers
        .as_ref()
        .map(|headers| headers.keys().cloned().collect::<Vec<_>>());

    let auth = match &server.auth {
        McpAuthConfig::None => RedactedMcpAuth::None,
        McpAuthConfig::Bearer { token, token_env } => RedactedMcpAuth::Bearer {
            has_token: token.as_ref().is_some_and(|t| !t.trim().is_empty()),
            token_env: token_env.clone(),
        },
        McpAuthConfig::Oauth {
            client_id,
            client_secret,
            scopes,
            callback_port,
        } => RedactedMcpAuth::Oauth {
            has_client_id: client_id.as_ref().is_some_and(|id| !id.trim().is_empty()),
            has_client_secret: client_secret
                .as_ref()
                .is_some_and(|secret| !secret.trim().is_empty()),
            scopes: scopes.clone(),
            callback_port: *callback_port,
        },
    };

    RedactedMcpServerConfig {
        name: server.name.clone(),
        transport: server.transport,
        enabled: server.enabled,
        description: server.description.clone(),
        tags: server.tags.clone(),
        command: server.command.clone(),
        args: server.args.clone(),
        env_keys,
        cwd: server.cwd.clone(),
        url: server.url.clone(),
        header_keys,
        header_env: server.header_env.clone(),
        auth,
        timeout_ms: server.timeout_ms,
        created_at: server.created_at.clone(),
        updated_at: server.updated_at.clone(),
    }
}

#[derive(Debug, Clone)]
pub struct CredentialStore {
    vault: EncryptedVault<BTreeMap<String, StoredOAuthCredential>>,
}

impl CredentialStore {
    pub fn new(paths: &AnycliPaths) -> AnycliResult<Self> {
        paths.ensure_base_dirs()?;
        let key = ensure_master_key(paths, true)?;
        let vault = EncryptedVault::new(
            paths.credentials_vault_file.clone(),
            CREDENTIALS_VAULT_AAD,
            key,
        );
        Ok(Self { vault })
    }

    pub fn get(&self, server_name: &str) -> AnycliResult<Option<StoredOAuthCredential>> {
        let map = self.vault.read_or_default(BTreeMap::new)?;
        Ok(map.get(server_name).cloned())
    }

    pub fn set(&self, mut cred: StoredOAuthCredential) -> AnycliResult<StoredOAuthCredential> {
        let name = cred.server_name.trim().to_string();
        if name.is_empty() {
            return Err(AnycliError::validation(
                "Credential serverName cannot be empty.",
            ));
        }
        cred.server_name = name.clone();
        if cred.updated_at.trim().is_empty() {
            cred.updated_at = Utc::now().to_rfc3339();
        }
        self.vault.update(BTreeMap::new, |mut map| {
            map.insert(name.clone(), cred.clone());
            map
        })?;
        Ok(cred)
    }

    pub fn delete(&self, server_name: &str) -> AnycliResult<bool> {
        let mut deleted = false;
        self.vault.update(BTreeMap::new, |mut map| {
            deleted = map.remove(server_name).is_some();
            map
        })?;
        Ok(deleted)
    }

    pub fn list(&self) -> AnycliResult<Vec<StoredOAuthCredential>> {
        let map = self.vault.read_or_default(BTreeMap::new)?;
        Ok(map.into_values().collect())
    }

    pub fn clear_all(&self) -> AnycliResult<()> {
        self.vault.write(&BTreeMap::new())
    }

    pub fn get_auth_status(&self, server: &McpServerConfig) -> McpAuthStatus {
        match &server.auth {
            McpAuthConfig::None => McpAuthStatus {
                server: server.name.clone(),
                auth_type: "none".to_string(),
                state: AuthStatusState::None,
                expires_at: None,
                scopes: None,
                has_refresh_token: None,
                hint: None,
            },
            McpAuthConfig::Bearer { token, token_env } => {
                if token.as_ref().is_some_and(|t| !t.trim().is_empty()) {
                    McpAuthStatus {
                        server: server.name.clone(),
                        auth_type: "bearer".to_string(),
                        state: AuthStatusState::Bearer,
                        expires_at: None,
                        scopes: None,
                        has_refresh_token: None,
                        hint: None,
                    }
                } else if let Some(env_name) = token_env {
                    let has_env = std::env::var(env_name)
                        .ok()
                        .is_some_and(|v| !v.trim().is_empty());
                    if has_env {
                        McpAuthStatus {
                            server: server.name.clone(),
                            auth_type: "bearer".to_string(),
                            state: AuthStatusState::EnvBearer,
                            expires_at: None,
                            scopes: None,
                            has_refresh_token: None,
                            hint: Some(format!("Using bearer token from {env_name}")),
                        }
                    } else {
                        McpAuthStatus {
                            server: server.name.clone(),
                            auth_type: "bearer".to_string(),
                            state: AuthStatusState::Unauthenticated,
                            expires_at: None,
                            scopes: None,
                            has_refresh_token: None,
                            hint: Some(format!("Set environment variable {env_name}")),
                        }
                    }
                } else {
                    McpAuthStatus {
                        server: server.name.clone(),
                        auth_type: "bearer".to_string(),
                        state: AuthStatusState::Unauthenticated,
                        expires_at: None,
                        scopes: None,
                        has_refresh_token: None,
                        hint: Some("No bearer token configured.".to_string()),
                    }
                }
            }
            McpAuthConfig::Oauth { scopes, .. } => match self.get(&server.name) {
                Ok(Some(cred)) => {
                    let has_refresh = cred
                        .refresh_token
                        .as_ref()
                        .is_some_and(|t| !t.trim().is_empty());
                    let resolved_scopes = cred
                        .scope
                        .as_deref()
                        .map(|s| {
                            s.split_whitespace()
                                .map(ToOwned::to_owned)
                                .collect::<Vec<_>>()
                        })
                        .filter(|v| !v.is_empty())
                        .or_else(|| scopes.clone());

                    let is_expired = cred
                        .expires_at
                        .as_deref()
                        .and_then(|raw| chrono::DateTime::parse_from_rfc3339(raw).ok())
                        .is_some_and(|dt| dt.with_timezone(&Utc) <= Utc::now());

                    let (state, hint) = if is_expired {
                        if has_refresh {
                            (
                                AuthStatusState::ExpiredRefreshable,
                                Some(
                                    "Access token expired; will refresh automatically on next call."
                                        .to_string(),
                                ),
                            )
                        } else {
                            (
                                AuthStatusState::Expired,
                                Some(format!("Run: anycli mcp login {}", server.name)),
                            )
                        }
                    } else {
                        (AuthStatusState::Authenticated, None)
                    };

                    McpAuthStatus {
                        server: server.name.clone(),
                        auth_type: "oauth".to_string(),
                        state,
                        expires_at: cred.expires_at,
                        scopes: resolved_scopes,
                        has_refresh_token: Some(has_refresh),
                        hint,
                    }
                }
                Ok(None) => McpAuthStatus {
                    server: server.name.clone(),
                    auth_type: "oauth".to_string(),
                    state: AuthStatusState::Unauthenticated,
                    expires_at: None,
                    scopes: scopes.clone(),
                    has_refresh_token: Some(false),
                    hint: Some(format!("Run: anycli mcp login {}", server.name)),
                },
                Err(err) => McpAuthStatus {
                    server: server.name.clone(),
                    auth_type: "oauth".to_string(),
                    state: AuthStatusState::Unauthenticated,
                    expires_at: None,
                    scopes: scopes.clone(),
                    has_refresh_token: None,
                    hint: Some(format!("Failed to read credential vault: {err}")),
                },
            },
        }
    }
}
