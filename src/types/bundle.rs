use serde::{Deserialize, Serialize};
use std::path::PathBuf;

use super::mcp::{McpServerConfig, StoredOAuthCredential};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ScryptParams {
    #[serde(rename = "N")]
    pub n: u32,
    pub r: u32,
    pub p: u32,
    #[serde(rename = "keyLen")]
    pub key_len: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EncryptedBundleEnvelope {
    pub format: String,
    pub version: u32,
    #[serde(rename = "createdAt")]
    pub created_at: String,
    pub kdf: String,
    #[serde(rename = "kdfParams")]
    pub kdf_params: ScryptParams,
    pub cipher: String,
    pub salt: String,
    pub iv: String,
    #[serde(rename = "authTag")]
    pub auth_tag: String,
    pub ciphertext: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BundleSkillFile {
    #[serde(rename = "relativePath")]
    pub relative_path: String,
    #[serde(rename = "contentBase64")]
    pub content_base64: String,
    pub mode: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BundleSkillEntry {
    pub name: String,
    pub files: Vec<BundleSkillFile>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BundlePayload {
    pub version: u32,
    #[serde(rename = "exportedAt")]
    pub exported_at: String,
    #[serde(rename = "anycliVersion")]
    pub anycli_version: String,
    pub servers: Vec<McpServerConfig>,
    pub credentials: Vec<StoredOAuthCredential>,
    pub skills: Vec<BundleSkillEntry>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum BundleScope {
    #[default]
    All,
    Mcps,
    Skills,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum ImportStrategy {
    #[default]
    Merge,
    Overwrite,
    Skip,
}

#[derive(Debug, Clone)]
pub struct ExportOptions {
    pub out_path: PathBuf,
    pub password: String,
    pub include_credentials: bool,
    pub only: BundleScope,
    pub anycli_version: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExportResult {
    #[serde(rename = "outPath")]
    pub out_path: String,
    #[serde(rename = "bytesWritten")]
    pub bytes_written: usize,
    #[serde(rename = "serversCount")]
    pub servers_count: usize,
    #[serde(rename = "credentialsCount")]
    pub credentials_count: usize,
    #[serde(rename = "skillsCount")]
    pub skills_count: usize,
    pub only: BundleScope,
}

#[derive(Debug, Clone)]
pub struct ImportOptions {
    pub bundle_path: PathBuf,
    pub password: String,
    pub only: BundleScope,
    pub strategy: ImportStrategy,
    pub dry_run: bool,
    pub sync_global_skills: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ImportSectionReport {
    pub imported: Vec<String>,
    pub overwritten: Vec<String>,
    pub skipped: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ImportReport {
    #[serde(rename = "dryRun")]
    pub dry_run: bool,
    pub only: BundleScope,
    pub strategy: ImportStrategy,
    pub servers: ImportSectionReport,
    pub credentials: ImportSectionReport,
    pub skills: ImportSectionReport,
    pub warnings: Vec<String>,
}
