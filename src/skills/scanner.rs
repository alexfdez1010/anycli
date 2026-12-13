use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Component, Path, PathBuf};

use sha2::{Digest, Sha256};

use crate::core::errors::{AnycliError, AnycliResult};
use crate::core::paths::expand_tilde;
use crate::skills::parser::parse_skill_dir;
use crate::types::skills::SkillRecord;

fn normalize_lexical(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for comp in path.components() {
        match comp {
            Component::CurDir => {}
            Component::ParentDir => {
                if !out.pop() {
                    out.push(comp);
                }
            }
            _ => out.push(comp),
        }
    }
    if out.as_os_str().is_empty() {
        PathBuf::from(".")
    } else {
        out
    }
}

fn root_dedup_key(path: &Path) -> PathBuf {
    fs::canonicalize(path).unwrap_or_else(|_| normalize_lexical(path))
}

fn push_unique_root(out: &mut Vec<PathBuf>, seen: &mut HashSet<PathBuf>, candidate: PathBuf) {
    let key = root_dedup_key(&candidate);
    if seen.insert(key) {
        out.push(candidate);
    }
}

/// Resolves configured skill roots by expanding `~`, appending project-local
/// `<cwd>/.agents/skills` and `<cwd>/.claude/skills` when `cwd` is provided,
/// and deduplicating the resulting paths while preserving order.
pub fn resolve_effective_skill_roots(roots: &[String], cwd: Option<&Path>) -> Vec<PathBuf> {
    let mut resolved = Vec::new();
    let mut seen = HashSet::new();

    for raw in roots {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            continue;
        }
        let mut expanded = expand_tilde(trimmed);
        if expanded.is_relative() {
            if let Some(base) = cwd {
                expanded = base.join(expanded);
            }
        }
        push_unique_root(&mut resolved, &mut seen, expanded);
    }

    if let Some(base) = cwd {
        push_unique_root(
            &mut resolved,
            &mut seen,
            base.join(".agents").join("skills"),
        );
        push_unique_root(
            &mut resolved,
            &mut seen,
            base.join(".claude").join("skills"),
        );
    }

    resolved
}

/// Scans all effective skill roots, parsing valid skills and deduplicating
/// symlinked/aliased skill directories via `fs::canonicalize`, recording all
/// discovered paths in `linked_in`.
pub fn scan_skill_roots(roots: &[PathBuf]) -> AnycliResult<Vec<SkillRecord>> {
    let mut records: Vec<SkillRecord> = Vec::new();
    let mut seen_by_real_dir: HashMap<String, usize> = HashMap::new();
    let mut seen_by_content_sig: HashMap<String, usize> = HashMap::new();

    for root in roots {
        if !root.is_dir() {
            continue;
        }

        let entries = fs::read_dir(root).map_err(|err| {
            AnycliError::io(format!(
                "Failed to read skill root {}: {err}",
                root.display()
            ))
        })?;

        let mut child_paths = Vec::new();
        for entry in entries.flatten() {
            child_paths.push(entry.path());
        }
        child_paths.sort();

        for child_path in child_paths {
            if !child_path.is_dir() {
                continue;
            }
            let Ok(Some(record)) = parse_skill_dir(&child_path, root) else {
                continue;
            };

            let content_sig = {
                let mut hasher = Sha256::new();
                hasher.update(record.name.as_bytes());
                hasher.update(b"\0");
                if let Ok(bytes) = fs::read(&record.skill_file) {
                    hasher.update(&bytes);
                }
                hex::encode(hasher.finalize())
            };

            if let Some(&existing_idx) = seen_by_real_dir
                .get(&record.real_skill_dir)
                .or_else(|| seen_by_content_sig.get(&content_sig))
            {
                if !records[existing_idx].linked_in.contains(&record.skill_dir) {
                    records[existing_idx].linked_in.push(record.skill_dir);
                }
            } else {
                let idx = records.len();
                seen_by_real_dir.insert(record.real_skill_dir.clone(), idx);
                seen_by_content_sig.insert(content_sig, idx);
                records.push(record);
            }
        }
    }

    records.sort_by(|a, b| {
        a.name
            .cmp(&b.name)
            .then_with(|| a.skill_dir.cmp(&b.skill_dir))
    });
    Ok(records)
}

/// Checks whether a skill matches optional `tag` and `source` filters.
pub(crate) fn matches_skill_filters(
    tags: &[String],
    source_root: &str,
    skill_dir: &str,
    linked_in: &[String],
    tag: Option<&str>,
    source: Option<&str>,
) -> bool {
    if let Some(tag_filter) = tag.map(str::trim).filter(|s| !s.is_empty()) {
        let has_tag = tags.iter().any(|t| t.eq_ignore_ascii_case(tag_filter));
        if !has_tag {
            return false;
        }
    }

    if let Some(source_filter) = source.map(str::trim).filter(|s| !s.is_empty()) {
        let expanded = expand_tilde(source_filter).to_string_lossy().into_owned();
        let filter_lower = source_filter.to_ascii_lowercase();
        let expanded_lower = expanded.to_ascii_lowercase();

        let matches_path_or_label = |candidate: &str| {
            let cand_lower = candidate.to_ascii_lowercase();
            cand_lower == filter_lower
                || cand_lower == expanded_lower
                || cand_lower.starts_with(&expanded_lower)
                || cand_lower.contains(&filter_lower)
        };

        let matched = matches_path_or_label(source_root)
            || matches_path_or_label(skill_dir)
            || linked_in.iter().any(|p| matches_path_or_label(p));

        if !matched {
            return false;
        }
    }

    true
}
