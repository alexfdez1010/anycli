pub mod bundle;
pub mod init;
pub mod mcp;
pub mod resources;
pub mod skills;
pub mod tools;

use std::ffi::OsString;
use std::path::PathBuf;

use clap::{Parser, Subcommand};
use serde_json::Value;

use crate::core::errors::AnycliResult;
use crate::core::paths::AnycliPaths;

#[derive(Debug, Parser)]
#[command(
    name = "anycli",
    version,
    about = "Agent-first local MCP hub, OAuth 2.1 credential vault, and global skills search CLI"
)]
pub struct Cli {
    /// Override anycli home directory (default: $ANYCLI_HOME or ~/.anycli)
    #[arg(long, global = true, value_name = "DIR")]
    pub home: Option<PathBuf>,

    /// Pretty-printed JSON output (default)
    #[arg(long, global = true)]
    pub json: bool,

    /// Single-line compact JSON output
    #[arg(long, global = true)]
    pub compact: bool,

    /// Human-readable plain text output
    #[arg(long, global = true)]
    pub text: bool,

    #[command(subcommand)]
    pub command: Commands,
}

#[derive(Debug, Subcommand)]
pub enum Commands {
    /// Initialize anycli home directory, master key, config, and encrypted vaults
    Init(init::InitArgs),
    /// Show non-mutating overview of vault, MCP catalog, and skills status
    Status(init::StatusArgs),
    /// Run diagnostic checks on master key, vaults, caches, and global skill targets
    Doctor(init::DoctorArgs),
    /// Manage configured MCP servers and OAuth 2.1 credentials
    Mcp(Box<mcp::McpArgs>),
    /// Sync cached tools, resources, and prompts from enabled MCP servers
    Sync(mcp::SyncArgs),
    /// Unified ranked search across cached MCP tools and Agent Skills
    Find(tools::FindArgs),
    /// Search cached MCP tools
    Search(tools::SearchArgs),
    /// Inspect cached MCP tools and schemas
    Tools(tools::ToolsArgs),
    /// Invoke an MCP tool (`<server>/<tool>` or `<server> <tool>`)
    Call(tools::CallArgs),
    /// List and read MCP resources
    Resources(resources::ResourcesArgs),
    /// List and fetch MCP prompts
    Prompts(resources::PromptsArgs),
    /// Search, read, validate, and sync Agent Skills
    Skills(skills::SkillsArgs),
    /// Export MCP servers, credentials, and skills to an encrypted bundle
    Export(bundle::ExportArgs),
    /// Import MCP servers, credentials, and skills from an encrypted bundle
    Import(bundle::ImportArgs),
}

/// Rewrites `--json <OBJECT>` or `--json=<VALUE>` in `anycli call ...` to `--args`
/// so `--json` can act both as the global output flag and as a `--args` alias on `call`.
pub fn normalize_argv(raw_args: Vec<OsString>) -> Vec<OsString> {
    if raw_args.len() <= 1 {
        return raw_args;
    }

    let mut subcommand_idx: Option<usize> = None;
    let mut i = 1usize;
    while i < raw_args.len() {
        let s = raw_args[i].to_string_lossy();
        if s == "--" {
            break;
        }
        if s == "--home" {
            i += 2;
            continue;
        }
        if s.starts_with("--home=") || s == "--json" || s == "--compact" || s == "--text" {
            i += 1;
            continue;
        }
        if s.starts_with('-') {
            i += 1;
            continue;
        }
        subcommand_idx = Some(i);
        break;
    }

    let Some(cmd_idx) = subcommand_idx else {
        return raw_args;
    };
    if raw_args[cmd_idx].to_string_lossy() != "call" {
        return raw_args;
    }

    let mut out = raw_args[..=cmd_idx].to_vec();
    let mut j = cmd_idx + 1;
    while j < raw_args.len() {
        let cur = raw_args[j].to_string_lossy();
        if cur == "--" {
            out.extend_from_slice(&raw_args[j..]);
            break;
        }
        if cur == "--json" {
            if let Some(next) = raw_args.get(j + 1) {
                let next_str = next.to_string_lossy();
                let trimmed = next_str.trim_start();
                if trimmed.starts_with('{') || trimmed.starts_with('[') {
                    out.push(OsString::from("--args"));
                    out.push(next.clone());
                    j += 2;
                    continue;
                }
            }
        } else if let Some(rest) = cur.strip_prefix("--json=") {
            out.push(OsString::from(format!("--args={rest}")));
            j += 1;
            continue;
        }
        out.push(raw_args[j].clone());
        j += 1;
    }

    out
}

pub async fn dispatch(cli: Cli, paths: AnycliPaths) -> (String, AnycliResult<Value>) {
    match cli.command {
        Commands::Init(args) => ("init".to_string(), init::run_init(&paths, args)),
        Commands::Status(_) => ("status".to_string(), init::run_status(&paths)),
        Commands::Doctor(_) => ("doctor".to_string(), init::run_doctor(&paths)),
        Commands::Mcp(args) => mcp::run_mcp(&paths, *args).await,
        Commands::Sync(args) => ("sync".to_string(), mcp::run_sync(&paths, args).await),
        Commands::Find(args) => ("find".to_string(), tools::run_find(&paths, args)),
        Commands::Search(args) => ("search".to_string(), tools::run_search(&paths, args)),
        Commands::Tools(args) => tools::run_tools(&paths, args),
        Commands::Call(args) => ("call".to_string(), tools::run_call(&paths, args).await),
        Commands::Resources(args) => resources::run_resources(&paths, args).await,
        Commands::Prompts(args) => prompts_dispatch(&paths, args).await,
        Commands::Skills(args) => skills::run_skills(&paths, args),
        Commands::Export(args) => ("export".to_string(), bundle::run_export(&paths, args)),
        Commands::Import(args) => ("import".to_string(), bundle::run_import(&paths, args)),
    }
}

async fn prompts_dispatch(
    paths: &AnycliPaths,
    args: resources::PromptsArgs,
) -> (String, AnycliResult<Value>) {
    resources::run_prompts(paths, args).await
}
