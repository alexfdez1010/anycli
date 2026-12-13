use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

use crate::core::errors::{AnycliError, AnycliResult};
use crate::core::paths::{ensure_dir_secure, AnycliPaths};
use crate::search::{BM25FInvertedIndex, FieldSpec, IndexDocument};
use crate::skills::parser::path_mtime_ms;
use crate::skills::scanner::{matches_skill_filters, scan_skill_roots};
use crate::types::skills::{
    SkillIndexCache, SkillIndexDocument, SkillRecord, SkillSearchHit,
};

const SKILL_INDEX_VERSION: u32 = 1;

#[derive(Debug, Clone, Serialize, Deserialize)]
struct PersistedBm25Index {
    version: u32,
    fingerprint: String,
    index: BM25FInvertedIndex,
}

fn skill_field_specs() -> Vec<FieldSpec> {
    vec![
        FieldSpec {
            name: "name".to_string(),
            weight: 8.0,
            b: 0.4,
        },
        FieldSpec {
            name: "tags_triggers".to_string(),
            weight: 5.0,
            b: 0.4,
        },
        FieldSpec {
            name: "description".to_string(),
            weight: 4.0,
            b: 0.6,
        },
        FieldSpec {
            name: "headings".to_string(),
            weight: 2.5,
            b: 0.5,
        },
        FieldSpec {
            name: "resources".to_string(),
            weight: 1.5,
            b: 0.4,
        },
        FieldSpec {
            name: "body".to_string(),
            weight: 1.0,
            b: 0.7,
        },
    ]
}

fn bm25_cache_file(paths: &AnycliPaths) -> PathBuf {
    paths.skills_cache_file.with_file_name("skills.bm25.json")
}

fn write_json_atomic<T: Serialize>(path: &Path, value: &T) -> AnycliResult<()> {
    if let Some(parent) = path.parent() {
        ensure_dir_secure(parent)?;
    }
    let file_name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "cache.json".to_string());
    let tmp = path.with_file_name(format!(
        "{file_name}.tmp.{}.{}",
        std::process::id(),
        rand::random::<u32>()
    ));

    let json = serde_json::to_string(value)?;
    let mut file = fs::File::create(&tmp)?;
    file.write_all(json.as_bytes())?;
    file.sync_all()?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(&tmp, fs::Permissions::from_mode(0o600));
    }
    fs::rename(&tmp, path)?;
    Ok(())
}

fn record_to_index_doc(rec: SkillRecord) -> SkillIndexDocument {
    SkillIndexDocument {
        name: rec.name,
        description: rec.description,
        tags: rec.tags,
        triggers: rec.triggers,
        headings: rec.headings,
        body: rec.body,
        resource_filenames: rec
            .resources
            .into_iter()
            .map(|r| r.relative_path)
            .collect(),
        skill_dir: rec.skill_dir,
        real_skill_dir: rec.real_skill_dir,
        source_root: rec.source_root,
        linked_in: rec.linked_in,
        mtime_ms: rec.mtime_ms,
    }
}

fn build_bm25_index(documents: &[SkillIndexDocument]) -> BM25FInvertedIndex {
    let index_docs: Vec<IndexDocument> = documents
        .iter()
        .enumerate()
        .map(|(idx, doc)| {
            let mut tags_triggers = doc.tags.join(" ");
            if !doc.triggers.is_empty() {
                if !tags_triggers.is_empty() {
                    tags_triggers.push(' ');
                }
                tags_triggers.push_str(&doc.triggers.join(" "));
            }
            IndexDocument {
                id: idx.to_string(),
                primary_name: doc.name.clone(),
                fields: vec![
                    doc.name.clone(),
                    tags_triggers,
                    doc.description.clone(),
                    doc.headings.join(" "),
                    doc.resource_filenames.join(" "),
                    doc.body.clone(),
                ],
            }
        })
        .collect();

    BM25FInvertedIndex::build(skill_field_specs(), &index_docs)
}

/// Computes a deterministic SHA-256 fingerprint over all effective root paths,
/// discovered skill directories, and `SKILL.md` mtimes/sizes.
pub fn compute_skills_fingerprint(roots: &[PathBuf]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(b"anycli-skills-fp-v1\n");
    hasher.update(roots.len().to_le_bytes());

    for root in roots {
        let root_str = root.to_string_lossy();
        hasher.update(root_str.as_bytes());
        hasher.update(b"\n");

        if !root.is_dir() {
            hasher.update(b"missing\n");
            continue;
        }

        let Ok(entries) = fs::read_dir(root) else {
            hasher.update(b"unreadable\n");
            continue;
        };

        let mut children: Vec<PathBuf> = entries
            .filter_map(|e| e.ok().map(|ent| ent.path()))
            .collect();
        children.sort();

        for child in children {
            if !child.is_dir() {
                continue;
            }
            let skill_md = child.join("SKILL.md");
            if !skill_md.is_file() {
                continue;
            }

            hasher.update(child.to_string_lossy().as_bytes());
            hasher.update(b"\0");
            if let Ok(real_dir) = fs::canonicalize(&child) {
                hasher.update(real_dir.to_string_lossy().as_bytes());
            }
            hasher.update(b"\0");
            hasher.update(path_mtime_ms(&child).to_le_bytes());
            hasher.update(path_mtime_ms(&skill_md).to_le_bytes());
            let md_len = fs::metadata(&skill_md).map(|m| m.len()).unwrap_or(0);
            hasher.update(md_len.to_le_bytes());
            hasher.update(b"\n");
        }
    }

    hex::encode(hasher.finalize())
}

