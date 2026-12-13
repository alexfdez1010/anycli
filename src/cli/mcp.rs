use std::collections::BTreeMap;
use std::path::PathBuf;

use chrono::Utc;
use clap::{Args, Subcommand, ValueEnum};
use reqwest::header::{HeaderName, HeaderValue};
use serde_json::{json, Value};

use crate::core::errors::{AnycliError, AnycliResult};
use crate::core::paths::AnycliPaths;
use crate::mcp::catalog::{CatalogSyncReport, ServerSyncOutcome, ToolCatalog};
use crate::mcp::client::McpClient;
use crate::mcp::importers::import_mcp_servers_from_source;
use crate::mcp::oauth::{login_oauth_server, validate_http_url, OAuthLoginOptions};
use crate::mcp::store::{redact_server, CredentialStore, ServerStore};
use crate::types::mcp::{McpAuthConfig, McpServerConfig, McpTransportType};
use crate::types::output::ErrorCode;

#[derive(Debug, Args)]
pub struct McpArgs {
    #[command(subcommand)]
    pub command: McpSubcommand,
}

#[derive(Debug, Subcommand)]
pub enum McpSubcommand {
    /// Register a new MCP server in the encrypted vault
    Add(Box<McpAddArgs>),
    /// List configured MCP servers (secrets redacted)
    List(McpListArgs),
    /// Show details and auth status for a configured MCP server
    Get(McpNameArgs),
    /// Remove a configured MCP server, its credentials, and cached tools
    Remove(McpNameArgs),
    /// Enable a configured MCP server
    Enable(McpNameArgs),
    /// Disable a configured MCP server
    Disable(McpNameArgs),
    /// Run OAuth 2.1 browser PKCE login for a remote MCP server
    Login(McpLoginArgs),
    /// Delete stored OAuth credentials for an MCP server
    Logout(McpNameArgs),
    /// Check authentication status for one or all MCP servers
    AuthStatus(McpOptionalNameArgs),
    /// Sync tool, resource, and prompt catalogs from MCP servers
    Sync(SyncArgs),
    /// Test live connectivity to an MCP server
    Test(McpNameArgs),
    /// Import MCP servers from another agent configuration
    ImportFrom(McpImportFromArgs),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum TransportArg {
    Stdio,
    Http,
    Sse,
}

impl From<TransportArg> for McpTransportType {
    fn from(value: TransportArg) -> Self {
        match value {
            TransportArg::Stdio => McpTransportType::Stdio,
            TransportArg::Http => McpTransportType::Http,
            TransportArg::Sse => McpTransportType::Sse,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum, Default)]
pub enum AuthKindArg {
    #[default]
    None,
    Bearer,
    Oauth,
}

#[derive(Debug, Args)]
pub struct McpAddArgs {
    /// Unique server name
    pub name: String,
    /// Transport type (defaults to stdio if --command is set, or http if --url is set)
    #[arg(long, value_enum)]
    pub transport: Option<TransportArg>,
    /// Executable command for stdio transport
    #[arg(long)]
    pub command: Option<String>,
    /// Arguments for stdio command (repeatable or comma-separated)
    #[arg(long, value_delimiter = ',')]
    pub args: Vec<String>,
    /// Working directory for stdio command
    #[arg(long)]
    pub cwd: Option<String>,
    /// Environment variable KEY=VALUE for stdio process (repeatable)
    #[arg(long, value_name = "KEY=VALUE")]
    pub env: Vec<String>,
    /// Remote endpoint URL for http or sse transport
    #[arg(long)]
    pub url: Option<String>,
    /// Static HTTP header KEY:VALUE (repeatable)
    #[arg(long, value_name = "KEY:VALUE")]
    pub header: Vec<String>,
    /// Environment-backed HTTP header HEADER=ENV_VAR (repeatable)
    #[arg(long, value_name = "HEADER=ENV_VAR")]
    pub header_env: Vec<String>,
    /// Authentication strategy
    #[arg(long, value_enum, default_value_t = AuthKindArg::None)]
    pub auth: AuthKindArg,
    /// Static bearer token (for --auth bearer)
    #[arg(long)]
    pub token: Option<String>,
    /// Environment variable containing bearer token (for --auth bearer)
    #[arg(long)]
    pub token_env: Option<String>,
    /// Pre-registered OAuth client ID (for --auth oauth)
    #[arg(long)]
    pub client_id: Option<String>,
    /// Pre-registered OAuth client secret (for --auth oauth)
    #[arg(long)]
    pub client_secret: Option<String>,
    /// Comma-separated OAuth scopes
    #[arg(long, value_delimiter = ',')]
    pub scopes: Vec<String>,
    /// Preferred localhost callback port for OAuth loopback listener
    #[arg(long)]
    pub callback_port: Option<u16>,
    /// Human-readable server description indexed for tool discovery
    #[arg(long)]
    pub description: Option<String>,
    /// Comma-separated tags
    #[arg(long, value_delimiter = ',')]
    pub tags: Vec<String>,
    /// Default request timeout in milliseconds
    #[arg(long)]
    pub timeout: Option<u64>,
    /// Register the server in disabled state
    #[arg(long)]
    pub disabled: bool,
    /// Skip automatic catalog sync after adding the server
    #[arg(long)]
    pub no_sync: bool,
    /// Trailing command and arguments after `--` (e.g. `-- npx -y @org/mcp-server`)
    #[arg(last = true, value_name = "CMD_AND_ARGS")]
    pub trailing: Vec<String>,
}

#[derive(Debug, Args)]
pub struct McpListArgs {
    /// Filter servers by tag
    #[arg(long)]
    pub tag: Option<String>,
}

#[derive(Debug, Args)]
pub struct McpNameArgs {
    /// MCP server name
    pub name: String,
}

#[derive(Debug, Args)]
pub struct McpOptionalNameArgs {
    /// Optional MCP server name (lists all if omitted)
    pub name: Option<String>,
}

#[derive(Debug, Args)]
pub struct SyncArgs {
    /// Optional MCP server name (syncs all enabled servers if omitted)
    pub server: Option<String>,
}

#[derive(Debug, Args)]
pub struct McpLoginArgs {
    /// MCP server name
    pub name: String,
    /// Do not automatically open a web browser
    #[arg(long)]
    pub no_browser: bool,
    /// Preferred localhost callback port
    #[arg(long)]
    pub callback_port: Option<u16>,
    /// Comma-separated OAuth scopes
    #[arg(long, value_delimiter = ',')]
    pub scopes: Vec<String>,
    /// Timeout in seconds while waiting for the OAuth callback
    #[arg(long)]
    pub timeout: Option<u64>,
}

#[derive(Debug, Args)]
pub struct McpImportFromArgs {
    /// Source agent or file format (claude-desktop, claude-code, claude, codex, cursor, gemini, file)
    pub source: String,
    /// Explicit path to source configuration file
    #[arg(long)]
    pub path: Option<PathBuf>,
    /// Overwrite existing servers with the same name
    #[arg(long)]
    pub overwrite: bool,
}

fn parse_key_val_eq(raw: &str, flag: &str) -> AnycliResult<(String, String)> {
    let Some((k, v)) = raw.split_once('=') else {
        return Err(AnycliError::validation(format!(
            "Invalid {flag} value '{raw}'; expected KEY=VALUE."
        )));
    };
    let key = k.trim().to_string();
    if key.is_empty() {
        return Err(AnycliError::validation(format!(
            "Invalid {flag} value '{raw}'; key cannot be empty."
        )));
    }
    Ok((key, v.to_string()))
}

fn parse_header_colon(raw: &str) -> AnycliResult<(String, String)> {
    let Some((k, v)) = raw.split_once(':') else {
        return Err(AnycliError::validation(format!(
            "Invalid --header value '{raw}'; expected KEY:VALUE."
        )));
    };
    let key = k.trim().to_string();
    if key.is_empty() {
        return Err(AnycliError::validation(format!(
            "Invalid --header value '{raw}'; header name cannot be empty."
        )));
    }
    let val = v.trim_start().to_string();
    HeaderName::from_bytes(key.as_bytes())
        .map_err(|e| AnycliError::validation(format!("Invalid HTTP header name '{key}': {e}")))?;
    HeaderValue::from_str(&val).map_err(|e| {
        AnycliError::validation(format!("Invalid HTTP header value for '{key}': {e}"))
    })?;
    Ok((key, val))
}

fn clean_csv_list(items: Vec<String>) -> Option<Vec<String>> {
    let cleaned: Vec<String> = items
        .into_iter()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect();
    if cleaned.is_empty() {
        None
    } else {
        Some(cleaned)
    }
}

fn is_method_not_found(err: &AnycliError) -> bool {
    err.details
        .as_ref()
        .and_then(|d| d.get("jsonrpcCode"))
        .and_then(Value::as_i64)
        == Some(-32601)
}

pub async fn run_mcp(paths: &AnycliPaths, args: McpArgs) -> (String, AnycliResult<Value>) {
    match args.command {
        McpSubcommand::Add(a) => ("mcp add".to_string(), run_mcp_add(paths, *a).await),
        McpSubcommand::List(a) => ("mcp list".to_string(), run_mcp_list(paths, a)),
        McpSubcommand::Get(a) => ("mcp get".to_string(), run_mcp_get(paths, a)),
        McpSubcommand::Remove(a) => ("mcp remove".to_string(), run_mcp_remove(paths, a)),
        McpSubcommand::Enable(a) => ("mcp enable".to_string(), run_mcp_toggle(paths, a, true)),
        McpSubcommand::Disable(a) => ("mcp disable".to_string(), run_mcp_toggle(paths, a, false)),
        McpSubcommand::Login(a) => ("mcp login".to_string(), run_mcp_login(paths, a).await),
        McpSubcommand::Logout(a) => ("mcp logout".to_string(), run_mcp_logout(paths, a)),
        McpSubcommand::AuthStatus(a) => {
            ("mcp auth-status".to_string(), run_mcp_auth_status(paths, a))
        }
        McpSubcommand::Sync(a) => ("mcp sync".to_string(), run_sync(paths, a).await),
        McpSubcommand::Test(a) => ("mcp test".to_string(), run_mcp_test(paths, a).await),
        McpSubcommand::ImportFrom(a) => {
            ("mcp import-from".to_string(), run_mcp_import_from(paths, a))
        }
    }
}

async fn run_mcp_add(paths: &AnycliPaths, args: McpAddArgs) -> AnycliResult<Value> {
    let name = args.name.trim().to_string();
    if name.is_empty() || name.contains('/') || name.contains('\\') {
        return Err(AnycliError::validation(format!(
            "Invalid server name '{}': must be non-empty and cannot contain '/' or '\\'.",
            args.name
        )));
    }

    let mut command = args
        .command
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned);
    let mut cmd_args = args.args;

