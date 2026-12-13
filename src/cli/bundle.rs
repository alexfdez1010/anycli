use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};

use base64::{engine::general_purpose::STANDARD, Engine as _};
use clap::{Args, ValueEnum};
use serde_json::Value;

use crate::bundle::exporter::{export_bundle, BundleSources};
use crate::bundle::importer::{import_bundle, BundleTargets};
use crate::bundle::password::{resolve_password, PasswordOptions};
use crate::core::config::ConfigStore;
use crate::core::errors::{AnycliError, AnycliResult};
use crate::core::paths::{ensure_dir_secure, AnycliPaths};
use crate::crypto::has_master_key;
use crate::mcp::store::{CredentialStore, ServerStore};
use crate::skills::manager::SkillsManager;
use crate::types::bundle::{
    BundleScope, BundleSkillFile, ExportOptions, ImportOptions, ImportStrategy,
};
use crate::types::mcp::{McpServerConfig, StoredOAuthCredential};

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum, Default)]
pub enum ScopeArg {
    #[default]
    All,
    Mcps,
    Skills,
}

impl From<ScopeArg> for BundleScope {
    fn from(value: ScopeArg) -> Self {
        match value {
            ScopeArg::All => BundleScope::All,
            ScopeArg::Mcps => BundleScope::Mcps,
            ScopeArg::Skills => BundleScope::Skills,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum, Default)]
pub enum StrategyArg {
    #[default]
    Merge,
    Overwrite,
    Skip,
}

impl From<StrategyArg> for ImportStrategy {
    fn from(value: StrategyArg) -> Self {
        match value {
            StrategyArg::Merge => ImportStrategy::Merge,
            StrategyArg::Overwrite => ImportStrategy::Overwrite,
            StrategyArg::Skip => ImportStrategy::Skip,
        }
    }
}

#[derive(Debug, Args)]
pub struct ExportArgs {
    /// Output bundle file path (e.g. backup.anycli.enc)
    #[arg(long = "out", visible_alias = "output", value_name = "FILE")]
    pub out: PathBuf,
    /// Encryption password (prefer --password-env or --password-file in scripts)
    #[arg(long)]
    pub password: Option<String>,
    /// Environment variable holding the encryption password
    #[arg(long)]
    pub password_env: Option<String>,
    /// Path to a file containing the encryption password
    #[arg(long)]
    pub password_file: Option<PathBuf>,
    /// Include stored OAuth credentials in the encrypted bundle (default)
    #[arg(long, conflicts_with = "exclude_credentials")]
    pub include_credentials: bool,
    /// Exclude stored OAuth credentials from the bundle
    #[arg(long)]
    pub exclude_credentials: bool,
    /// Limit exported items
    #[arg(long, value_enum, default_value_t = ScopeArg::All)]
    pub only: ScopeArg,
}

#[derive(Debug, Args)]
pub struct ImportArgs {
    /// Encrypted bundle file path to import
    pub file: PathBuf,
    /// Decryption password (prefer --password-env or --password-file in scripts)
    #[arg(long)]
    pub password: Option<String>,
    /// Environment variable holding the decryption password
    #[arg(long)]
    pub password_env: Option<String>,
    /// Path to a file containing the decryption password
    #[arg(long)]
    pub password_file: Option<PathBuf>,
    /// Limit imported items
    #[arg(long, value_enum, default_value_t = ScopeArg::All)]
    pub only: ScopeArg,
    /// Conflict resolution strategy when an item already exists
    #[arg(long, value_enum, default_value_t = StrategyArg::Merge)]
    pub strategy: StrategyArg,
    /// Preview changes without modifying vaults or skill directories
    #[arg(long)]
    pub dry_run: bool,
    /// Skip syncing imported skills to global agent targets
    #[arg(long)]
    pub no_sync_skills: bool,
}

struct RealBundleSources {
    paths: AnycliPaths,
}

impl BundleSources for RealBundleSources {
    fn list_servers(&self) -> AnycliResult<Vec<McpServerConfig>> {
        if !has_master_key(&self.paths) || !self.paths.servers_vault_file.exists() {
            return Ok(Vec::new());
        }
        ServerStore::new(&self.paths)?.list()
    }

    fn list_credentials(&self) -> AnycliResult<Vec<StoredOAuthCredential>> {
        if !has_master_key(&self.paths) || !self.paths.credentials_vault_file.exists() {
            return Ok(Vec::new());
        }
        CredentialStore::new(&self.paths)?.list()
    }

    fn list_skill_dirs(&self) -> AnycliResult<Vec<(String, PathBuf)>> {
        if !self.paths.skills_dir.is_dir() {
            return Ok(Vec::new());
        }
        let mut dirs = Vec::new();
        for entry_res in fs::read_dir(&self.paths.skills_dir)? {
            let Ok(entry) = entry_res else {
                continue;
            };
            let path = entry.path();
            if !path.is_dir() {
                continue;
            }
            let Some(name) = path.file_name().map(|n| n.to_string_lossy().into_owned()) else {
                continue;
            };
            if name.starts_with('.') {
                continue;
            }
            dirs.push((name, path));
        }
        dirs.sort_by(|a, b| a.0.cmp(&b.0));
        Ok(dirs)
    }
}

struct RealBundleTargets {
    paths: AnycliPaths,
}

fn remove_existing_target(path: &Path) -> AnycliResult<()> {
    let Ok(meta) = fs::symlink_metadata(path) else {
        return Ok(());
    };
    if meta.file_type().is_symlink() || meta.is_file() {
        fs::remove_file(path)?;
    } else if meta.is_dir() {
        fs::remove_dir_all(path)?;
    }
    Ok(())
}

impl BundleTargets for RealBundleTargets {
    fn existing_server_names(&self) -> AnycliResult<HashSet<String>> {
        if !has_master_key(&self.paths) || !self.paths.servers_vault_file.exists() {
            return Ok(HashSet::new());
        }
        let servers = ServerStore::new(&self.paths)?.list()?;
        Ok(servers.into_iter().map(|s| s.name).collect())
    }

