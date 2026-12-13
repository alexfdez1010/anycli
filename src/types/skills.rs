use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SkillFrontmatter {
    pub name: String,
    pub description: String,
    #[serde(default)]
    pub tags: Option<Vec<String>>,
    #[serde(default)]
    pub triggers: Option<Vec<String>>,
    #[serde(default)]
    pub version: Option<String>,
    #[serde(default)]
    pub author: Option<String>,
    #[serde(flatten)]
    pub extra: BTreeMap<String, Value>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SkillResourceCategory {
    Scripts,
    References,
    Assets,
    Other,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SkillResourceEntry {
    #[serde(rename = "relativePath")]
    pub relative_path: String,
    pub category: SkillResourceCategory,
    #[serde(rename = "sizeBytes")]
    pub size_bytes: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SkillRecord {
    pub name: String,
    pub description: String,
    pub tags: Vec<String>,
    pub triggers: Vec<String>,
    pub frontmatter: SkillFrontmatter,
    #[serde(rename = "skillDir")]
    pub skill_dir: String,
    #[serde(rename = "realSkillDir")]
    pub real_skill_dir: String,
    #[serde(rename = "skillFile")]
    pub skill_file: String,
    #[serde(rename = "sourceRoot")]
    pub source_root: String,
    #[serde(rename = "linkedIn")]
    pub linked_in: Vec<String>,
    pub headings: Vec<String>,
    #[serde(rename = "lineCount")]
    pub line_count: usize,
    pub body: String,
    pub resources: Vec<SkillResourceEntry>,
    #[serde(rename = "mtimeMs")]
    pub mtime_ms: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SkillSearchHit {
    pub name: String,
    pub description: String,
    pub tags: Vec<String>,
    #[serde(rename = "skillDir")]
    pub skill_dir: String,
    #[serde(rename = "linkedIn")]
    pub linked_in: Vec<String>,
    pub resources: Vec<String>,
    pub score: f64,
    #[serde(rename = "matchedFields")]
    pub matched_fields: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ValidationLevel {
    Error,
    Warning,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SkillValidationIssue {
    pub level: ValidationLevel,
    pub code: String,
    pub message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub file: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SkillValidationResult {
    pub valid: bool,
    #[serde(rename = "skillDir")]
    pub skill_dir: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(rename = "lineCount", skip_serializing_if = "Option::is_none")]
    pub line_count: Option<usize>,
    pub errors: Vec<SkillValidationIssue>,
    pub warnings: Vec<SkillValidationIssue>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SkillIndexDocument {
    pub name: String,
    pub description: String,
    pub tags: Vec<String>,
    pub triggers: Vec<String>,
    pub headings: Vec<String>,
    pub body: String,
    #[serde(rename = "resourceFilenames")]
    pub resource_filenames: Vec<String>,
    #[serde(rename = "skillDir")]
    pub skill_dir: String,
    #[serde(rename = "realSkillDir")]
    pub real_skill_dir: String,
    #[serde(rename = "sourceRoot")]
    pub source_root: String,
    #[serde(rename = "linkedIn")]
    pub linked_in: Vec<String>,
    #[serde(rename = "mtimeMs")]
    pub mtime_ms: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SkillIndexCache {
    pub version: u32,
    #[serde(rename = "updatedAt")]
    pub updated_at: String,
    pub roots: Vec<String>,
    pub fingerprint: String,
    pub documents: Vec<SkillIndexDocument>,
}