    if !args.trailing.is_empty() {
        if command.is_none() {
            command = Some(args.trailing[0].clone());
            cmd_args.extend(args.trailing[1..].iter().cloned());
        } else {
            cmd_args.extend(args.trailing);
        }
    }

    let url = args
        .url
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned);

    let has_command = command.is_some();
    let has_url = url.is_some();

    let transport: McpTransportType = match args.transport {
        Some(t) => t.into(),
        None => {
            if has_command && !has_url {
                McpTransportType::Stdio
            } else if has_url && !has_command {
                McpTransportType::Http
            } else if has_command && has_url {
                return Err(AnycliError::validation(
                    "Specify --transport explicitly when providing both --command and --url.",
                ));
            } else {
                return Err(AnycliError::validation(
                    "Specify --command (or trailing -- <cmd>) for stdio, or --url for http/sse.",
                ));
            }
        }
    };

    match transport {
        McpTransportType::Stdio => {
            if command.is_none() {
                return Err(AnycliError::validation(
                    "Stdio transport requires --command or trailing `-- <cmd> [args...]`.",
                ));
            }
            if url.is_some() {
                return Err(AnycliError::validation(
                    "--url cannot be used with stdio transport.",
                ));
            }
        }
        McpTransportType::Http | McpTransportType::Sse => {
            let Some(ref raw_url) = url else {
                return Err(AnycliError::validation(
                    "HTTP/SSE transport requires --url.",
                ));
            };
            validate_http_url(raw_url, "MCP server")?;
            if command.is_some() {
                return Err(AnycliError::validation(
                    "--command cannot be used with http/sse transport.",
                ));
            }
        }
    }

