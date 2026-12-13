use std::fs;
use std::io::Read;
use std::path::PathBuf;

use clap::{Args, Subcommand, ValueEnum};
use serde::Serialize;
use serde_json::{json, Map, Value};

use crate::core::config::ConfigStore;
use crate::core::errors::{AnycliError, AnycliResult};
use crate::core::paths::AnycliPaths;
use crate::mcp::catalog::{CatalogToolEntry, ToolCatalog};
use crate::mcp::client::McpClient;
use crate::mcp::search::search_tools;
use crate::mcp::store::{CredentialStore, ServerStore};
use crate::skills::manager::SkillsManager;

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum, Default)]
pub enum FindTypeArg {
    #[default]
    All,
    Tools,
    Skills,
}

#[derive(Debug, Args)]
pub struct FindArgs {
    /// Search query (keywords or intent)
    pub query: String,
    /// Maximum number of results to return per category and in combined hits
    #[arg(long, default_value_t = 10)]
    pub limit: usize,
    /// Restrict search to MCP tools from a single server
    #[arg(long)]
    pub server: Option<String>,
    /// Filter result types to search
    #[arg(long = "type", value_enum, default_value_t = FindTypeArg::All)]
    pub kind: FindTypeArg,
}

#[derive(Debug, Args)]
pub struct SearchArgs {
    /// Search query
    pub query: String,
    /// Restrict search to a single MCP server
    #[arg(long)]
    pub server: Option<String>,
    /// Maximum number of results to return
    #[arg(long, default_value_t = 10)]
    pub limit: usize,
}

#[derive(Debug, Args)]
pub struct ToolsArgs {
    #[command(subcommand)]
    pub command: ToolsSubcommand,
}

#[derive(Debug, Subcommand)]
pub enum ToolsSubcommand {
    /// List cached MCP tools
    List(ToolsListArgs),
    /// Search cached MCP tools
    Search(SearchArgs),
    /// Show the full cached schema for an MCP tool (`<server>/<tool>` or `<server> <tool>`)
    Schema(ToolTargetArgs),
}

#[derive(Debug, Args)]
pub struct ToolsListArgs {
    /// Optional server name (positional)
    pub server_pos: Option<String>,
    /// Optional server name (flag)
    #[arg(long = "server")]
    pub server_flag: Option<String>,
}

#[derive(Debug, Args)]
pub struct ToolTargetArgs {
    /// Tool reference `<server>/<tool>` or server name `<server>`
    pub target: String,
    /// Tool name when `<server>` is passed as the first positional argument
    pub tool: Option<String>,
}

