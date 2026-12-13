use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use chrono::Utc;
use serde::Deserialize;
use serde_json::Value;

use crate::core::errors::{AnycliError, AnycliResult};
use crate::core::paths::user_home_dir;
use crate::types::mcp::{McpAuthConfig, McpServerConfig, McpTransportType};

#[derive(Debug, Deserialize)]
struct CodexFile {
    #[serde(default)]
    mcp_servers: BTreeMap<String, CodexServerEntry>,
}

#[derive(Debug, Deserialize)]
struct CodexServerEntry {
    #[serde(default)]
    command: Option<String>,
    #[serde(default)]
    args: Option<Vec<String>>,
    #[serde(default)]
    env: Option<BTreeMap<String, String>>,
    #[serde(default)]
    cwd: Option<String>,
    #[serde(default)]
    url: Option<String>,
    #[serde(default)]
    transport: Option<String>,
    #[serde(default)]
    headers: Option<BTreeMap<String, String>>,
    #[serde(default)]
    http_headers: Option<BTreeMap<String, String>>,
    #[serde(default)]
    env_http_headers: Option<BTreeMap<String, String>>,
    #[serde(default)]
    bearer_token_env_var: Option<String>,
    #[serde(default)]
    enabled: Option<bool>,
    #[serde(default)]
    tool_timeout_sec: Option<f64>,
    #[serde(default)]
    startup_timeout_sec: Option<f64>,
    #[serde(default)]
    description: Option<String>,
}

fn default_path_for_source(source: &str) -> AnycliResult<PathBuf> {
    let home = user_home_dir();
    match source {
        "claude-desktop" | "claude_desktop" => {
            #[cfg(target_os = "macos")]
            {
                Ok(home
                    .join("Library")
                    .join("Application Support")
                    .join("Claude")
                    .join("claude_desktop_config.json"))
            }
            #[cfg(not(target_os = "macos"))]
            {
                Ok(home
                    .join(".config")
                    .join("Claude")
                    .join("claude_desktop_config.json"))
            }
        }
        "claude-code" | "claude_code" | "claude" => {
            let primary = home.join(".claude.json");
            if primary.exists() {
                Ok(primary)
            } else {
                let fallback = home.join(".claude").join("settings.json");
                if fallback.exists() {
                    Ok(fallback)
                } else {
                    Ok(primary)
                }
            }
        }
        "codex" => Ok(home.join(".codex").join("config.toml")),
        "cursor" => Ok(home.join(".cursor").join("mcp.json")),
        "gemini" => Ok(home.join(".gemini").join("settings.json")),
        "agy" | "antigravity" => Ok(home.join(".gemini").join("config").join("mcp_config.json")),
        "file" => Err(AnycliError::validation(
            "Source 'file' requires an explicit file path.",
        )),
        other => Err(AnycliError::validation(format!(
            "Unsupported MCP import source '{other}'. Expected one of: claude-desktop, claude-code, codex, cursor, gemini, agy, file."
        ))),
    }
}

fn infer_transport(
    explicit_type: Option<&str>,
    command: Option<&str>,
    url: Option<&str>,
) -> AnycliResult<McpTransportType> {
    if let Some(raw) = explicit_type {
        match raw.trim().to_ascii_lowercase().as_str() {
            "stdio" => return Ok(McpTransportType::Stdio),
            "http" | "streamable-http" | "streamable_http" => return Ok(McpTransportType::Http),
            "sse" => return Ok(McpTransportType::Sse),
            _ => {}
        }
    }
    if command.is_some_and(|c| !c.trim().is_empty()) {
        return Ok(McpTransportType::Stdio);
    }
    if let Some(u) = url.filter(|s| !s.trim().is_empty()) {
        if u.trim_end_matches('/').ends_with("/sse") {
            return Ok(McpTransportType::Sse);
        }
        return Ok(McpTransportType::Http);
    }
    Err(AnycliError::validation(
        "MCP server entry must define either 'command' or 'url'.",
    ))
}

