use serde::{Deserialize, Serialize};
use std::fs;
use std::io::Write;

use crate::core::errors::{AnycliError, AnycliResult};
use crate::core::paths::{ensure_dir_secure, AgentKind, AnycliPaths};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum KeyStoreMode {
    #[default]
    Auto,
    File,
    Env,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AnycliConfig {
    pub version: u32,
    #[serde(rename = "skillRoots", default)]
    pub skill_roots: Vec<String>,
    #[serde(rename = "globalSyncTargets", default)]
    pub global_sync_targets: Vec<AgentKind>,
    #[serde(rename = "defaultTimeoutMs", default = "default_timeout_ms")]
    pub default_timeout_ms: u64,
    #[serde(rename = "keyStoreMode", default)]
    pub key_store_mode: KeyStoreMode,
}

fn default_timeout_ms() -> u64 {
    30_000
}

pub fn default_config(paths: Option<&AnycliPaths>) -> AnycliConfig {
    let mut skill_roots = Vec::new();
    if let Some(p) = paths {
        skill_roots.push(p.skills_dir.to_string_lossy().into_owned());
        for t in &p.global_agent_targets {
            skill_roots.push(t.skills_dir.to_string_lossy().into_owned());
        }
    }
    AnycliConfig {
        version: 1,
        skill_roots,
        global_sync_targets: vec![AgentKind::Agents, AgentKind::Claude],
        default_timeout_ms: 30_000,
        key_store_mode: KeyStoreMode::Auto,
    }
}

#[derive(Debug, Clone)]
pub struct ConfigStore {
    paths: AnycliPaths,
}

impl ConfigStore {
    pub fn new(paths: AnycliPaths) -> Self {
        Self { paths }
    }

    pub fn load(&self) -> AnycliResult<AnycliConfig> {
        if !self.paths.config_file.exists() {
            return Ok(default_config(Some(&self.paths)));
        }
        let raw = fs::read_to_string(&self.paths.config_file).map_err(|e| {
            AnycliError::io(format!(
                "Failed to read config at {}: {e}",
                self.paths.config_file.display()
            ))
        })?;
        let parsed: AnycliConfig = serde_json::from_str(&raw).map_err(|e| {
            AnycliError::validation(format!(
                "Invalid config file at {}: {e}",
                self.paths.config_file.display()
            ))
        })?;
        if parsed.version != 1 {
            return Err(AnycliError::validation(format!(
                "Unsupported config version {} at {}",
                parsed.version,
                self.paths.config_file.display()
            )));
        }
        Ok(parsed)
    }

    pub fn save(&self, config: &AnycliConfig) -> AnycliResult<()> {
        if let Some(parent) = self.paths.config_file.parent() {
            ensure_dir_secure(parent)?;
        }
        let tmp = self.paths.config_file.with_file_name(format!(
            "config.json.tmp.{}.{}",
            std::process::id(),
            rand::random::<u32>()
        ));
        let json = serde_json::to_string_pretty(config)? + "\n";
        let mut file = fs::File::create(&tmp)?;
        file.write_all(json.as_bytes())?;
        file.sync_all()?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = fs::set_permissions(&tmp, fs::Permissions::from_mode(0o600));
        }
        fs::rename(&tmp, &self.paths.config_file)?;
        Ok(())
    }

    pub fn ensure_initialized(&self) -> AnycliResult<AnycliConfig> {
        let cfg = self.load()?;
        if !self.paths.config_file.exists() {
            self.save(&cfg)?;
        }
        Ok(cfg)
    }
}
