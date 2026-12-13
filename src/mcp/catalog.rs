use std::collections::BTreeMap;
use std::fs;
use std::io::Write;
use std::sync::Arc;

use chrono::Utc;
use futures_util::future::join_all;
use serde::{Deserialize, Serialize};
use tokio::sync::Semaphore;

use crate::core::errors::{AnycliError, AnycliResult};
use crate::core::paths::{ensure_dir_secure, AnycliPaths};
use crate::mcp::client::McpClient;
use crate::mcp::store::CredentialStore;
use crate::types::mcp::{
    CachedTool, McpServerConfig, ServerCatalogError, ServerCatalogSnapshot, ToolCatalogIndex,
};

const CATALOG_VERSION: u32 = 1;
const MAX_CONCURRENT_SYNCS: usize = 4;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CatalogToolEntry {
    pub server: String,
    #[serde(rename = "ref")]
    pub tool_ref: String,
    pub tool: CachedTool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ServerSyncOutcome {
    pub server: String,
    pub ok: bool,
    #[serde(rename = "toolCount")]
    pub tool_count: usize,
    #[serde(rename = "resourceCount")]
    pub resource_count: usize,
    #[serde(rename = "promptCount")]
    pub prompt_count: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<ServerCatalogError>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CatalogSyncReport {
    #[serde(rename = "updatedAt")]
    pub updated_at: String,
    pub synced: usize,
    pub failed: usize,
    pub outcomes: Vec<ServerSyncOutcome>,
}

#[derive(Debug, Clone)]
pub struct ToolCatalog {
    paths: AnycliPaths,
}

fn empty_catalog() -> ToolCatalogIndex {
    ToolCatalogIndex {
        version: CATALOG_VERSION,
        updated_at: Utc::now().to_rfc3339(),
        servers: BTreeMap::new(),
    }
}

fn is_method_not_found(err: &AnycliError) -> bool {
    err.details
        .as_ref()
        .and_then(|d| d.get("jsonrpcCode"))
        .and_then(|c| c.as_i64())
        == Some(-32601)
}

fn error_code_string(err: &AnycliError) -> String {
    serde_json::to_value(err.code)
        .ok()
        .and_then(|v| v.as_str().map(ToOwned::to_owned))
        .unwrap_or_else(|| "INTERNAL_ERROR".to_string())
}

async fn fetch_server_snapshot(
    paths: &AnycliPaths,
    creds: &CredentialStore,
    server: &McpServerConfig,
    timeout_ms: Option<u64>,
) -> AnycliResult<ServerCatalogSnapshot> {
    let client = McpClient::connect(paths, creds, server, timeout_ms).await?;

    let tools_res = client.list_tools().await;
    let resources_res = match client.list_resources().await {
        Ok(r) => Ok(r),
        Err(ref e) if is_method_not_found(e) => Ok(Vec::new()),
        Err(e) => Err(e),
    };
    let prompts_res = match client.list_prompts().await {
        Ok(p) => Ok(p),
        Err(ref e) if is_method_not_found(e) => Ok(Vec::new()),
        Err(e) => Err(e),
    };
    let server_info = client.server_info().cloned();

    let _ = client.close().await;

    let tools = tools_res?;
    let resources = resources_res?;
    let prompts = prompts_res?;

    Ok(ServerCatalogSnapshot {
        server_name: server.name.clone(),
        transport: server.transport,
        synced_at: Utc::now().to_rfc3339(),
        server_info,
        tools,
        resources,
        prompts,
        last_error: None,
    })
}

impl ToolCatalog {
    pub fn new(paths: &AnycliPaths) -> Self {
        Self {
            paths: paths.clone(),
        }
    }

    pub fn load(&self) -> AnycliResult<ToolCatalogIndex> {
        if !self.paths.tools_cache_file.exists() {
            return Ok(empty_catalog());
        }
        let raw = fs::read_to_string(&self.paths.tools_cache_file).map_err(|e| {
            AnycliError::io(format!(
                "Failed to read tool catalog at {}: {e}",
                self.paths.tools_cache_file.display()
            ))
        })?;
        let parsed: ToolCatalogIndex = serde_json::from_str(&raw).map_err(|e| {
            AnycliError::validation(format!(
                "Corrupt tool catalog cache at {}: {e}",
                self.paths.tools_cache_file.display()
            ))
        })?;
        Ok(parsed)
    }

    pub fn save(&self, index: &ToolCatalogIndex) -> AnycliResult<()> {
        if let Some(parent) = self.paths.tools_cache_file.parent() {
            ensure_dir_secure(parent)?;
        }
        let tmp = self.paths.tools_cache_file.with_file_name(format!(
            "tools.json.tmp.{}.{}",
            std::process::id(),
            rand::random::<u32>()
        ));
        let json = serde_json::to_string_pretty(index)? + "\n";
        let mut file = fs::File::create(&tmp)?;
        file.write_all(json.as_bytes())?;
        file.sync_all()?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = fs::set_permissions(&tmp, fs::Permissions::from_mode(0o600));
        }
        fs::rename(&tmp, &self.paths.tools_cache_file)?;
        Ok(())
    }

    pub fn parse_tool_ref(tool_ref: &str) -> AnycliResult<(String, String)> {
        let trimmed = tool_ref.trim();
        let Some((server, tool)) = trimmed.split_once('/') else {
            return Err(AnycliError::validation(format!(
                "Invalid tool reference '{tool_ref}'; expected '<server>/<tool>'."
            ))
            .with_hint("Run: anycli find <query>"));
        };
        let server = server.trim();
        let tool = tool.trim();
        if server.is_empty() || tool.is_empty() {
            return Err(AnycliError::validation(format!(
                "Invalid tool reference '{tool_ref}'; expected non-empty '<server>/<tool>'."
            ))
            .with_hint("Run: anycli find <query>"));
        }
        Ok((server.to_string(), tool.to_string()))
    }

    pub async fn sync_server(
        &self,
        creds: &CredentialStore,
        server: &McpServerConfig,
        timeout_ms: Option<u64>,
    ) -> AnycliResult<ServerCatalogSnapshot> {
        let snapshot = fetch_server_snapshot(&self.paths, creds, server, timeout_ms).await?;
        let mut index = self.load().unwrap_or_else(|_| empty_catalog());
        index.version = CATALOG_VERSION;
        index.updated_at = Utc::now().to_rfc3339();
        index.servers.insert(server.name.clone(), snapshot.clone());
        self.save(&index)?;
        Ok(snapshot)
    }

    pub async fn sync_all(
        &self,
        creds: &CredentialStore,
        servers: &[McpServerConfig],
        timeout_ms: Option<u64>,
    ) -> AnycliResult<CatalogSyncReport> {
        let enabled_servers: Vec<McpServerConfig> =
            servers.iter().filter(|s| s.enabled).cloned().collect();
        let semaphore = Arc::new(Semaphore::new(MAX_CONCURRENT_SYNCS));
        let paths = self.paths.clone();

        let futures = enabled_servers.into_iter().map(|server| {
            let sem = Arc::clone(&semaphore);
            let paths = paths.clone();
            let creds = creds.clone();
            async move {
                let _permit = sem.acquire_owned().await;
                let res = fetch_server_snapshot(&paths, &creds, &server, timeout_ms).await;
                (server, res)
            }
        });

        let results = join_all(futures).await;

        let mut index = self.load().unwrap_or_else(|_| empty_catalog());
        index.version = CATALOG_VERSION;
        let now = Utc::now().to_rfc3339();
        index.updated_at = now.clone();

        let mut synced = 0usize;
        let mut failed = 0usize;
        let mut outcomes = Vec::with_capacity(results.len());

        for (server, res) in results {
            match res {
                Ok(snapshot) => {
                    synced += 1;
                    outcomes.push(ServerSyncOutcome {
                        server: server.name.clone(),
                        ok: true,
                        tool_count: snapshot.tools.len(),
                        resource_count: snapshot.resources.len(),
                        prompt_count: snapshot.prompts.len(),
                        error: None,
                    });
                    index.servers.insert(server.name, snapshot);
                }
                Err(err) => {
                    failed += 1;
                    let cat_err = ServerCatalogError {
                        code: error_code_string(&err),
                        message: err.message.clone(),
                        at: now.clone(),
                    };
                    let entry = index
                        .servers
                        .entry(server.name.clone())
                        .or_insert_with(|| ServerCatalogSnapshot {
                            server_name: server.name.clone(),
                            transport: server.transport,
                            synced_at: now.clone(),
                            server_info: None,
                            tools: Vec::new(),
                            resources: Vec::new(),
                            prompts: Vec::new(),
                            last_error: None,
                        });
                    entry.last_error = Some(cat_err.clone());
                    outcomes.push(ServerSyncOutcome {
                        server: server.name,
                        ok: false,
                        tool_count: entry.tools.len(),
                        resource_count: entry.resources.len(),
                        prompt_count: entry.prompts.len(),
                        error: Some(cat_err),
                    });
                }
            }
        }

        self.save(&index)?;

        Ok(CatalogSyncReport {
            updated_at: now,
            synced,
            failed,
            outcomes,
        })
    }

    pub fn list_tools(&self, server_filter: Option<&str>) -> AnycliResult<Vec<CatalogToolEntry>> {
        let index = self.load()?;
        let mut entries = Vec::new();
        for (server_name, snapshot) in index.servers {
            if let Some(filter) = server_filter {
                if server_name != filter {
                    continue;
                }
            }
            for tool in snapshot.tools {
                let tool_ref = format!("{server_name}/{}", tool.name);
                entries.push(CatalogToolEntry {
                    server: server_name.clone(),
                    tool_ref,
                    tool,
                });
            }
        }
        Ok(entries)
    }

    pub fn get_tool(&self, tool_ref: &str) -> AnycliResult<Option<CatalogToolEntry>> {
        let (server_name, tool_name) = Self::parse_tool_ref(tool_ref)?;
        let index = self.load()?;
        let Some(snapshot) = index.servers.get(&server_name) else {
            return Ok(None);
        };
        let found = snapshot
            .tools
            .iter()
            .find(|t| t.name == tool_name)
            .cloned()
            .map(|tool| CatalogToolEntry {
                server: server_name.clone(),
                tool_ref: format!("{server_name}/{}", tool.name),
                tool,
            });
        Ok(found)
    }

    pub fn require_tool(&self, tool_ref: &str) -> AnycliResult<CatalogToolEntry> {
        self.get_tool(tool_ref)?.ok_or_else(|| {
            AnycliError::not_found(format!("Tool '{tool_ref}' not found in catalog."))
                .with_hint("Run: anycli sync && anycli find <query>")
        })
    }
}
