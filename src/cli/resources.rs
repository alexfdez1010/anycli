use clap::{Args, Subcommand};
use serde_json::{json, Value};

use crate::core::errors::{AnycliError, AnycliResult};
use crate::core::paths::AnycliPaths;
use crate::mcp::catalog::ToolCatalog;
use crate::mcp::client::McpClient;
use crate::mcp::store::{CredentialStore, ServerStore};

#[derive(Debug, Args)]
pub struct ResourcesArgs {
    #[command(subcommand)]
    pub command: ResourcesSubcommand,
}

#[derive(Debug, Subcommand)]
pub enum ResourcesSubcommand {
    /// List cached (or live) MCP resources
    List(ResourceOrPromptListArgs),
    /// Read a live MCP resource by URI
    Read(ResourceReadArgs),
}

#[derive(Debug, Args)]
pub struct PromptsArgs {
    #[command(subcommand)]
    pub command: PromptsSubcommand,
}

#[derive(Debug, Subcommand)]
pub enum PromptsSubcommand {
    /// List cached (or live) MCP prompts
    List(ResourceOrPromptListArgs),
    /// Fetch a live MCP prompt with optional JSON arguments
    Get(PromptGetArgs),
}

#[derive(Debug, Args)]
pub struct ResourceOrPromptListArgs {
    /// Optional server name (positional)
    pub server_pos: Option<String>,
    /// Optional server name (flag)
    #[arg(long = "server")]
    pub server_flag: Option<String>,
    /// Query live MCP server(s) instead of reading the cached catalog
    #[arg(long)]
    pub live: bool,
}

#[derive(Debug, Args)]
pub struct ResourceReadArgs {
    /// MCP server name
    pub server: String,
    /// Resource URI
    pub uri: String,
}

#[derive(Debug, Args)]
pub struct PromptGetArgs {
    /// MCP server name
    pub server: String,
    /// Prompt name
    pub name: String,
    /// Optional JSON object string of prompt arguments
    #[arg(long)]
    pub args: Option<String>,
}

fn is_method_not_found(err: &AnycliError) -> bool {
    err.details
        .as_ref()
        .and_then(|d| d.get("jsonrpcCode"))
        .and_then(Value::as_i64)
        == Some(-32601)
}

pub async fn run_resources(
    paths: &AnycliPaths,
    args: ResourcesArgs,
) -> (String, AnycliResult<Value>) {
    match args.command {
        ResourcesSubcommand::List(a) => (
            "resources list".to_string(),
            run_resources_list(paths, a).await,
        ),
        ResourcesSubcommand::Read(a) => (
            "resources read".to_string(),
            run_resources_read(paths, a).await,
        ),
    }
}

pub async fn run_prompts(paths: &AnycliPaths, args: PromptsArgs) -> (String, AnycliResult<Value>) {
    match args.command {
        PromptsSubcommand::List(a) => {
            ("prompts list".to_string(), run_prompts_list(paths, a).await)
        }
        PromptsSubcommand::Get(a) => ("prompts get".to_string(), run_prompts_get(paths, a).await),
    }
}

async fn run_resources_list(
    paths: &AnycliPaths,
    args: ResourceOrPromptListArgs,
) -> AnycliResult<Value> {
    let server_filter = args.server_flag.or(args.server_pos);

    if args.live {
        let store = ServerStore::new(paths)?;
        let creds = CredentialStore::new(paths)?;
        let targets = if let Some(ref name) = server_filter {
            vec![store.require(name)?]
        } else {
            store.list()?.into_iter().filter(|s| s.enabled).collect()
        };

        let mut resources = Vec::new();
        for srv in targets {
            let client = McpClient::connect(paths, &creds, &srv, None).await?;
            let res = match client.list_resources().await {
                Ok(list) => Ok(list),
                Err(ref e) if is_method_not_found(e) => Ok(Vec::new()),
                Err(e) => Err(e),
            };
            let _ = client.close().await;
            for item in res? {
                resources.push(json!({
                    "server": srv.name,
                    "uri": item.uri,
                    "name": item.name,
                    "description": item.description,
                    "mimeType": item.mime_type,
                }));
            }
        }

        return Ok(json!({
            "server": server_filter,
            "live": true,
            "count": resources.len(),
            "resources": resources,
        }));
    }

    let catalog = ToolCatalog::new(paths).load()?;
    if let Some(ref filter) = server_filter {
        if !catalog.servers.contains_key(filter) && ServerStore::new(paths)?.get(filter)?.is_none()
        {
            return Err(AnycliError::not_found(format!(
                "MCP server '{filter}' is not registered."
            ))
            .with_hint("Run: anycli mcp list"));
        }
    }

    let mut resources = Vec::new();
    for (srv_name, snapshot) in catalog.servers {
        if let Some(ref filter) = server_filter {
            if &srv_name != filter {
                continue;
            }
        }
        for item in snapshot.resources {
            resources.push(json!({
                "server": srv_name,
                "uri": item.uri,
                "name": item.name,
                "description": item.description,
                "mimeType": item.mime_type,
            }));
        }
    }

    Ok(json!({
        "server": server_filter,
        "live": false,
        "count": resources.len(),
        "resources": resources,
    }))
}