    let mut env_map = BTreeMap::new();
    for item in args.env {
        let (k, v) = parse_key_val_eq(&item, "--env")?;
        env_map.insert(k, v);
    }

    let mut headers_map = BTreeMap::new();
    for item in args.header {
        let (k, v) = parse_header_colon(&item)?;
        headers_map.insert(k, v);
    }

    let mut header_env_map = BTreeMap::new();
    for item in args.header_env {
        let (k, v) = parse_key_val_eq(&item, "--header-env")?;
        let env_var = v.trim().to_string();
        if env_var.is_empty() {
            return Err(AnycliError::validation(format!(
                "Invalid --header-env value '{item}'; environment variable name cannot be empty."
            )));
        }
        HeaderName::from_bytes(k.as_bytes())
            .map_err(|e| AnycliError::validation(format!("Invalid HTTP header name '{k}': {e}")))?;
        header_env_map.insert(k, env_var);
    }

    let scopes = clean_csv_list(args.scopes);
    let tags = clean_csv_list(args.tags);

    let auth = match args.auth {
        AuthKindArg::None => {
            if args.token.is_some()
                || args.token_env.is_some()
                || args.client_id.is_some()
                || args.client_secret.is_some()
                || scopes.is_some()
                || args.callback_port.is_some()
            {
                return Err(AnycliError::validation(
                    "Authentication options (--token, --token-env, --client-id, --scopes, etc.) require --auth bearer or --auth oauth.",
                ));
            }
            McpAuthConfig::None
        }
        AuthKindArg::Bearer => {
            let token = args
                .token
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(ToOwned::to_owned);
            let token_env = args
                .token_env
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(ToOwned::to_owned);
            if token.is_none() && token_env.is_none() {
                return Err(AnycliError::validation(
                    "--auth bearer requires either --token or --token-env.",
                ));
            }
            McpAuthConfig::Bearer { token, token_env }
        }
        AuthKindArg::Oauth => McpAuthConfig::Oauth {
            client_id: args
                .client_id
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(ToOwned::to_owned),
            client_secret: args
                .client_secret
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(ToOwned::to_owned),
            scopes,
            callback_port: args.callback_port,
        },
    };