    fn save_server(&mut self, server: McpServerConfig) -> AnycliResult<()> {
        let store = ServerStore::new(&self.paths)?;
        store.upsert(server)?;
        Ok(())
    }

    fn existing_credential_servers(&self) -> AnycliResult<HashSet<String>> {
        if !has_master_key(&self.paths) || !self.paths.credentials_vault_file.exists() {
            return Ok(HashSet::new());
        }
        let creds = CredentialStore::new(&self.paths)?.list()?;
        Ok(creds.into_iter().map(|c| c.server_name).collect())
    }

    fn save_credential(&mut self, cred: StoredOAuthCredential) -> AnycliResult<()> {
        let creds = CredentialStore::new(&self.paths)?;
        creds.set(cred)?;
        Ok(())
    }

    fn existing_skill_names(&self) -> AnycliResult<HashSet<String>> {
        if !self.paths.skills_dir.is_dir() {
            return Ok(HashSet::new());
        }
        let mut names = HashSet::new();
        for entry_res in fs::read_dir(&self.paths.skills_dir)? {
            let Ok(entry) = entry_res else {
                continue;
            };
            let path = entry.path();
            if !path.is_dir() {
                continue;
            }
            if let Some(name) = path.file_name().map(|n| n.to_string_lossy().into_owned()) {
                if !name.starts_with('.') {
                    names.insert(name);
                }
            }
        }
        Ok(names)
    }

    fn install_skill_files(
        &mut self,
        name: &str,
        files: &[BundleSkillFile],
        _overwrite: bool,
    ) -> AnycliResult<()> {
        ensure_dir_secure(&self.paths.skills_dir)?;
        let staged = self.paths.skills_dir.join(format!(
            ".import-{name}.{}.{}",
            std::process::id(),
            rand::random::<u32>()
        ));
        fs::create_dir_all(&staged)?;

        let write_res: AnycliResult<()> = (|| {
            for file in files {
                let bytes = STANDARD.decode(file.content_base64.trim()).map_err(|e| {
                    AnycliError::bundle(format!(
                        "Invalid base64 content for '{name}/{}': {e}",
                        file.relative_path
                    ))
                })?;
                let target = staged.join(&file.relative_path);
                if let Some(parent) = target.parent() {
                    fs::create_dir_all(parent)?;
                }
                fs::write(&target, bytes)?;
                #[cfg(unix)]
                {
                    use std::os::unix::fs::PermissionsExt;
                    let mode = (file.mode & 0o777) | 0o600;
                    let _ = fs::set_permissions(&target, fs::Permissions::from_mode(mode));
                }
            }
            Ok(())
        })();

        if let Err(err) = write_res {
            let _ = fs::remove_dir_all(&staged);
            return Err(err);
        }

        let dest = self.paths.skills_dir.join(name);
        remove_existing_target(&dest)?;
        if let Err(err) = fs::rename(&staged, &dest) {
            let _ = fs::remove_dir_all(&staged);
            return Err(AnycliError::io(format!(
                "Failed to finalize imported skill '{name}': {err}"
            )));
        }

        Ok(())
    }

    fn sync_global_skills(&mut self) -> AnycliResult<()> {
        let manager = SkillsManager::new(self.paths.clone(), ConfigStore::new(self.paths.clone()));
        manager.sync_global(false, None)?;
        Ok(())
    }
}

pub fn run_export(paths: &AnycliPaths, args: ExportArgs) -> AnycliResult<Value> {
    let pw_opts = PasswordOptions {
        password: args.password,
        password_env: args.password_env,
        password_file: args.password_file,
    };
    let password = resolve_password(&pw_opts, "export")?;

    let sources = RealBundleSources {
        paths: paths.clone(),
    };
    let options = ExportOptions {
        out_path: args.out,
        password,
        include_credentials: !args.exclude_credentials,
        only: args.only.into(),
        anycli_version: env!("CARGO_PKG_VERSION").to_string(),
    };

    let result = export_bundle(&sources, &options)?;
    Ok(serde_json::to_value(result)?)
}

pub fn run_import(paths: &AnycliPaths, args: ImportArgs) -> AnycliResult<Value> {
    let pw_opts = PasswordOptions {
        password: args.password,
        password_env: args.password_env,
        password_file: args.password_file,
    };
    let password = resolve_password(&pw_opts, "import")?;

    if !args.dry_run {
        paths.ensure_base_dirs()?;
        ConfigStore::new(paths.clone()).ensure_initialized()?;
    }

    let mut targets = RealBundleTargets {
        paths: paths.clone(),
    };
    let options = ImportOptions {
        bundle_path: args.file,
        password,
        only: args.only.into(),
        strategy: args.strategy.into(),
        dry_run: args.dry_run,
        sync_global_skills: !args.no_sync_skills,
    };

    let report = import_bundle(&mut targets, &options)?;
    Ok(serde_json::to_value(report)?)
}