#[derive(Debug, Args)]
pub struct CallArgs {
    /// Tool reference `<server>/<tool>` or server name `<server>`
    pub target: String,
    /// Tool name when `<server>` is passed as the first positional argument
    pub tool: Option<String>,
    /// JSON object string containing tool arguments (also accepts `--json <JSON_OBJECT>`)
    #[arg(long)]
    pub args: Option<String>,
    /// Path to a JSON file containing tool arguments
    #[arg(long)]
    pub args_file: Option<PathBuf>,
    /// Set individual key=value arguments (attempts JSON parse, falls back to string)
    #[arg(long = "arg", value_name = "KEY=VAL")]
    pub arg_pairs: Vec<String>,
    /// Read JSON arguments object from standard input
    #[arg(long)]
    pub stdin: bool,
    /// Request timeout override in milliseconds
    #[arg(long)]
    pub timeout: Option<u64>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
enum UnifiedFindHit {
    Tool {
        #[serde(rename = "ref")]
        tool_ref: String,
        server: String,
        tool: String,
        description: String,
        #[serde(rename = "requiredParams")]
        required_params: Vec<String>,
        score: f64,
    },
    Skill {
        name: String,
        description: String,
        tags: Vec<String>,
        #[serde(rename = "skillDir")]
        skill_dir: String,
        resources: Vec<String>,
        #[serde(rename = "matchedFields")]
        matched_fields: Vec<String>,
        score: f64,
    },
}

impl UnifiedFindHit {
    fn score(&self) -> f64 {
        match self {
            Self::Tool { score, .. } | Self::Skill { score, .. } => *score,
        }
    }
}

#[derive(Debug, Serialize)]
struct ToolSchemaView {
    #[serde(rename = "ref")]
    tool_ref: String,
    server: String,
    name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    description: Option<String>,
    #[serde(rename = "inputSchema")]
    input_schema: Value,
    #[serde(skip_serializing_if = "Option::is_none")]
    annotations: Option<Value>,
}

impl From<CatalogToolEntry> for ToolSchemaView {
    fn from(entry: CatalogToolEntry) -> Self {
        Self {
            tool_ref: entry.tool_ref,
            server: entry.server,
            name: entry.tool.name,
            description: entry.tool.description,
            input_schema: entry.tool.input_schema,
            annotations: entry.tool.annotations,
        }
    }
}

pub fn resolve_target_and_tool(target: &str, tool: Option<&str>) -> AnycliResult<(String, String)> {
    if let Some(tool_arg) = tool {
        let server = target.trim();
        let tool_name = tool_arg.trim();
        if server.is_empty() || server.contains('/') || tool_name.is_empty() {
            return Err(AnycliError::validation(format!(
                "Invalid tool target '{target} {tool_arg}'; expected '<server>/<tool>' or '<server> <tool>'."
            )));
        }
        Ok((server.to_string(), tool_name.to_string()))
    } else {
        ToolCatalog::parse_tool_ref(target)
    }
}

pub fn run_find(paths: &AnycliPaths, args: FindArgs) -> AnycliResult<Value> {
    if args.query.trim().is_empty() {
        return Err(AnycliError::validation("Search query cannot be empty"));
    }

    let search_tools_enabled = matches!(args.kind, FindTypeArg::All | FindTypeArg::Tools);
    let search_skills_enabled =
        matches!(args.kind, FindTypeArg::All | FindTypeArg::Skills) && args.server.is_none();

    let tool_hits = if search_tools_enabled {
        let catalog = ToolCatalog::new(paths).load()?;
        search_tools(&catalog, &args.query, args.server.as_deref(), args.limit)
    } else {
        Vec::new()
    };

    let skill_hits = if search_skills_enabled {
        let manager = SkillsManager::new(paths.clone(), ConfigStore::new(paths.clone()));
        manager.search(&args.query, None, None, None, args.limit)?
    } else {
        Vec::new()
    };

    let mut combined: Vec<UnifiedFindHit> = Vec::with_capacity(tool_hits.len() + skill_hits.len());

    for t in &tool_hits {
        combined.push(UnifiedFindHit::Tool {
            tool_ref: t.tool_ref.clone(),
            server: t.server.clone(),
            tool: t.tool.clone(),
            description: t.description.clone(),
            required_params: t.required_params.clone(),
            score: t.score,
        });
    }

    for s in &skill_hits {
        combined.push(UnifiedFindHit::Skill {
            name: s.name.clone(),
            description: s.description.clone(),
            tags: s.tags.clone(),
            skill_dir: s.skill_dir.clone(),
            resources: s.resources.clone(),
            matched_fields: s.matched_fields.clone(),
            score: s.score,
        });
    }

    combined.sort_by(|a, b| b.score().total_cmp(&a.score()));
    combined.truncate(args.limit);

    Ok(json!({
        "query": args.query,
        "tools": tool_hits,
        "skills": skill_hits,
        "hits": combined,
    }))
}

pub fn run_search(paths: &AnycliPaths, args: SearchArgs) -> AnycliResult<Value> {
    if args.query.trim().is_empty() {
        return Err(AnycliError::validation("Search query cannot be empty"));
    }
    let catalog = ToolCatalog::new(paths).load()?;
    let hits = search_tools(&catalog, &args.query, args.server.as_deref(), args.limit);
    Ok(json!({
        "query": args.query,
        "server": args.server,
        "count": hits.len(),
        "hits": hits,
    }))
}

pub fn run_tools(paths: &AnycliPaths, args: ToolsArgs) -> (String, AnycliResult<Value>) {
    match args.command {
        ToolsSubcommand::List(a) => ("tools list".to_string(), run_tools_list(paths, a)),
        ToolsSubcommand::Search(a) => ("tools search".to_string(), run_search(paths, a)),
        ToolsSubcommand::Schema(a) => ("tools schema".to_string(), run_tools_schema(paths, a)),
    }
}

fn run_tools_list(paths: &AnycliPaths, args: ToolsListArgs) -> AnycliResult<Value> {
    let server = args.server_flag.or(args.server_pos);
    let catalog = ToolCatalog::new(paths);
    let tools = catalog.list_tools(server.as_deref())?;
    Ok(json!({
        "server": server,
        "count": tools.len(),
        "tools": tools,
    }))
}

fn run_tools_schema(paths: &AnycliPaths, args: ToolTargetArgs) -> AnycliResult<Value> {
    let (server, tool) = resolve_target_and_tool(&args.target, args.tool.as_deref())?;
    let tool_ref = format!("{server}/{tool}");
    let entry = ToolCatalog::new(paths).require_tool(&tool_ref)?;
    let view = ToolSchemaView::from(entry);
    Ok(serde_json::to_value(view)?)
}

fn parse_json_object_str(raw: &str, source_label: &str) -> AnycliResult<Map<String, Value>> {
    let parsed: Value = serde_json::from_str(raw.trim())
        .map_err(|e| AnycliError::validation(format!("Invalid JSON in {source_label}: {e}")))?;
    match parsed {
        Value::Object(map) => Ok(map),
        _ => Err(AnycliError::validation(format!(
            "Expected a JSON object in {source_label}."
        ))),
    }
}

fn parse_call_arguments(args: &CallArgs) -> AnycliResult<Value> {
    let base_sources = usize::from(args.args.is_some())
        + usize::from(args.args_file.is_some())
        + usize::from(args.stdin);
    if base_sources > 1 {
        return Err(AnycliError::validation(
            "Specify at most one of --args, --args-file, or --stdin.",
        ));
    }

    let mut map = if let Some(raw_json) = &args.args {
        parse_json_object_str(raw_json, "--args")?
    } else if let Some(path) = &args.args_file {
        let raw = fs::read_to_string(path).map_err(|e| {
            AnycliError::io(format!(
                "Failed to read arguments file {}: {e}",
                path.display()
            ))
        })?;
        parse_json_object_str(&raw, "--args-file")?
    } else if args.stdin {
        let mut raw = String::new();
        std::io::stdin()
            .read_to_string(&mut raw)
            .map_err(|e| AnycliError::io(format!("Failed to read arguments from stdin: {e}")))?;
        if raw.trim().is_empty() {
            return Err(AnycliError::validation(
                "Standard input was empty; expected a JSON object.",
            ));
        }
        parse_json_object_str(&raw, "--stdin")?
    } else {
        Map::new()
    };

    for pair in &args.arg_pairs {
        let Some((raw_key, raw_val)) = pair.split_once('=') else {
            return Err(AnycliError::validation(format!(
                "Invalid --arg '{pair}'; expected KEY=VALUE."
            )));
        };
        let key = raw_key.trim();
        if key.is_empty() {
            return Err(AnycliError::validation(format!(
                "Invalid --arg '{pair}'; key cannot be empty."
            )));
        }
        let val = serde_json::from_str::<Value>(raw_val.trim())
            .unwrap_or_else(|_| Value::String(raw_val.to_string()));
        map.insert(key.to_string(), val);
    }

    Ok(Value::Object(map))
}

pub async fn run_call(paths: &AnycliPaths, args: CallArgs) -> AnycliResult<Value> {
    let (server_name, tool_name) = resolve_target_and_tool(&args.target, args.tool.as_deref())?;
    let call_args = parse_call_arguments(&args)?;

    let store = ServerStore::new(paths)?;
    let server = store.require(&server_name)?;
    if !server.enabled {
        return Err(
            AnycliError::validation(format!("MCP server '{server_name}' is disabled."))
                .with_hint(format!("Run: anycli mcp enable {server_name}")),
        );
    }

    let creds = CredentialStore::new(paths)?;
    let client = McpClient::connect(paths, &creds, &server, args.timeout).await?;
    let call_res = client.call_tool(&tool_name, call_args).await;
    let _ = client.close().await;

    match call_res {
        Ok(val) => Ok(val),
        Err(err) => {
            let lower = err.message.to_ascii_lowercase();
            let jsonrpc_code = err
                .details
                .as_ref()
                .and_then(|d| d.get("jsonrpcCode"))
                .and_then(Value::as_i64);
            if jsonrpc_code == Some(-32601)
                || lower.contains("unknown tool")
                || lower.contains("tool not found")
            {
                Err(AnycliError::not_found(format!(
                    "Tool '{server_name}/{tool_name}' not found: {}",
                    err.message
                ))
                .with_hint("Run: anycli sync && anycli find <query>"))
            } else {
                Err(err)
            }
        }
    }
}