    let now = Utc::now().to_rfc3339();
    let config = McpServerConfig {
        name,
        transport,
        enabled: !args.disabled,
        description: args
            .description
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToOwned::to_owned),
        tags,
        command,
        args: if cmd_args.is_empty() {
            None
        } else {
            Some(cmd_args)
        },
        env: if env_map.is_empty() {
            None
        } else {
            Some(env_map)
        },
        cwd: args
            .cwd
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToOwned::to_owned),
        url,
        headers: if headers_map.is_empty() {
            None
        } else {
            Some(headers_map)
        },
        header_env: if header_env_map.is_empty() {
            None
        } else {
            Some(header_env_map)
        },
        auth,
        timeout_ms: args.timeout,
        created_at: String::new(),
        updated_at: now,
    };

    let store = ServerStore::new(paths)?;
    let saved = store.upsert(config)?;
    let redacted = redact_server(&saved);

    if args.disabled || args.no_sync {
        return Ok(json!({
            "server": redacted,
            "syncStatus": "skipped",
        }));
    }

    let creds = CredentialStore::new(paths)?;
    let catalog = ToolCatalog::new(paths);
    match catalog.sync_server(&creds, &saved, None).await {
        Ok(snapshot) => Ok(json!({
            "server": redacted,
            "syncStatus": "synced",
            "toolCount": snapshot.tools.len(),
            "resourceCount": snapshot.resources.len(),
            "promptCount": snapshot.prompts.len(),
        })),
        Err(err) => {
            let sync_status = if err.code == ErrorCode::AuthRequired {
                "auth_required"
            } else {
                "error"
            };
            Ok(json!({
                "server": redacted,
                "syncStatus": sync_status,
                "syncError": {
                    "code": err.code,
                    "message": err.message,
                    "hint": err.hint,
                }
            }))
        }
    }
}