fn parse_codex_toml(raw: &str, now: &str) -> AnycliResult<Vec<McpServerConfig>> {
    let parsed: CodexFile = toml::from_str(raw)
        .map_err(|e| AnycliError::validation(format!("Failed to parse Codex TOML config: {e}")))?;

    let mut servers = Vec::with_capacity(parsed.mcp_servers.len());
    for (name, entry) in parsed.mcp_servers {
        let transport = infer_transport(
            entry.transport.as_deref(),
            entry.command.as_deref(),
            entry.url.as_deref(),
        )?;

        let mut merged_headers = BTreeMap::new();
        if let Some(h) = entry.headers {
            merged_headers.extend(h);
        }
        if let Some(h) = entry.http_headers {
            merged_headers.extend(h);
        }

        let auth = match entry.bearer_token_env_var.filter(|v| !v.trim().is_empty()) {
            Some(env_var) => McpAuthConfig::Bearer {
                token: None,
                token_env: Some(env_var),
            },
            None => McpAuthConfig::None,
        };

        let timeout_ms = entry
            .tool_timeout_sec
            .or(entry.startup_timeout_sec)
            .filter(|secs| *secs > 0.0)
            .map(|secs| (secs * 1000.0) as u64);

        servers.push(McpServerConfig {
            name,
            transport,
            enabled: entry.enabled.unwrap_or(true),
            description: entry.description,
            tags: None,
            command: entry.command,
            args: entry.args,
            env: entry.env,
            cwd: entry.cwd,
            url: entry.url,
            headers: if merged_headers.is_empty() {
                None
            } else {
                Some(merged_headers)
            },
            header_env: entry.env_http_headers,
            auth,
            timeout_ms,
            created_at: now.to_string(),
            updated_at: now.to_string(),
        });
    }

    Ok(servers)
}

fn value_to_string_map(val: Option<&Value>) -> Option<BTreeMap<String, String>> {
    let obj = val?.as_object()?;
    let mut map = BTreeMap::new();
    for (k, v) in obj {
        if let Some(s) = v.as_str() {
            map.insert(k.clone(), s.to_string());
        } else if !v.is_null() {
            map.insert(k.clone(), v.to_string());
        }
    }
    if map.is_empty() {
        None
    } else {
        Some(map)
    }
}

fn parse_json_server_entry(
    name: String,
    obj: &serde_json::Map<String, Value>,
    now: &str,
) -> AnycliResult<McpServerConfig> {
    let explicit_type = obj
        .get("transport")
        .or_else(|| obj.get("type"))
        .and_then(Value::as_str);

    let command = obj
        .get("command")
        .and_then(Value::as_str)
        .map(ToOwned::to_owned);
    let url = obj
        .get("url")
        .or_else(|| obj.get("serverUrl"))
        .or_else(|| obj.get("httpUrl"))
        .and_then(Value::as_str)
        .map(ToOwned::to_owned);

    let transport = infer_transport(explicit_type, command.as_deref(), url.as_deref())?;

    let args = obj.get("args").and_then(Value::as_array).map(|arr| {
        arr.iter()
            .filter_map(|item| item.as_str().map(ToOwned::to_owned))
            .collect::<Vec<_>>()
    });
    let env = value_to_string_map(obj.get("env"));
    let cwd = obj
        .get("cwd")
        .and_then(Value::as_str)
        .map(ToOwned::to_owned);
    let headers = value_to_string_map(obj.get("headers"));
    let header_env = value_to_string_map(obj.get("headerEnv"));

    let enabled = obj
        .get("enabled")
        .and_then(Value::as_bool)
        .unwrap_or_else(|| {
            !obj.get("disabled")
                .and_then(Value::as_bool)
                .unwrap_or(false)
        });

    let timeout_ms = obj
        .get("timeoutMs")
        .or_else(|| obj.get("timeout"))
        .and_then(Value::as_u64);

    let description = obj
        .get("description")
        .and_then(Value::as_str)
        .map(ToOwned::to_owned);
    let tags = obj.get("tags").and_then(Value::as_array).map(|arr| {
        arr.iter()
            .filter_map(|v| v.as_str().map(ToOwned::to_owned))
            .collect::<Vec<_>>()
    });

    let auth = if let Some(auth_val) = obj.get("auth") {
        serde_json::from_value::<McpAuthConfig>(auth_val.clone()).unwrap_or_default()
    } else if let Some(env_var) = obj
        .get("bearerTokenEnv")
        .or_else(|| obj.get("bearer_token_env_var"))
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
    {
        McpAuthConfig::Bearer {
            token: None,
            token_env: Some(env_var.to_string()),
        }
    } else {
        McpAuthConfig::None
    };

    Ok(McpServerConfig {
        name,
        transport,
        enabled,
        description,
        tags,
        command,
        args,
        env,
        cwd,
        url,
        headers,
        header_env,
        auth,
        timeout_ms,
        created_at: now.to_string(),
        updated_at: now.to_string(),
    })
}

