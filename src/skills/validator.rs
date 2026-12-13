use regex::Regex;
use std::fs;
use std::path::Path;
use std::sync::OnceLock;
use walkdir::WalkDir;

use crate::skills::parser::{is_ignored_walk_entry, split_frontmatter, FrontmatterSplitError};
use crate::types::skills::{SkillValidationIssue, SkillValidationResult, ValidationLevel};

fn push_error(
    errors: &mut Vec<SkillValidationIssue>,
    code: &str,
    message: impl Into<String>,
    file: Option<&str>,
) {
    errors.push(SkillValidationIssue {
        level: ValidationLevel::Error,
        code: code.to_string(),
        message: message.into(),
        file: file.map(ToString::to_string),
    });
}

fn push_warning(
    warnings: &mut Vec<SkillValidationIssue>,
    code: &str,
    message: impl Into<String>,
    file: Option<&str>,
) {
    warnings.push(SkillValidationIssue {
        level: ValidationLevel::Warning,
        code: code.to_string(),
        message: message.into(),
        file: file.map(ToString::to_string),
    });
}

fn is_valid_skill_name(name: &str) -> bool {
    if name.is_empty() || name.chars().count() > 64 {
        return false;
    }
    static NAME_RE: OnceLock<Option<Regex>> = OnceLock::new();
    let re = NAME_RE.get_or_init(|| Regex::new(r"^[a-z0-9]+(-[a-z0-9]+)*$").ok());
    re.as_ref().is_some_and(|r| r.is_match(name))
}

fn has_first_or_second_person_phrase(description: &str) -> bool {
    static PERSON_RE: OnceLock<Option<Regex>> = OnceLock::new();
    let re = PERSON_RE.get_or_init(|| {
        Regex::new(r"(?i)\b(i can|i will|i help|you can|use this when you)\b").ok()
    });
    re.as_ref().is_some_and(|r| r.is_match(description))
}

struct ScriptRule {
    code: &'static str,
    description: &'static str,
    regex: Option<Regex>,
}

fn script_security_rules() -> &'static [ScriptRule] {
    static RULES: OnceLock<Vec<ScriptRule>> = OnceLock::new();
    RULES.get_or_init(|| {
        vec![
            ScriptRule {
                code: "SUSPICIOUS_CURL_PIPE_SHELL",
                description: "Script pipes curl output directly into a shell",
                regex: Regex::new(r"(?i)\bcurl\b[^\n|]*\|\s*(?:/\S*/)?(?:sh|bash)\b").ok(),
            },
            ScriptRule {
                code: "SUSPICIOUS_WGET_PIPE_SHELL",
                description: "Script pipes wget output directly into a shell",
                regex: Regex::new(r"(?i)\bwget\b[^\n|]*\|\s*(?:/\S*/)?(?:sh|bash)\b").ok(),
            },
            ScriptRule {
                code: "SUSPICIOUS_EVAL",
                description: "Script invokes dynamic eval(...)",
                regex: Regex::new(r"(?i)\beval\s*\(").ok(),
            },
            ScriptRule {
                code: "HARDCODED_AWS_SECRET",
                description: "Script appears to contain a hardcoded AWS access key",
                regex: Regex::new(r"\b(?:AKIA|ASIA)[0-9A-Z]{16}\b").ok(),
            },
            ScriptRule {
                code: "HARDCODED_OPENAI_KEY",
                description: "Script appears to contain a hardcoded OpenAI API key",
                regex: Regex::new(r"\bsk-(?:proj-)?[A-Za-z0-9_-]{20,}\b").ok(),
            },
            ScriptRule {
                code: "HARDCODED_GITHUB_TOKEN",
                description: "Script appears to contain a hardcoded GitHub token",
                regex: Regex::new(
                    r"\b(?:gh[pousr]_[A-Za-z0-9]{20,}|github_pat_[A-Za-z0-9_]{20,})\b",
                )
                .ok(),
            },
        ]
    })
}

fn folder_name_for_skill(skill_dir: &Path) -> Option<String> {
    if let Some(name) = skill_dir.file_name() {
        let s = name.to_string_lossy().trim().to_string();
        if !s.is_empty() && s != "." && s != ".." {
            return Some(s);
        }
    }
    fs::canonicalize(skill_dir)
        .ok()
        .and_then(|p| p.file_name().map(|n| n.to_string_lossy().into_owned()))
}