fn build_and_persist_cache(
    paths: &AnycliPaths,
    roots: &[PathBuf],
    fingerprint: String,
) -> AnycliResult<(SkillIndexCache, BM25FInvertedIndex)> {
    let records = scan_skill_roots(roots)?;
    let documents: Vec<SkillIndexDocument> = records.into_iter().map(record_to_index_doc).collect();
    let index = build_bm25_index(&documents);

    let cache = SkillIndexCache {
        version: SKILL_INDEX_VERSION,
        updated_at: chrono::Utc::now().to_rfc3339(),
        roots: roots
            .iter()
            .map(|p| p.to_string_lossy().into_owned())
            .collect(),
        fingerprint: fingerprint.clone(),
        documents,
    };

    write_json_atomic(&paths.skills_cache_file, &cache)?;
    let persisted_bm25 = PersistedBm25Index {
        version: SKILL_INDEX_VERSION,
        fingerprint,
        index: index.clone(),
    };
    write_json_atomic(&bm25_cache_file(paths), &persisted_bm25)?;

    Ok((cache, index))
}

/// Forces a full scan and rebuild of the persistent skill index cache.
pub fn rebuild_index(paths: &AnycliPaths, roots: &[PathBuf]) -> AnycliResult<SkillIndexCache> {
    let fingerprint = compute_skills_fingerprint(roots);
    let (cache, _) = build_and_persist_cache(paths, roots, fingerprint)?;
    Ok(cache)
}

/// Loads the cached skill index if the fingerprint matches; otherwise rebuilds and persists it.
pub fn load_or_build_skill_index(
    paths: &AnycliPaths,
    roots: &[PathBuf],
) -> AnycliResult<(SkillIndexCache, BM25FInvertedIndex)> {
    let fingerprint = compute_skills_fingerprint(roots);

    if paths.skills_cache_file.is_file() {
        if let Ok(raw) = fs::read_to_string(&paths.skills_cache_file) {
            if let Ok(cache) = serde_json::from_str::<SkillIndexCache>(&raw) {
                if cache.version == SKILL_INDEX_VERSION && cache.fingerprint == fingerprint {
                    let bm25_path = bm25_cache_file(paths);
                    if bm25_path.is_file() {
                        if let Ok(bm25_raw) = fs::read_to_string(&bm25_path) {
                            if let Ok(persisted) =
                                serde_json::from_str::<PersistedBm25Index>(&bm25_raw)
                            {
                                if persisted.version == SKILL_INDEX_VERSION
                                    && persisted.fingerprint == fingerprint
                                {
                                    return Ok((cache, persisted.index));
                                }
                            }
                        }
                    }

                    let index = build_bm25_index(&cache.documents);
                    let persisted_bm25 = PersistedBm25Index {
                        version: SKILL_INDEX_VERSION,
                        fingerprint,
                        index: index.clone(),
                    };
                    let _ = write_json_atomic(&bm25_path, &persisted_bm25);
                    return Ok((cache, index));
                }
            }
        }
    }

    build_and_persist_cache(paths, roots, fingerprint)
}

/// Searches cached skills using a preloaded `SkillIndexCache` and `BM25FInvertedIndex`.
pub fn search_loaded_index(
    cache: &SkillIndexCache,
    index: &BM25FInvertedIndex,
    query: &str,
    tag: Option<&str>,
    source: Option<&str>,
    limit: usize,
) -> Vec<SkillSearchHit> {
    if limit == 0 || cache.documents.is_empty() {
        return Vec::new();
    }

    let has_filters = tag.is_some_and(|s| !s.trim().is_empty())
        || source.is_some_and(|s| !s.trim().is_empty());

    let query_limit = if has_filters {
        cache.documents.len()
    } else {
        limit
    };

    let raw_hits = index.search(query, query_limit);
    let mut results = Vec::new();

    for hit in raw_hits {
        let Ok(doc_idx) = hit.id.parse::<usize>() else {
            continue;
        };
        let Some(doc) = cache.documents.get(doc_idx) else {
            continue;
        };

        if !matches_skill_filters(
            &doc.tags,
            &doc.source_root,
            &doc.skill_dir,
            &doc.linked_in,
            tag,
            source,
        ) {
            continue;
        }

        results.push(SkillSearchHit {
            name: doc.name.clone(),
            description: doc.description.clone(),
            tags: doc.tags.clone(),
            skill_dir: doc.skill_dir.clone(),
            linked_in: doc.linked_in.clone(),
            resources: doc.resource_filenames.clone(),
            score: hit.score,
            matched_fields: hit.matched_fields,
        });

        if results.len() >= limit {
            break;
        }
    }

    results
}

/// Searches skills across `roots` using the fingerprinted persistent BM25F cache.
pub fn search_skills(
    paths: &AnycliPaths,
    roots: &[PathBuf],
    query: &str,
    tag: Option<&str>,
    source: Option<&str>,
    limit: usize,
) -> AnycliResult<Vec<SkillSearchHit>> {
    if query.trim().is_empty() {
        return Err(AnycliError::validation("Search query cannot be empty"));
    }
    let (cache, index) = load_or_build_skill_index(paths, roots)?;
    Ok(search_loaded_index(&cache, &index, query, tag, source, limit))
}
