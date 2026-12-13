use std::fs;
use std::path::{Component, Path};
use std::time::UNIX_EPOCH;
use walkdir::WalkDir;

use crate::core::errors::{AnycliError, AnycliResult};
use crate::types::skills::{
    SkillFrontmatter, SkillRecord, SkillResourceCategory, SkillResourceEntry,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum FrontmatterSplitError {
    MissingOpeningDelimiter,
    MissingClosingDelimiter,
}

/// Splits a `SKILL.md` file into `(yaml_frontmatter, markdown_body)`.
pub(crate) fn split_frontmatter(raw: &str) -> Result<(String, String), FrontmatterSplitError> {
    let clean = raw.strip_prefix('\u{feff}').unwrap_or(raw);
    let normalized = clean.replace("\r\n", "\n");

    let mut line_starts = Vec::new();
    line_starts.push(0usize);
    for (idx, b) in normalized.bytes().enumerate() {
        if b == b'\n' {
            line_starts.push(idx + 1);
        }
    }

    if normalized.is_empty() {
        return Err(FrontmatterSplitError::MissingOpeningDelimiter);
    }

    let first_end = line_starts.get(1).copied().unwrap_or(normalized.len());
    let first_line = normalized[0..first_end].trim_end_matches('\n').trim();
    if first_line != "---" {
        return Err(FrontmatterSplitError::MissingOpeningDelimiter);
    }

    let yaml_start = first_end;
    for i in 1..line_starts.len() {
        let start = line_starts[i];
        if start >= normalized.len() {
            break;
        }
        let end = line_starts.get(i + 1).copied().unwrap_or(normalized.len());
        let line = normalized[start..end].trim_end_matches('\n').trim();
        if line == "---" {
            let yaml = normalized[yaml_start..start].to_string();
            let body = normalized[end..].trim_start_matches('\n').to_string();
            return Ok((yaml, body));
        }
    }

    Err(FrontmatterSplitError::MissingClosingDelimiter)
}

/// Extracts `#`, `##`, and `###` markdown headings while skipping fenced code blocks.
pub(crate) fn extract_markdown_headings(body: &str) -> Vec<String> {
    let mut headings = Vec::new();
    let mut active_fence: Option<(char, usize)> = None;

    for line in body.lines() {
        let trimmed = line.trim_start();
        if let Some(first_ch) = trimmed.chars().next() {
            if first_ch == '`' || first_ch == '~' {
                let fence_len = trimmed.chars().take_while(|&c| c == first_ch).count();
                if fence_len >= 3 {
                    let rest = &trimmed[fence_len..];
                    match active_fence {
                        None => {
                            // Backtick code spans on a single line are not fenced blocks.
                            if !(first_ch == '`' && rest.contains('`')) {
                                active_fence = Some((first_ch, fence_len));
                                continue;
                            }
                        }
                        Some((open_ch, open_len)) => {
                            if open_ch == first_ch
                                && fence_len >= open_len
                                && rest.trim().is_empty()
                            {
                                active_fence = None;
                                continue;
                            }
                        }
                    }
                }
            }
        }

        if active_fence.is_some() {
            continue;
        }

        let hash_count = trimmed.bytes().take_while(|&b| b == b'#').count();
        if (1..=3).contains(&hash_count) {
            let after_hashes = &trimmed[hash_count..];
            if after_hashes.starts_with(' ') || after_hashes.starts_with('\t') {
                let heading = after_hashes.trim().trim_end_matches('#').trim();
                if !heading.is_empty() {
                    headings.push(heading.to_string());
                }
            }
        }
    }

    headings
}

pub(crate) fn path_mtime_ms(path: &Path) -> u64 {
    fs::metadata(path)
        .ok()
        .and_then(|meta| meta.modified().ok())
        .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
        .map(|dur| dur.as_millis() as u64)
        .unwrap_or(0)
}

pub(crate) fn normalize_string_list(items: Option<Vec<String>>) -> Vec<String> {
    items
        .unwrap_or_default()
        .into_iter()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect()
}

pub(crate) fn is_ignored_walk_entry(entry: &walkdir::DirEntry) -> bool {
    if entry.depth() == 0 {
        return false;
    }
    let name = entry.file_name().to_string_lossy();
    name == ".git" || name == "node_modules"
}

fn relative_slash_path(base: &Path, target: &Path) -> Option<String> {
    let rel = target.strip_prefix(base).ok()?;
    let parts: Vec<String> = rel
        .components()
        .filter_map(|c| match c {
            Component::Normal(s) => Some(s.to_string_lossy().into_owned()),
            _ => None,
        })
        .collect();
    if parts.is_empty() {
        None
    } else {
        Some(parts.join("/"))
    }
}

fn categorize_resource(relative_path: &str) -> SkillResourceCategory {
    if relative_path.starts_with("scripts/") {
        SkillResourceCategory::Scripts
    } else if relative_path.starts_with("references/") {
        SkillResourceCategory::References
    } else if relative_path.starts_with("assets/") {
        SkillResourceCategory::Assets
    } else {
        SkillResourceCategory::Other
    }
}

fn collect_skill_resources(real_skill_dir: &Path) -> Vec<SkillResourceEntry> {
    let mut resources = Vec::new();
    let walker = WalkDir::new(real_skill_dir)
        .follow_links(false)
        .sort_by_file_name()
        .into_iter()
        .filter_entry(|e| !is_ignored_walk_entry(e));

    for entry_res in walker {
        let Ok(entry) = entry_res else {
            continue;
        };
        if entry.depth() == 0 {
            continue;
        }
        let Ok(canonical) = fs::canonicalize(entry.path()) else {
            continue;
        };
        // Block symlinks that escape the canonical skill directory.
        if !canonical.starts_with(real_skill_dir) {
            continue;
        }
        let Ok(meta) = fs::metadata(&canonical) else {
            continue;
        };
        if !meta.is_file() {
            continue;
        }
        let Some(relative_path) = relative_slash_path(real_skill_dir, entry.path()) else {
            continue;
        };
        if relative_path == "SKILL.md" {
            continue;
        }
        resources.push(SkillResourceEntry {
            category: categorize_resource(&relative_path),
            relative_path,
            size_bytes: meta.len(),
        });
    }

    resources.sort_by(|a, b| a.relative_path.cmp(&b.relative_path));
    resources
}

/// Parses a single skill directory and its sibling resource files.
/// Returns `Ok(None)` when `SKILL.md` is missing or has no frontmatter.
pub fn parse_skill_dir(skill_dir: &Path, source_root: &Path) -> AnycliResult<Option<SkillRecord>> {
    if !skill_dir.is_dir() {
        return Ok(None);
    }

    let skill_file = skill_dir.join("SKILL.md");
    if !skill_file.is_file() {
        return Ok(None);
    }

    let Ok(real_skill_dir) = fs::canonicalize(skill_dir) else {
        return Ok(None);
    };
    let Ok(real_skill_file) = fs::canonicalize(&skill_file) else {
        return Ok(None);
    };
    if !real_skill_file.starts_with(&real_skill_dir) {
        return Ok(None);
    }

    let raw = fs::read_to_string(&real_skill_file).map_err(|err| {
        AnycliError::io(format!(
            "Failed to read skill file {}: {err}",
            skill_file.display()
        ))
    })?;
    let line_count = raw.lines().count();

    let (yaml_str, body) = match split_frontmatter(&raw) {
        Ok(parts) => parts,
        Err(FrontmatterSplitError::MissingOpeningDelimiter) => return Ok(None),
        Err(FrontmatterSplitError::MissingClosingDelimiter) => {
            return Err(AnycliError::validation(format!(
                "Unterminated YAML frontmatter in {}",
                skill_file.display()
            )));
        }
    };

    let mut frontmatter: SkillFrontmatter = serde_yaml::from_str(&yaml_str).map_err(|err| {
        AnycliError::validation(format!(
            "Invalid YAML frontmatter in {}: {err}",
            skill_file.display()
        ))
    })?;

    frontmatter.name = frontmatter.name.trim().to_string();
    frontmatter.description = frontmatter.description.trim().to_string();
    if frontmatter.name.is_empty() || frontmatter.description.is_empty() {
        return Err(AnycliError::validation(format!(
            "Skill frontmatter in {} must include non-empty name and description",
            skill_file.display()
        )));
    }

    let tags = normalize_string_list(frontmatter.tags.clone());
    let triggers = normalize_string_list(frontmatter.triggers.clone());
    let headings = extract_markdown_headings(&body);
    let resources = collect_skill_resources(&real_skill_dir);
    let mtime_ms = path_mtime_ms(&real_skill_dir).max(path_mtime_ms(&real_skill_file));
    let skill_dir_str = skill_dir.to_string_lossy().into_owned();

    Ok(Some(SkillRecord {
        name: frontmatter.name.clone(),
        description: frontmatter.description.clone(),
        tags,
        triggers,
        frontmatter,
        skill_dir: skill_dir_str.clone(),
        real_skill_dir: real_skill_dir.to_string_lossy().into_owned(),
        skill_file: skill_file.to_string_lossy().into_owned(),
        source_root: source_root.to_string_lossy().into_owned(),
        linked_in: vec![skill_dir_str],
        headings,
        line_count,
        body,
        resources,
        mtime_ms,
    }))
}