fn check_references_depth(skill_dir: &Path, warnings: &mut Vec<SkillValidationIssue>) {
    let refs_dir = skill_dir.join("references");
    if !refs_dir.is_dir() {
        return;
    }

    let walker = WalkDir::new(&refs_dir)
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
        let Ok(rel_to_refs) = entry.path().strip_prefix(&refs_dir) else {
            continue;
        };
        let depth = rel_to_refs.components().count();
        if depth > 1 && entry.file_type().is_file() {
            let rel_to_skill = entry
                .path()
                .strip_prefix(skill_dir)
                .map(|p| p.to_string_lossy().replace('\\', "/"))
                .unwrap_or_else(|_| entry.path().to_string_lossy().into_owned());
            push_warning(
                warnings,
                "REFERENCES_TOO_DEEP",
                format!(
                    "Reference file '{rel_to_skill}' is nested deeper than 1 level under references/"
                ),
                Some(&rel_to_skill),
            );
        }
    }
}

fn check_scripts_security(skill_dir: &Path, warnings: &mut Vec<SkillValidationIssue>) {
    let scripts_dir = skill_dir.join("scripts");
    if !scripts_dir.is_dir() {
        return;
    }

    let walker = WalkDir::new(&scripts_dir)
        .follow_links(false)
        .sort_by_file_name()
        .into_iter()
        .filter_entry(|e| !is_ignored_walk_entry(e));

    for entry_res in walker {
        let Ok(entry) = entry_res else {
            continue;
        };
        if !entry.file_type().is_file() {
            continue;
        }
        let Ok(bytes) = fs::read(entry.path()) else {
            continue;
        };
        let content = String::from_utf8_lossy(&bytes);
        let rel_to_skill = entry
            .path()
            .strip_prefix(skill_dir)
            .map(|p| p.to_string_lossy().replace('\\', "/"))
            .unwrap_or_else(|_| entry.path().to_string_lossy().into_owned());

        for rule in script_security_rules() {
            if rule.regex.as_ref().is_some_and(|re| re.is_match(&content)) {
                push_warning(
                    warnings,
                    rule.code,
                    format!("{}: {}", rule.description, rel_to_skill),
                    Some(&rel_to_skill),
                );
            }
        }
    }
}