fn run_mcp_list(paths: &AnycliPaths, args: McpListArgs) -> AnycliResult<Value> {
    let store = ServerStore::new(paths)?;
    let mut servers = store.list()?;
    if let Some(tag_filter) = args.tag.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        servers.retain(|srv| {
            srv.tags
                .as_ref()
                .is_some_and(|tags| tags.iter().any(|t| t.eq_ignore_ascii_case(tag_filter)))
        });
    }
    let redacted: Vec<_> = servers.iter().map(redact_server).collect();
    Ok(serde_json::to_value(redacted)?)
}

fn run_mcp_get(paths: &AnycliPaths, args: McpNameArgs) -> AnycliResult<Value> {
    let store = ServerStore::new(paths)?;
    let server = store.require(&args.name)?;
    let creds = CredentialStore::new(paths)?;
    let auth_status = creds.get_auth_status(&server);
    let catalog = ToolCatalog::new(paths).load()?;
    let cached_snapshot = catalog.servers.get(&server.name);
    let tool_count = cached_snapshot.map(|s| s.tools.len()).unwrap_or(0);
    let resource_count = cached_snapshot.map(|s| s.resources.len()).unwrap_or(0);
    let prompt_count = cached_snapshot.map(|s| s.prompts.len()).unwrap_or(0);

    Ok(json!({
        "server": redact_server(&server),
        "authStatus": auth_status,
        "cachedToolCount": tool_count,
        "cachedResourceCount": resource_count,
        "cachedPromptCount": prompt_count,
    }))
}

fn run_mcp_remove(paths: &AnycliPaths, args: McpNameArgs) -> AnycliResult<Value> {
    let store = ServerStore::new(paths)?;
    let removed = store.remove(&args.name)?;
    if !removed {
        return Err(AnycliError::not_found(format!(
            "MCP server '{}' is not registered.",
            args.name
        ))
        .with_hint("Run: anycli mcp list"));
    }

    let creds = CredentialStore::new(paths)?;
    let credentials_removed = creds.delete(&args.name)?;

    let catalog = ToolCatalog::new(paths);
    let mut index = catalog.load()?;
    let catalog_removed = index.servers.remove(&args.name).is_some();
    if catalog_removed {
        index.updated_at = Utc::now().to_rfc3339();
        catalog.save(&index)?;
    }

    Ok(json!({
        "name": args.name,
        "removed": true,
        "credentialsRemoved": credentials_removed,
        "catalogRemoved": catalog_removed,
    }))
}

fn run_mcp_toggle(paths: &AnycliPaths, args: McpNameArgs, enabled: bool) -> AnycliResult<Value> {
    let store = ServerStore::new(paths)?;
    let updated = store.set_enabled(&args.name, enabled)?;
    Ok(serde_json::to_value(redact_server(&updated))?)
}

async fn run_mcp_login(paths: &AnycliPaths, args: McpLoginArgs) -> AnycliResult<Value> {
    let store = ServerStore::new(paths)?;
    let mut server = store.require(&args.name)?;
    let creds = CredentialStore::new(paths)?;

    let server_name_for_cb = server.name.clone();
    let scopes_arg = clean_csv_list(args.scopes);
    let opts = OAuthLoginOptions {
        no_browser: args.no_browser,
        timeout_ms: args.timeout.map(|s| s.saturating_mul(1000)),
        scopes: scopes_arg.clone(),
        callback_port: args.callback_port,
        on_auth_url: Some(Box::new(move |url| {
            eprintln!("Authorize '{server_name_for_cb}' in your browser:\n{url}");
        })),
    };

    let login_res = login_oauth_server(paths, &creds, &server, opts).await?;

    if matches!(server.auth, McpAuthConfig::None) {
        server.auth = McpAuthConfig::Oauth {
            client_id: None,
            client_secret: None,
            scopes: scopes_arg,
            callback_port: args.callback_port,
        };
        server.updated_at = Utc::now().to_rfc3339();
        server = store.upsert(server)?;
    }

    let mut sync_info = json!(null);
    if server.enabled {
        let catalog = ToolCatalog::new(paths);
        match catalog.sync_server(&creds, &server, None).await {
            Ok(snapshot) => {
                sync_info = json!({
                    "ok": true,
                    "toolCount": snapshot.tools.len(),
                    "resourceCount": snapshot.resources.len(),
                    "promptCount": snapshot.prompts.len(),
                });
            }
            Err(err) => {
                sync_info = json!({
                    "ok": false,
                    "error": err.message,
                });
            }
        }
    }

    Ok(json!({
        "authenticated": login_res.authenticated,
        "server": login_res.server,
        "authorizationUrl": login_res.authorization_url,
        "scopes": login_res.scopes,
        "sync": sync_info,
    }))
}