async fn run_resources_read(paths: &AnycliPaths, args: ResourceReadArgs) -> AnycliResult<Value> {
    let store = ServerStore::new(paths)?;
    let server = store.require(&args.server)?;
    if !server.enabled {
        return Err(
            AnycliError::validation(format!("MCP server '{}' is disabled.", args.server))
                .with_hint(format!("Run: anycli mcp enable {}", args.server)),
        );
    }

    let creds = CredentialStore::new(paths)?;
    let client = McpClient::connect(paths, &creds, &server, None).await?;
    let res = client.read_resource(&args.uri).await;
    let _ = client.close().await;
    res
}

async fn run_prompts_list(
    paths: &AnycliPaths,
    args: ResourceOrPromptListArgs,
) -> AnycliResult<Value> {
    let server_filter = args.server_flag.or(args.server_pos);

    if args.live {
        let store = ServerStore::new(paths)?;
        let creds = CredentialStore::new(paths)?;
        let targets = if let Some(ref name) = server_filter {
            vec![store.require(name)?]
        } else {
            store.list()?.into_iter().filter(|s| s.enabled).collect()
        };

        let mut prompts = Vec::new();
        for srv in targets {
            let client = McpClient::connect(paths, &creds, &srv, None).await?;
            let res = match client.list_prompts().await {
                Ok(list) => Ok(list),
                Err(ref e) if is_method_not_found(e) => Ok(Vec::new()),
                Err(e) => Err(e),
            };
            let _ = client.close().await;
            for item in res? {
                prompts.push(json!({
                    "server": srv.name,
                    "name": item.name,
                    "description": item.description,
                    "arguments": item.arguments,
                }));
            }
        }

        return Ok(json!({
            "server": server_filter,
            "live": true,
            "count": prompts.len(),
            "prompts": prompts,
        }));
    }

    let catalog = ToolCatalog::new(paths).load()?;
    if let Some(ref filter) = server_filter {
        if !catalog.servers.contains_key(filter) && ServerStore::new(paths)?.get(filter)?.is_none()
        {
            return Err(AnycliError::not_found(format!(
                "MCP server '{filter}' is not registered."
            ))
            .with_hint("Run: anycli mcp list"));
        }
    }

    let mut prompts = Vec::new();
    for (srv_name, snapshot) in catalog.servers {
        if let Some(ref filter) = server_filter {
            if &srv_name != filter {
                continue;
            }
        }
        for item in snapshot.prompts {
            prompts.push(json!({
                "server": srv_name,
                "name": item.name,
                "description": item.description,
                "arguments": item.arguments,
            }));
        }
    }

    Ok(json!({
        "server": server_filter,
        "live": false,
        "count": prompts.len(),
        "prompts": prompts,
    }))
}

async fn run_prompts_get(paths: &AnycliPaths, args: PromptGetArgs) -> AnycliResult<Value> {
    let parsed_args = match args.args {
        Some(raw) => {
            let val: Value = serde_json::from_str(raw.trim())
                .map_err(|e| AnycliError::validation(format!("Invalid JSON in --args: {e}")))?;
            if !val.is_object() {
                return Err(AnycliError::validation("Expected a JSON object in --args."));
            }
            Some(val)
        }
        None => None,
    };

    let store = ServerStore::new(paths)?;
    let server = store.require(&args.server)?;
    if !server.enabled {
        return Err(
            AnycliError::validation(format!("MCP server '{}' is disabled.", args.server))
                .with_hint(format!("Run: anycli mcp enable {}", args.server)),
        );
    }

    let creds = CredentialStore::new(paths)?;
    let client = McpClient::connect(paths, &creds, &server, None).await?;
    let res = client.get_prompt(&args.name, parsed_args).await;
    let _ = client.close().await;
    res
}