/// Validates a skill directory against formatting, naming, length, nesting, and script safety rules.
pub fn validate_skill_dir(skill_dir: &Path) -> SkillValidationResult {
    let mut errors = Vec::new();
    let mut warnings = Vec::new();
    let mut parsed_name: Option<String> = None;
    let skill_dir_str = skill_dir.to_string_lossy().into_owned();

    if !skill_dir.is_dir() {
        push_error(
            &mut errors,
            "SKILL_DIR_NOT_FOUND",
            format!("Skill directory does not exist: {}", skill_dir.display()),
            None,
        );
        return SkillValidationResult {
            valid: false,
            skill_dir: skill_dir_str,
            name: None,
            line_count: None,
            errors,
            warnings,
        };
    }

    let skill_file = skill_dir.join("SKILL.md");
    if !skill_file.is_file() {
        push_error(
            &mut errors,
            "MISSING_SKILL_MD",
            format!("Missing SKILL.md in {}", skill_dir.display()),
            Some("SKILL.md"),
        );
        return SkillValidationResult {
            valid: false,
            skill_dir: skill_dir_str,
            name: None,
            line_count: None,
            errors,
            warnings,
        };
    }

    let raw = match fs::read_to_string(&skill_file) {
        Ok(text) => text,
        Err(err) => {
            push_error(
                &mut errors,
                "UNREADABLE_SKILL_MD",
                format!("Failed to read SKILL.md: {err}"),
                Some("SKILL.md"),
            );
            return SkillValidationResult {
                valid: false,
                skill_dir: skill_dir_str,
                name: None,
                line_count: None,
                errors,
                warnings,
            };
        }
    };

    let count = raw.lines().count();
    let line_count = Some(count);
    if count > 500 {
        push_warning(
            &mut warnings,
            "SKILL_MD_TOO_LONG",
            format!("SKILL.md has {count} lines (recommended maximum is 500 lines)"),
            Some("SKILL.md"),
        );
    }

    match split_frontmatter(&raw) {
        Err(FrontmatterSplitError::MissingOpeningDelimiter) => {
            push_error(
                &mut errors,
                "MISSING_FRONTMATTER",
                "SKILL.md must begin with YAML frontmatter delimited by ---",
                Some("SKILL.md"),
            );
        }
        Err(FrontmatterSplitError::MissingClosingDelimiter) => {
            push_error(
                &mut errors,
                "INVALID_FRONTMATTER",
                "YAML frontmatter in SKILL.md is missing a closing --- delimiter",
                Some("SKILL.md"),
            );
        }
        Ok((yaml_str, _body)) => match serde_yaml::from_str::<serde_yaml::Value>(&yaml_str) {
            Err(err) => {
                push_error(
                    &mut errors,
                    "INVALID_FRONTMATTER",
                    format!("Invalid YAML frontmatter in SKILL.md: {err}"),
                    Some("SKILL.md"),
                );
            }
            Ok(yaml_val) => {
                let mapping = yaml_val.as_mapping();
                if mapping.is_none() {
                    push_error(
                        &mut errors,
                        "INVALID_FRONTMATTER",
                        "YAML frontmatter in SKILL.md must be a mapping/object",
                        Some("SKILL.md"),
                    );
                }

                if let Some(map) = mapping {
                    let raw_name = map
                        .get(serde_yaml::Value::String("name".to_string()))
                        .and_then(|v| v.as_str())
                        .map(str::trim);

                    match raw_name {
                        None | Some("") => {
                            push_error(
                                &mut errors,
                                "INVALID_NAME",
                                "Frontmatter 'name' is required and must be a non-empty string",
                                Some("SKILL.md"),
                            );
                        }
                        Some(name) => {
                            parsed_name = Some(name.to_string());
                            if !is_valid_skill_name(name) {
                                push_error(
                                    &mut errors,
                                    "INVALID_NAME",
                                    format!(
                                        "Skill name '{name}' must be <= 64 chars and match ^[a-z0-9]+(-[a-z0-9]+)*$"
                                    ),
                                    Some("SKILL.md"),
                                );
                            }
                            if let Some(folder) = folder_name_for_skill(skill_dir) {
                                if name != folder {
                                    push_error(
                                        &mut errors,
                                        "NAME_FOLDER_MISMATCH",
                                        format!(
                                            "Skill name '{name}' must match folder name '{folder}'"
                                        ),
                                        Some("SKILL.md"),
                                    );
                                }
                            }
                        }
                    }

                    let raw_desc = map
                        .get(serde_yaml::Value::String("description".to_string()))
                        .and_then(|v| v.as_str())
                        .map(str::trim);

                    match raw_desc {
                        None | Some("") => {
                            push_error(
                                &mut errors,
                                "MISSING_DESCRIPTION",
                                "Frontmatter 'description' is required and must be non-empty",
                                Some("SKILL.md"),
                            );
                        }
                        Some(desc) => {
                            let char_len = desc.chars().count();
                            if char_len > 1024 {
                                push_error(
                                    &mut errors,
                                    "DESCRIPTION_TOO_LONG",
                                    format!(
                                        "Frontmatter 'description' has {char_len} characters (maximum is 1024)"
                                    ),
                                    Some("SKILL.md"),
                                );
                            }
                            if has_first_or_second_person_phrase(desc) {
                                push_warning(
                                    &mut warnings,
                                    "DESCRIPTION_PERSON",
                                    "Skill description should use third-person phrasing rather than 'I can/will/help' or 'You can/Use this when you'",
                                    Some("SKILL.md"),
                                );
                            }
                        }
                    }
                }
            }
        },
    }

    check_references_depth(skill_dir, &mut warnings);
    check_scripts_security(skill_dir, &mut warnings);

    SkillValidationResult {
        valid: errors.is_empty(),
        skill_dir: skill_dir_str,
        name: parsed_name,
        line_count,
        errors,
        warnings,
    }
}
