use std::path::PathBuf;

use clap::{Args, Subcommand};
use serde::Serialize;
use serde_json::{json, Value};

use crate::core::config::ConfigStore;
use crate::core::errors::{AnycliError, AnycliResult};
use crate::core::paths::{AgentKind, AnycliPaths};
use crate::skills::manager::SkillsManager;

#[derive(Debug, Args)]
pub struct SkillsArgs {
    #[command(subcommand)]
    pub command: SkillsSubcommand,
}

#[derive(Debug, Subcommand)]
pub enum SkillsSubcommand {
    /// Level 1 BM25 search across discovered skills
    Search(SkillsSearchArgs),
    /// Level 1 listing of all discovered skills
    List(SkillsListArgs),
    /// Level 2 progressive disclosure: read full SKILL.md for a skill
    Read(SkillsReadArgs),
    /// Level 3 progressive disclosure: read a bundled resource file inside a skill
    Resource(SkillsResourceArgs),
    /// Install a skill from a local directory or Git repository
    Add(SkillsAddArgs),
    /// Remove an installed skill from canonical storage and global agent targets
    Remove(SkillsRemoveArgs),
    /// Validate a skill directory or installed skill name against the Agent Skills standard
    Validate(SkillsValidateArgs),
    /// Sync canonical skills to global agent directories
    Sync(SkillsSyncArgs),
    /// Force-rebuild the persistent skills search index cache
    Index(SkillsIndexArgs),
}

#[derive(Debug, Args)]
pub struct SkillsSearchArgs {
    /// Search query
    pub query: String,
    /// Maximum number of search hits
    #[arg(long, default_value_t = 10)]
    pub limit: usize,
    /// Filter by skill tag
    #[arg(long)]
    pub tag: Option<String>,
    /// Filter by source root or path substring
    #[arg(long)]
    pub source: Option<String>,
    /// Project working directory for local `.agents/skills` and `.claude/skills` discovery
    #[arg(long)]
    pub cwd: Option<PathBuf>,
}

#[derive(Debug, Args)]
pub struct SkillsListArgs {
    /// Filter by skill tag
    #[arg(long)]
    pub tag: Option<String>,
    /// Filter by source root or path substring
    #[arg(long)]
    pub source: Option<String>,
    /// Project working directory for local `.agents/skills` and `.claude/skills` discovery
    #[arg(long)]
    pub cwd: Option<PathBuf>,
}

#[derive(Debug, Args)]
pub struct SkillsReadArgs {
    /// Skill name
    pub name: String,
    /// Project working directory for local skill discovery
    #[arg(long)]
    pub cwd: Option<PathBuf>,
}

#[derive(Debug, Args)]
pub struct SkillsResourceArgs {
    /// Skill name
    pub name: String,
    /// Relative path inside the skill directory (e.g. references/commands.md)
    pub relative_path: String,
    /// Project working directory for local skill discovery
    #[arg(long)]
    pub cwd: Option<PathBuf>,
}

#[derive(Debug, Args)]
pub struct SkillsAddArgs {
    /// Local directory path or Git repository URL
    pub source: String,
    /// Override installed skill name
    #[arg(long)]
    pub name: Option<String>,
    /// Copy into global agent targets instead of symlinking
    #[arg(long)]
    pub copy: bool,
    /// Skip syncing to global agent targets after installing
    #[arg(long)]
    pub no_sync: bool,
}

#[derive(Debug, Args)]
pub struct SkillsRemoveArgs {
    /// Skill name to remove
    pub name: String,
}

#[derive(Debug, Args)]
pub struct SkillsValidateArgs {
    /// Skill directory path or installed skill name
    pub target: String,
    /// Base working directory for resolving relative paths or local skills
    #[arg(long)]
    pub cwd: Option<PathBuf>,
}

#[derive(Debug, Args)]
pub struct SkillsSyncArgs {
    /// Copy skill directories instead of symlinking
    #[arg(long)]
    pub copy: bool,
    /// Comma-separated agent targets (agents,claude,codex,gemini,cursor)
    #[arg(long, value_delimiter = ',')]
    pub targets: Vec<String>,
}

#[derive(Debug, Args)]
pub struct SkillsIndexArgs {
    /// Project working directory for local skill discovery
    #[arg(long)]
    pub cwd: Option<PathBuf>,
}

#[derive(Debug, Serialize)]
struct SkillListItem {
    name: String,
    description: String,
    tags: Vec<String>,
    triggers: Vec<String>,
    #[serde(rename = "skillDir")]
    skill_dir: String,
    #[serde(rename = "sourceRoot")]
    source_root: String,
    #[serde(rename = "linkedIn")]
    linked_in: Vec<String>,
    #[serde(rename = "lineCount")]
    line_count: usize,
    resources: Vec<String>,
}

