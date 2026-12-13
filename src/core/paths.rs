use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};

use crate::core::errors::{AnycliError, AnycliResult};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AgentKind {
    Agents,
    Claude,
    Codex,
    Gemini,
    Cursor,
}

impl AgentKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Agents => "agents",
            Self::Claude => "claude",
            Self::Codex => "codex",
            Self::Gemini => "gemini",
            Self::Cursor => "cursor",
        }
    }

    pub fn from_str_name(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "agents" => Some(Self::Agents),
            "claude" => Some(Self::Claude),
            "codex" => Some(Self::Codex),
            "gemini" => Some(Self::Gemini),
            "cursor" => Some(Self::Cursor),
            _ => None,
        }
    }
}

#[derive(Debug, Clone)]
pub struct GlobalAgentSkillTarget {
    pub agent: AgentKind,
    pub root_dir: PathBuf,
    pub skills_dir: PathBuf,
    pub prefer_copy: bool,
}

#[derive(Debug, Clone)]
pub struct AnycliPaths {
    pub home_dir: PathBuf,
    pub master_key_file: PathBuf,
    pub config_file: PathBuf,
    pub vault_dir: PathBuf,
    pub servers_vault_file: PathBuf,
    pub credentials_vault_file: PathBuf,
    pub cache_dir: PathBuf,
    pub tools_cache_file: PathBuf,
    pub skills_cache_file: PathBuf,
    pub locks_dir: PathBuf,
    pub skills_dir: PathBuf,
    pub global_agent_targets: Vec<GlobalAgentSkillTarget>,
}

pub fn user_home_dir() -> PathBuf {
    if let Ok(home) = std::env::var("HOME") {
        let trimmed = home.trim();
        if !trimmed.is_empty() {
            return PathBuf::from(trimmed);
        }
    }
    dirs::home_dir().unwrap_or_else(|| PathBuf::from("."))
}

pub fn expand_tilde(input: &str) -> PathBuf {
    if input == "~" {
        return user_home_dir();
    }
    if let Some(rest) = input
        .strip_prefix("~/")
        .or_else(|| input.strip_prefix("~\\"))
    {
        return user_home_dir().join(rest);
    }
    PathBuf::from(input)
}

pub fn resolve_home_root(override_home: Option<&Path>) -> PathBuf {
    if let Some(h) = override_home {
        let s = h.to_string_lossy();
        let trimmed = s.trim();
        if !trimmed.is_empty() {
            return expand_tilde(trimmed);
        }
    }
    if let Ok(env_home) = std::env::var("ANYCLI_HOME") {
        let trimmed = env_home.trim();
        if !trimmed.is_empty() {
            return expand_tilde(trimmed);
        }
    }
    user_home_dir().join(".anycli")
}

impl AnycliPaths {
    pub fn resolve(override_home: Option<&Path>) -> Self {
        let home_dir = resolve_home_root(override_home);
        let user_home = user_home_dir();
        let vault_dir = home_dir.join("vault");
        let cache_dir = home_dir.join("cache");

        let global_agent_targets = vec![
            GlobalAgentSkillTarget {
                agent: AgentKind::Agents,
                root_dir: user_home.join(".agents"),
                skills_dir: user_home.join(".agents").join("skills"),
                prefer_copy: false,
            },
            GlobalAgentSkillTarget {
                agent: AgentKind::Claude,
                root_dir: user_home.join(".claude"),
                skills_dir: user_home.join(".claude").join("skills"),
                prefer_copy: false,
            },
            GlobalAgentSkillTarget {
                agent: AgentKind::Codex,
                root_dir: user_home.join(".codex"),
                skills_dir: user_home.join(".codex").join("skills"),
                prefer_copy: false,
            },
            GlobalAgentSkillTarget {
                agent: AgentKind::Gemini,
                root_dir: user_home.join(".gemini"),
                skills_dir: user_home.join(".gemini").join("skills"),
                // Antigravity/Gemini walkers can skip global symlinks
                prefer_copy: true,
            },
            GlobalAgentSkillTarget {
                agent: AgentKind::Cursor,
                root_dir: user_home.join(".cursor"),
                skills_dir: user_home.join(".cursor").join("skills"),
                prefer_copy: false,
            },
        ];

        Self {
            master_key_file: home_dir.join("master.key"),
            config_file: home_dir.join("config.json"),
            servers_vault_file: vault_dir.join("servers.enc"),
            credentials_vault_file: vault_dir.join("credentials.enc"),
            tools_cache_file: cache_dir.join("tools.json"),
            skills_cache_file: cache_dir.join("skills.json"),
            locks_dir: home_dir.join("locks"),
            skills_dir: home_dir.join("skills"),
            home_dir,
            vault_dir,
            cache_dir,
            global_agent_targets,
        }
    }

    pub fn ensure_base_dirs(&self) -> AnycliResult<()> {
        ensure_dir_secure(&self.home_dir)?;
        ensure_dir_secure(&self.vault_dir)?;
        ensure_dir_secure(&self.cache_dir)?;
        ensure_dir_secure(&self.locks_dir)?;
        ensure_dir_secure(&self.skills_dir)?;
        Ok(())
    }
}

pub fn ensure_dir_secure(dir_path: &Path) -> AnycliResult<()> {
    if !dir_path.exists() {
        fs::create_dir_all(dir_path).map_err(|e| {
            AnycliError::io(format!(
                "Failed to create directory {}: {e}",
                dir_path.display()
            ))
        })?;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(dir_path, fs::Permissions::from_mode(0o700));
    }
    Ok(())
}