fn run_mcp_logout(paths: &AnycliPaths, args: McpNameArgs) -> AnycliResult<Value> {
    let store = ServerStore::new(paths)?;
    let creds = CredentialStore::new(paths)?;
    let server_exists = store.get(&args.name)?.is_some();
    let deleted = creds.delete(&args.name)?;
    if !server_exists && !deleted {
        return Err(AnycliError::not_found(format!(
            "MCP server '{}' is not registered.",
            args.name
        ))
        .with_hint("Run: anycli mcp list"));
    }

    Ok(json!({
        "server": args.name,
        "loggedOut": deleted,
    }))
}

fn run_mcp_auth_status(paths: &AnycliPaths, args: McpOptionalNameArgs) -> AnycliResult<Value> {
    let store = ServerStore::new(paths)?;
    let creds = CredentialStore::new(paths)?;

    if let Some(name) = args.name {
        let server = store.require(&name)?;
        let status = creds.get_auth_status(&server);
        Ok(serde_json::to_value(status)?)
    } else {
        let servers = store.list()?;
        let statuses: Vec<_> = servers.iter().map(|s| creds.get_auth_status(s)).collect();
        Ok(serde_json::to_value(statuses)?)
    }
}

pub async fn run_sync(paths: &AnycliPaths, args: SyncArgs) -> AnycliResult<Value> {
    let store = ServerStore::new(paths)?;
    let creds = CredentialStore::new(paths)?;
    let catalog = ToolCatalog::new(paths);

    if let Some(server_name) = args.server {
        let server = store.require(&server_name)?;
        let snapshot = catalog.sync_server(&creds, &server, None).await?;
        let report = CatalogSyncReport {
            updated_at: snapshot.synced_at.clone(),
            synced: 1,
            failed: 0,
            outcomes: vec![ServerSyncOutcome {
                server: server.name,
                ok: true,
                tool_count: snapshot.tools.len(),
                resource_count: snapshot.resources.len(),
                prompt_count: snapshot.prompts.len(),
                error: None,
            }],
        };
        Ok(serde_json::to_value(report)?)
    } else {
        let servers = store.list()?;
        let report = catalog.sync_all(&creds, &servers, None).await?;
        Ok(serde_json::to_value(report)?)
    }
}

async fn run_mcp_test(paths: &AnycliPaths, args: McpNameArgs) -> AnycliResult<Value> {
    let store = ServerStore::new(paths)?;
    let server = store.require(&args.name)?;
    let creds = CredentialStore::new(paths)?;

    let client = McpClient::connect(paths, &creds, &server, None).await?;
    let server_info = client.server_info().cloned();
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
    let _ = client.close().await;

    let tools = tools_res?;
    let resources = resources_res?;
    let prompts = prompts_res?;

    Ok(json!({
        "server": server.name,
        "transport": server.transport,
        "connected": true,
        "serverInfo": server_info,
        "toolCount": tools.len(),
        "resourceCount": resources.len(),
        "promptCount": prompts.len(),
    }))
}

fn run_mcp_import_from(paths: &AnycliPaths, args: McpImportFromArgs) -> AnycliResult<Value> {
    let parsed_servers = import_mcp_servers_from_source(&args.source, args.path.as_deref())?;
    let store = ServerStore::new(paths)?;

    let mut imported = Vec::new();
    let mut overwritten = Vec::new();
    let mut skipped = Vec::new();

    for srv in parsed_servers {
        let name = srv.name.clone();
        let exists = store.get(&name)?.is_some();
        if exists && !args.overwrite {
            skipped.push(name);
            continue;
        }
        store.upsert(srv)?;
        if exists {
            overwritten.push(name);
        } else {
            imported.push(name);
        }
    }

    Ok(json!({
        "source": args.source,
        "imported": imported,
        "overwritten": overwritten,
        "skipped": skipped,
    }))
}