pub fn run_skills(paths: &AnycliPaths, args: SkillsArgs) -> (String, AnycliResult<Value>) {
    let manager = SkillsManager::new(paths.clone(), ConfigStore::new(paths.clone()));

    match args.command {
        SkillsSubcommand::Search(a) => {
            ("skills search".to_string(), run_skills_search(&manager, a))
        }
        SkillsSubcommand::List(a) => ("skills list".to_string(), run_skills_list(&manager, a)),
        SkillsSubcommand::Read(a) => ("skills read".to_string(), run_skills_read(&manager, a)),
        SkillsSubcommand::Resource(a) => (
            "skills resource".to_string(),
            run_skills_resource(&manager, a),
        ),
        SkillsSubcommand::Add(a) => ("skills add".to_string(), run_skills_add(&manager, a)),
        SkillsSubcommand::Remove(a) => {
            ("skills remove".to_string(), run_skills_remove(&manager, a))
        }
        SkillsSubcommand::Validate(a) => (
            "skills validate".to_string(),
            run_skills_validate(&manager, a),
        ),
        SkillsSubcommand::Sync(a) => ("skills sync".to_string(), run_skills_sync(&manager, a)),
        SkillsSubcommand::Index(a) => ("skills index".to_string(), run_skills_index(&manager, a)),
    }
}

fn run_skills_search(manager: &SkillsManager, args: SkillsSearchArgs) -> AnycliResult<Value> {
    let hits = manager.search(
        &args.query,
        args.cwd.as_deref(),
        args.tag.as_deref(),
        args.source.as_deref(),
        args.limit,
    )?;
    Ok(json!({
        "query": args.query,
        "count": hits.len(),
        "hits": hits,
    }))
}

fn run_skills_list(manager: &SkillsManager, args: SkillsListArgs) -> AnycliResult<Value> {
    let records = manager.list(
        args.cwd.as_deref(),
        args.tag.as_deref(),
        args.source.as_deref(),
    )?;
    let items: Vec<SkillListItem> = records
        .into_iter()
        .map(|r| SkillListItem {
            name: r.name,
            description: r.description,
            tags: r.tags,
            triggers: r.triggers,
            skill_dir: r.skill_dir,
            source_root: r.source_root,
            linked_in: r.linked_in,
            line_count: r.line_count,
            resources: r
                .resources
                .into_iter()
                .map(|res| res.relative_path)
                .collect(),
        })
        .collect();
    Ok(json!({
        "count": items.len(),
        "skills": items,
    }))
}

fn run_skills_read(manager: &SkillsManager, args: SkillsReadArgs) -> AnycliResult<Value> {
    let record = manager.read(&args.name, args.cwd.as_deref())?;
    Ok(serde_json::to_value(record)?)
}

fn run_skills_resource(manager: &SkillsManager, args: SkillsResourceArgs) -> AnycliResult<Value> {
    let content = manager.read_resource(&args.name, &args.relative_path, args.cwd.as_deref())?;
    Ok(serde_json::to_value(content)?)
}

fn run_skills_add(manager: &SkillsManager, args: SkillsAddArgs) -> AnycliResult<Value> {
    let res = manager.add(&args.source, args.name.as_deref(), args.copy, !args.no_sync)?;
    Ok(serde_json::to_value(res)?)
}

fn run_skills_remove(manager: &SkillsManager, args: SkillsRemoveArgs) -> AnycliResult<Value> {
    let res = manager.remove(&args.name)?;
    Ok(serde_json::to_value(res)?)
}

fn run_skills_validate(manager: &SkillsManager, args: SkillsValidateArgs) -> AnycliResult<Value> {
    let res = manager.validate(&args.target, args.cwd.as_deref())?;
    Ok(serde_json::to_value(res)?)
}

fn run_skills_sync(manager: &SkillsManager, args: SkillsSyncArgs) -> AnycliResult<Value> {
    let parsed_targets = if args.targets.is_empty() {
        None
    } else {
        let mut kinds = Vec::new();
        for raw in args.targets {
            let trimmed = raw.trim();
            if trimmed.is_empty() {
                continue;
            }
            let kind = AgentKind::from_str_name(trimmed).ok_or_else(|| {
                AnycliError::validation(format!(
                    "Unknown skill sync target '{trimmed}'; expected one of: agents, claude, codex, gemini, cursor."
                ))
            })?;
            if !kinds.contains(&kind) {
                kinds.push(kind);
            }
        }
        if kinds.is_empty() {
            None
        } else {
            Some(kinds)
        }
    };

    let report = manager.sync_global(args.copy, parsed_targets.as_deref())?;
    Ok(serde_json::to_value(report)?)
}

fn run_skills_index(manager: &SkillsManager, args: SkillsIndexArgs) -> AnycliResult<Value> {
    let cache = manager.rebuild_index(args.cwd.as_deref())?;
    Ok(json!({
        "version": cache.version,
        "updatedAt": cache.updated_at,
        "roots": cache.roots,
        "fingerprint": cache.fingerprint,
        "count": cache.documents.len(),
    }))
}
