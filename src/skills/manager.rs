use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::fs;
use std::path::{Component, Path, PathBuf};
use std::process::Command;
use walkdir::WalkDir;

use crate::core::config::ConfigStore;
use crate::core::errors::{AnycliError, AnycliResult};
use crate::core::paths::{ensure_dir_secure, expand_tilde, AgentKind, AnycliPaths};
use crate::skills::parser::{is_ignored_walk_entry, parse_skill_dir, split_frontmatter};
use crate::skills::scanner::{
    matches_skill_filters, resolve_effective_skill_roots, scan_skill_roots,
};
use crate::skills::search::{rebuild_index as rebuild_search_index, search_skills};
use crate::skills::validator::validate_skill_dir;
use crate::types::skills::{
    SkillIndexCache, SkillRecord, SkillSearchHit, SkillValidationResult,
};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SkillResourceContent {
    pub skill: String,
    #[serde(rename = "relativePath")]
    pub relative_path: String,
    pub content: String,
    #[serde(rename = "sizeBytes")]
    pub size_bytes: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SkillSyncTargetResult {
    pub agent: AgentKind,
    #[serde(rename = "skillsDir")]
    pub skills_dir: String,
    pub mode: String,
    #[serde(rename = "syncedCount")]
    pub synced_count: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SkillSyncReport {
    #[serde(rename = "syncedSkills")]
    pub synced_skills: Vec<String>,
    pub targets: Vec<SkillSyncTargetResult>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SkillAddResult {
    pub name: String,
    #[serde(rename = "skillDir")]
    pub skill_dir: String,
    pub validation: SkillValidationResult,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub synced: Option<SkillSyncReport>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SkillRemoveResult {
    pub name: String,
    pub removed: bool,
    #[serde(rename = "removedPaths")]
    pub removed_paths: Vec<String>,
}

struct TempDirGuard {
    path: PathBuf,
}

impl TempDirGuard {
    fn new(prefix: &str) -> AnycliResult<Self> {
        let dir = std::env::temp_dir().join(format!(
            "{prefix}-{}-{}",
            std::process::id(),
            rand::random::<u64>()
        ));
        fs::create_dir_all(&dir)?;
        Ok(Self { path: dir })
    }
}

impl Drop for TempDirGuard {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

fn is_valid_override_name(name: &str) -> bool {
    if name.is_empty() || name.chars().count() > 64 {
        return false;
    }
    let bytes = name.as_bytes();
    if bytes.first() == Some(&b'-') || bytes.last() == Some(&b'-') {
        return false;
    }
    let mut prev_hyphen = false;
    for &b in bytes {
        let valid_char = b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-';
        if !valid_char {
            return false;
        }
        if b == b'-' {
            if prev_hyphen {
                return false;
            }
            prev_hyphen = true;
        } else {
            prev_hyphen = false;
        }
    }
    true
}

fn validate_lexical_relative_path(relative_path: &str) -> AnycliResult<PathBuf> {
    if relative_path.is_empty() || relative_path.trim().is_empty() {
        return Err(AnycliError::validation("Resource path cannot be empty"));
    }
    if relative_path.contains('\0') {
        return Err(AnycliError::validation(
            "Resource path must not contain null bytes",
        ));
    }
    if relative_path.starts_with('/') || relative_path.starts_with('\\') {
        return Err(AnycliError::validation(format!(
            "Resource path must be relative: '{relative_path}'"
        )));
    }

    let mut clean_parts = Vec::new();
    for segment in relative_path.split(['/', '\\']) {
        if segment.is_empty() || segment == "." {
            continue;
        }
        if segment == ".." {
            return Err(AnycliError::validation(format!(
                "Path traversal ('..') is not allowed in resource path: '{relative_path}'"
            )));
        }
        clean_parts.push(segment);
    }

    if clean_parts.is_empty() {
        return Err(AnycliError::validation(format!(
            "Resource path does not reference a file: '{relative_path}'"
        )));
    }

    let joined = clean_parts.join("/");
    let path = PathBuf::from(&joined);
    if path.is_absolute() {
        return Err(AnycliError::validation(format!(
            "Resource path must be relative: '{relative_path}'"
        )));
    }
    for comp in path.components() {
        match comp {
            Component::Normal(_) => {}
            Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                return Err(AnycliError::validation(format!(
                    "Invalid component in resource path: '{relative_path}'"
                )));
            }
        }
    }

    Ok(path)
}

fn remove_existing_path(path: &Path) -> AnycliResult<()> {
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

fn copy_dir_safe(src: &Path, dst: &Path) -> AnycliResult<()> {
    let real_src = fs::canonicalize(src).map_err(|err| {
        AnycliError::io(format!(
            "Failed to canonicalize source directory {}: {err}",
            src.display()
        ))
    })?;
    fs::create_dir_all(dst)?;

    let walker = WalkDir::new(&real_src)
        .follow_links(false)
        .sort_by_file_name()
        .into_iter()
        .filter_entry(|e| !is_ignored_walk_entry(e));

    for entry_res in walker {
        let entry = entry_res.map_err(|err| {
            AnycliError::io(format!(
                "Failed while walking skill directory {}: {err}",
                src.display()
            ))
        })?;
        if entry.depth() == 0 {
            continue;
        }

        let Ok(canonical) = fs::canonicalize(entry.path()) else {
            continue;
        };
        if !canonical.starts_with(&real_src) {
            continue;
        }

        let rel = entry.path().strip_prefix(&real_src).map_err(|err| {
            AnycliError::internal(format!("Failed to compute relative path: {err}"))
        })?;
        let target_path = dst.join(rel);

        if entry.file_type().is_dir() {
            fs::create_dir_all(&target_path)?;
        } else if canonical.is_file() {
            if let Some(parent) = target_path.parent() {
                fs::create_dir_all(parent)?;
            }
            fs::copy(&canonical, &target_path)?;
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                if let Ok(meta) = fs::metadata(&canonical) {
                    let mode = meta.permissions().mode();
                    let _ = fs::set_permissions(&target_path, fs::Permissions::from_mode(mode));
                }
            }
        }
    }

    Ok(())
}

fn rewrite_skill_name_in_frontmatter(skill_md_path: &Path, new_name: &str) -> AnycliResult<()> {
    let raw = fs::read_to_string(skill_md_path)?;
    let (yaml_str, body) = split_frontmatter(&raw).map_err(|_| {
        AnycliError::validation(format!(
            "SKILL.md at {} must contain YAML frontmatter",
            skill_md_path.display()
        ))
    })?;

    let mut value: serde_yaml::Value = serde_yaml::from_str(&yaml_str).map_err(|err| {
        AnycliError::validation(format!(
            "Invalid YAML frontmatter in {}: {err}",
            skill_md_path.display()
        ))
    })?;

    let mapping = value.as_mapping_mut().ok_or_else(|| {
        AnycliError::validation(format!(
            "YAML frontmatter in {} must be a mapping",
            skill_md_path.display()
        ))
    })?;
    mapping.insert(
        serde_yaml::Value::String("name".to_string()),
        serde_yaml::Value::String(new_name.to_string()),
    );

    let mut serialized_yaml = serde_yaml::to_string(&value).map_err(|err| {
        AnycliError::internal(format!("Failed to serialize YAML frontmatter: {err}"))
    })?;
    if let Some(stripped) = serialized_yaml.strip_prefix("---\n") {
        serialized_yaml = stripped.to_string();
    }
    if !serialized_yaml.ends_with('\n') {
        serialized_yaml.push('\n');
    }

    let updated = if body.is_empty() {
        format!("---\n{serialized_yaml}---\n")
    } else {
        format!("---\n{serialized_yaml}---\n\n{body}")
    };
    fs::write(skill_md_path, updated)?;
    Ok(())
}

fn is_git_source(source: &str) -> bool {
    source.starts_with("https://")
        || source.starts_with("http://")
        || source.starts_with("ssh://")
        || source.starts_with("git://")
        || source.starts_with("file://")
        || source.starts_with("git@")
}

#[derive(Debug, Clone)]
pub struct SkillsManager {
    paths: AnycliPaths,
    config_store: ConfigStore,
}

impl SkillsManager {
    pub fn new(paths: AnycliPaths, config_store: ConfigStore) -> Self {
        Self {
            paths,
            config_store,
        }
    }

    fn effective_roots(&self, cwd: Option<&Path>) -> AnycliResult<Vec<PathBuf>> {
        let config = self.config_store.load()?;
        Ok(resolve_effective_skill_roots(&config.skill_roots, cwd))
    }

    /// Level 1 listing of discovered skills with optional `tag` and `source` filters.
    pub fn list(
        &self,
        cwd: Option<&Path>,
        tag: Option<&str>,
        source: Option<&str>,
    ) -> AnycliResult<Vec<SkillRecord>> {
        let roots = self.effective_roots(cwd)?;
        let skills = scan_skill_roots(&roots)?;
        Ok(skills
            .into_iter()
            .filter(|s| {
                matches_skill_filters(
                    &s.tags,
                    &s.source_root,
                    &s.skill_dir,
                    &s.linked_in,
                    tag,
                    source,
                )
            })
            .collect())
    }

    /// Level 1 ranked BM25F skill search backed by the persistent index cache.
    pub fn search(
        &self,
        query: &str,
        cwd: Option<&Path>,
        tag: Option<&str>,
        source: Option<&str>,
        limit: usize,
    ) -> AnycliResult<Vec<SkillSearchHit>> {
        let roots = self.effective_roots(cwd)?;
        search_skills(&self.paths, &roots, query, tag, source, limit)
    }

    /// Level 2 progressive disclosure: loads the full `SKILL.md` record for a skill.
    pub fn read(&self, name: &str, cwd: Option<&Path>) -> AnycliResult<SkillRecord> {
        let trimmed = name.trim();
        if trimmed.is_empty() {
            return Err(AnycliError::validation("Skill name cannot be empty"));
        }

        let roots = self.effective_roots(cwd)?;
        let skills = scan_skill_roots(&roots)?;
        skills
            .into_iter()
            .find(|s| s.name == trimmed)
            .ok_or_else(|| AnycliError::not_found(format!("Skill '{trimmed}' not found")))
    }

    /// Level 3 progressive disclosure: reads a single resource file inside a skill
    /// while strictly blocking path traversal and escaping symlinks.
    pub fn read_resource(
        &self,
        name: &str,
        relative_path: &str,
        cwd: Option<&Path>,
    ) -> AnycliResult<SkillResourceContent> {
        let rel_path = validate_lexical_relative_path(relative_path)?;
        let skill = self.read(name, cwd)?;

        let real_skill_dir = fs::canonicalize(&skill.real_skill_dir).map_err(|err| {
            AnycliError::io(format!(
                "Failed to resolve skill directory {}: {err}",
                skill.real_skill_dir
            ))
        })?;
        let candidate = real_skill_dir.join(&rel_path);

        if let Ok(meta) = fs::symlink_metadata(&candidate) {
            if meta.file_type().is_symlink() {
                let real_target = fs::canonicalize(&candidate).map_err(|_| {
                    AnycliError::validation(format!(
                        "Resource symlink '{relative_path}' is broken or escapes skill directory"
                    ))
                })?;
                if !real_target.starts_with(&real_skill_dir) {
                    return Err(AnycliError::validation(format!(
                        "Resource path '{relative_path}' escapes skill directory"
                    )));
                }
            }
        }

        let real_target = match fs::canonicalize(&candidate) {
            Ok(p) => p,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                return Err(AnycliError::not_found(format!(
                    "Resource '{relative_path}' not found in skill '{}'",
                    skill.name
                )));
            }
            Err(err) => {
                return Err(AnycliError::io(format!(
                    "Failed to resolve resource '{relative_path}': {err}"
                )));
            }
        };

        if !real_target.starts_with(&real_skill_dir) {
            return Err(AnycliError::validation(format!(
                "Resource path '{relative_path}' escapes skill directory"
            )));
        }

        let meta = fs::metadata(&real_target)?;
        if !meta.is_file() {
            return Err(AnycliError::validation(format!(
                "Resource path '{relative_path}' is not a regular file"
            )));
        }

        let content = fs::read_to_string(&real_target).map_err(|err| {
            AnycliError::validation(format!(
                "Failed to read resource '{relative_path}' as UTF-8 text: {err}"
            ))
        })?;

        let normalized_rel = rel_path.to_string_lossy().replace('\\', "/");
        Ok(SkillResourceContent {
            skill: skill.name,
            relative_path: normalized_rel,
            content,
            size_bytes: meta.len(),
        })
    }

    /// Validates a skill directory path or an installed skill name.
    pub fn validate(
        &self,
        target_path_or_name: &str,
        cwd: Option<&Path>,
    ) -> AnycliResult<SkillValidationResult> {
        let trimmed = target_path_or_name.trim();
        if trimmed.is_empty() {
            return Err(AnycliError::validation(
                "Validation target path or skill name cannot be empty",
            ));
        }

        let looks_like_path = trimmed.contains('/')
            || trimmed.contains('\\')
            || trimmed == "."
            || trimmed == ".."
            || trimmed.starts_with("./")
            || trimmed.starts_with("../")
            || trimmed.starts_with('~');

        let mut candidate = expand_tilde(trimmed);
        if candidate.is_relative() {
            if let Some(base) = cwd {
                let joined = base.join(&candidate);
                if joined.exists() || looks_like_path {
                    candidate = joined;
                }
            }
        }

        if candidate.exists() || looks_like_path {
            return Ok(validate_skill_dir(&candidate));
        }

        let record = self.read(trimmed, cwd)?;
        Ok(validate_skill_dir(Path::new(&record.skill_dir)))
    }

    /// Installs a skill from a local directory or git repository URL into `paths.skills_dir`,
    /// validating before installation and optionally syncing to global agent targets.
    pub fn add(
        &self,
        source: &str,
        name_override: Option<&str>,
        copy: bool,
        sync: bool,
    ) -> AnycliResult<SkillAddResult> {
        let trimmed_source = source.trim();
        if trimmed_source.is_empty() {
            return Err(AnycliError::validation("Skill source cannot be empty"));
        }

        if let Some(override_name) = name_override {
            let trimmed_override = override_name.trim();
            if !is_valid_override_name(trimmed_override) {
                return Err(AnycliError::validation(format!(
                    "Invalid skill name override '{trimmed_override}': must match ^[a-z0-9]+(-[a-z0-9]+)*$ and be <= 64 chars"
                )));
            }
        }

        let _clone_guard: Option<TempDirGuard>;
        let source_dir: PathBuf;

        let local_candidate = expand_tilde(trimmed_source);
        if !is_git_source(trimmed_source) && local_candidate.exists() {
            if !local_candidate.is_dir() {
                return Err(AnycliError::validation(format!(
                    "Skill source '{}' is not a directory",
                    local_candidate.display()
                )));
            }
            _clone_guard = None;
            source_dir = local_candidate;
        } else if is_git_source(trimmed_source) || trimmed_source.ends_with(".git") {
            let guard = TempDirGuard::new("anycli-skill-clone")?;
            let clone_target = guard.path.join("repo");
            let output = Command::new("git")
                .args(["clone", "--depth", "1", trimmed_source])
                .arg(&clone_target)
                .output()
                .map_err(|err| AnycliError::io(format!("Failed to execute git clone: {err}")))?;
            if !output.status.success() {
                let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
                return Err(AnycliError::connection(format!(
                    "git clone failed for '{trimmed_source}': {stderr}"
                )));
            }
            source_dir = clone_target;
            _clone_guard = Some(guard);
        } else {
            return Err(AnycliError::not_found(format!(
                "Skill source not found: '{trimmed_source}'"
            )));
        }

        let target_name = if let Some(override_name) = name_override {
            override_name.trim().to_string()
        } else {
            match parse_skill_dir(&source_dir, &source_dir)? {
                Some(rec) => rec.name,
                None => {
                    let validation = validate_skill_dir(&source_dir);
                    return Err(AnycliError::validation(format!(
                        "Invalid skill at '{}'",
                        source_dir.display()
                    ))
                    .with_details(serde_json::to_value(&validation)?));
                }
            }
        };

        let staging_guard = TempDirGuard::new("anycli-skill-stage")?;
        let staged_dir = staging_guard.path.join(&target_name);
        copy_dir_safe(&source_dir, &staged_dir)?;

        if name_override.is_some() {
            let staged_md = staged_dir.join("SKILL.md");
            if staged_md.is_file() {
                rewrite_skill_name_in_frontmatter(&staged_md, &target_name)?;
            }
        }

        let validation = validate_skill_dir(&staged_dir);
        if !validation.valid {
            return Err(AnycliError::validation(format!(
                "Skill validation failed for '{target_name}'"
            ))
            .with_details(serde_json::to_value(&validation)?));
        }

        ensure_dir_secure(&self.paths.skills_dir)?;
        let dest_dir = self.paths.skills_dir.join(&target_name);
        remove_existing_path(&dest_dir)?;
        copy_dir_safe(&staged_dir, &dest_dir)?;

        let synced = if sync {
            Some(self.sync_global(copy, None)?)
        } else {
            None
        };

        Ok(SkillAddResult {
            name: target_name,
            skill_dir: dest_dir.to_string_lossy().into_owned(),
            validation,
            synced,
        })
    }

    /// Removes a skill from the canonical warehouse (`paths.skills_dir`) and
    /// unlinks or removes managed copies in global agent targets.
    pub fn remove(&self, name: &str) -> AnycliResult<SkillRemoveResult> {
        let trimmed = name.trim();
        if trimmed.is_empty()
            || trimmed == "."
            || trimmed == ".."
            || trimmed.contains('/')
            || trimmed.contains('\\')
        {
            return Err(AnycliError::validation(format!(
                "Invalid skill name '{name}'"
            )));
        }

        let canonical_skill_dir = self.paths.skills_dir.join(trimmed);
        let canonical_existed = fs::symlink_metadata(&canonical_skill_dir).is_ok();
        let canonical_real = fs::canonicalize(&canonical_skill_dir).ok();
        let mut removed_paths = Vec::new();

        for target in &self.paths.global_agent_targets {
            let target_entry = target.skills_dir.join(trimmed);
            let Ok(meta) = fs::symlink_metadata(&target_entry) else {
                continue;
            };

            if meta.file_type().is_symlink() {
                let points_to_canonical = fs::read_link(&target_entry)
                    .map(|link_target| {
                        let resolved = if link_target.is_relative() {
                            target.skills_dir.join(&link_target)
                        } else {
                            link_target
                        };
                        if resolved == canonical_skill_dir {
                            return true;
                        }
                        match (fs::canonicalize(&resolved), &canonical_real) {
                            (Ok(a), Some(b)) => a == *b,
                            _ => false,
                        }
                    })
                    .unwrap_or(false);

                if points_to_canonical {
                    fs::remove_file(&target_entry)?;
                    removed_paths.push(target_entry.to_string_lossy().into_owned());
                }
            } else if meta.is_dir() && canonical_existed {
                fs::remove_dir_all(&target_entry)?;
                removed_paths.push(target_entry.to_string_lossy().into_owned());
            }
        }

        if canonical_existed {
            remove_existing_path(&canonical_skill_dir)?;
            removed_paths.push(canonical_skill_dir.to_string_lossy().into_owned());
        }

        if removed_paths.is_empty() {
            return Err(AnycliError::not_found(format!(
                "Skill '{trimmed}' not found in {}",
                self.paths.skills_dir.display()
            )));
        }

        Ok(SkillRemoveResult {
            name: trimmed.to_string(),
            removed: true,
            removed_paths,
        })
    }

    /// Synchronizes all skills from `paths.skills_dir` to configured global agent targets.
    pub fn sync_global(
        &self,
        copy_override: bool,
        targets_override: Option<&[AgentKind]>,
    ) -> AnycliResult<SkillSyncReport> {
        ensure_dir_secure(&self.paths.skills_dir)?;
        let config = self.config_store.load()?;

        let mut canonical_skills: Vec<(String, PathBuf)> = Vec::new();
        if self.paths.skills_dir.is_dir() {
            let mut entries = Vec::new();
            for entry_res in fs::read_dir(&self.paths.skills_dir)? {
                if let Ok(entry) = entry_res {
                    entries.push(entry.path());
                }
            }
            entries.sort();

            for path in entries {
                if !path.is_dir() {
                    continue;
                }
                if !path.join("SKILL.md").is_file() {
                    continue;
                }
                if let Some(name) = path.file_name().map(|n| n.to_string_lossy().into_owned()) {
                    canonical_skills.push((name, path));
                }
            }
        }

        let explicit_set: Option<HashSet<AgentKind>> =
            targets_override.map(|list| list.iter().copied().collect());

        let mut target_results = Vec::new();
        for target in &self.paths.global_agent_targets {
            let should_sync = match &explicit_set {
                Some(set) => set.contains(&target.agent),
                None => {
                    target.agent == AgentKind::Agents
                        || target.agent == AgentKind::Claude
                        || config.global_sync_targets.contains(&target.agent)
                        || target.root_dir.exists()
                }
            };

            if !should_sync {
                continue;
            }

            fs::create_dir_all(&target.skills_dir).map_err(|err| {
                AnycliError::io(format!(
                    "Failed to create target skills directory {}: {err}",
                    target.skills_dir.display()
                ))
            })?;

            let use_copy = copy_override || target.prefer_copy;
            let mut synced_count = 0usize;

            for (skill_name, src_dir) in &canonical_skills {
                let dest = target.skills_dir.join(skill_name);
                remove_existing_path(&dest)?;

                if use_copy {
                    copy_dir_safe(src_dir, &dest)?;
                } else {
                    #[cfg(unix)]
                    {
                        std::os::unix::fs::symlink(src_dir, &dest)?;
                    }
                    #[cfg(not(unix))]
                    {
                        copy_dir_safe(src_dir, &dest)?;
                    }
                }
                synced_count += 1;
            }

            target_results.push(SkillSyncTargetResult {
                agent: target.agent,
                skills_dir: target.skills_dir.to_string_lossy().into_owned(),
                mode: if use_copy {
                    "copy".to_string()
                } else {
                    "symlink".to_string()
                },
                synced_count,
            });
        }

        Ok(SkillSyncReport {
            synced_skills: canonical_skills.into_iter().map(|(n, _)| n).collect(),
            targets: target_results,
        })
    }

    /// Force-rebuilds the persistent BM25F skill index cache.
    pub fn rebuild_index(&self, cwd: Option<&Path>) -> AnycliResult<SkillIndexCache> {
        let roots = self.effective_roots(cwd)?;
        rebuild_search_index(&self.paths, &roots)
    }
}