fn parse_json_config(raw: &str, now: &str) -> AnycliResult<Vec<McpServerConfig>> {
    let root: Value = serde_json::from_str(raw)
        .map_err(|e| AnycliError::validation(format!("Failed to parse MCP JSON config: {e}")))?;

    if let Some(arr) = root.as_array() {
        let mut servers = Vec::with_capacity(arr.len());
        for item in arr {
            let cfg: McpServerConfig = serde_json::from_value(item.clone()).map_err(|e| {
                AnycliError::validation(format!("Invalid MCP server array entry: {e}"))
            })?;
            servers.push(cfg);
        }
        return Ok(servers);
    }

    let Some(obj) = root.as_object() else {
        return Err(AnycliError::validation(
            "MCP config JSON must be an object or array.",
        ));
    };

    if let Some(arr) = obj.get("servers").and_then(Value::as_array) {
        let mut servers = Vec::with_capacity(arr.len());
        for item in arr {
            let cfg: McpServerConfig = serde_json::from_value(item.clone())
                .map_err(|e| AnycliError::validation(format!("Invalid MCP server entry: {e}")))?;
            servers.push(cfg);
        }
        return Ok(servers);
    }

    let map_val = obj
        .get("mcpServers")
        .or_else(|| obj.get("servers"))
        .or_else(|| obj.get("mcp_servers"))
        .and_then(Value::as_object)
        .ok_or_else(|| {
            AnycliError::validation("MCP config JSON does not contain 'mcpServers' or 'servers'.")
        })?;

    let mut servers = Vec::with_capacity(map_val.len());
    for (name, val) in map_val {
        let entry_obj = val.as_object().ok_or_else(|| {
            AnycliError::validation(format!("MCP server entry '{name}' must be a JSON object."))
        })?;
        servers.push(parse_json_server_entry(name.clone(), entry_obj, now)?);
    }

    Ok(servers)
}

pub fn import_mcp_servers_from_source(
    source: &str,
    explicit_path: Option<&Path>,
) -> AnycliResult<Vec<McpServerConfig>> {
    let normalized = source.trim().to_ascii_lowercase();
    let path = match explicit_path {
        Some(p) => p.to_path_buf(),
        None => default_path_for_source(&normalized)?,
    };

    if !path.exists() {
        return Err(AnycliError::not_found(format!(
            "MCP config file for '{source}' not found at {}.",
            path.display()
        )));
    }

    let raw = fs::read_to_string(&path).map_err(|e| {
        AnycliError::io(format!(
            "Failed to read MCP config at {}: {e}",
            path.display()
        ))
    })?;

    let now = Utc::now().to_rfc3339();
    let is_toml = normalized == "codex"
        || path
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("toml"));

    if is_toml {
        parse_codex_toml(&raw, &now)
    } else {
        parse_json_config(&raw, &now)
    }
}
