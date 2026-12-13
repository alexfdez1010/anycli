use std::collections::{BTreeMap, HashMap};
use std::process::Stdio;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Duration;

use futures_util::StreamExt;
use reqwest::header::{HeaderMap, HeaderName, HeaderValue, ACCEPT, AUTHORIZATION, CONTENT_TYPE};
use serde_json::{json, Value};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, ChildStdin, Command};
use tokio::sync::{oneshot, Mutex};
use tokio::task::JoinHandle;
use url::Url;

use crate::core::errors::{AnycliError, AnycliResult};
use crate::core::paths::AnycliPaths;
use crate::mcp::oauth::{
    ensure_valid_oauth_token, refresh_token_locked_with_hint, validate_http_url,
};
use crate::mcp::store::CredentialStore;
use crate::types::mcp::{
    CachedPrompt, CachedResource, CachedTool, McpAuthConfig, McpServerConfig, McpTransportType,
    ServerInfoSummary,
};

const DEFAULT_TIMEOUT_MS: u64 = 30_000;
const MCP_PROTOCOL_VERSION: &str = "2025-03-26";

type PendingMap = Arc<Mutex<HashMap<u64, oneshot::Sender<AnycliResult<Value>>>>>;

#[derive(Debug, Default)]
struct SseEvent {
    event: Option<String>,
    data_lines: Vec<String>,
}

#[derive(Debug, Default)]
struct SseParser {
    buffer: Vec<u8>,
    current: SseEvent,
}

impl SseParser {
    fn push_bytes(&mut self, chunk: &[u8]) -> Vec<(String, String)> {
        self.buffer.extend_from_slice(chunk);
        let mut events = Vec::new();

        while let Some(pos) = self.buffer.iter().position(|&b| b == b'\n') {
            let mut line_bytes = self.buffer.drain(..=pos).collect::<Vec<u8>>();
            if line_bytes.last() == Some(&b'\n') {
                line_bytes.pop();
            }
            if line_bytes.last() == Some(&b'\r') {
                line_bytes.pop();
            }
            let line = String::from_utf8_lossy(&line_bytes).into_owned();
            if let Some(ev) = self.process_line(&line) {
                events.push(ev);
            }
        }

        events
    }

    fn finish(&mut self) -> Vec<(String, String)> {
        let mut events = Vec::new();
        if !self.buffer.is_empty() {
            let mut line_bytes = std::mem::take(&mut self.buffer);
            if line_bytes.last() == Some(&b'\r') {
                line_bytes.pop();
            }
            let line = String::from_utf8_lossy(&line_bytes).into_owned();
            if let Some(ev) = self.process_line(&line) {
                events.push(ev);
            }
        }
        if !self.current.data_lines.is_empty() || self.current.event.is_some() {
            if let Some(ev) = self.flush_current() {
                events.push(ev);
            }
        }
        events
    }

    fn process_line(&mut self, line: &str) -> Option<(String, String)> {
        if line.is_empty() {
            return self.flush_current();
        }
        if line.starts_with(':') {
            return None;
        }
        let (field, value) = match line.split_once(':') {
            Some((f, v)) => (f, v.strip_prefix(' ').unwrap_or(v)),
            None => (line, ""),
        };
        match field {
            "event" => {
                self.current.event = Some(value.to_string());
            }
            "data" => {
                self.current.data_lines.push(value.to_string());
            }
            _ => {}
        }
        None
    }

    fn flush_current(&mut self) -> Option<(String, String)> {
        if self.current.data_lines.is_empty() && self.current.event.is_none() {
            return None;
        }
        let event = self
            .current
            .event
            .take()
            .unwrap_or_else(|| "message".to_string());
        let data = std::mem::take(&mut self.current.data_lines).join("\n");
        if data.is_empty() {
            None
        } else {
            Some((event, data))
        }
    }
}

struct StdioState {
    stdin: Arc<Mutex<ChildStdin>>,
    child: Arc<Mutex<Option<Child>>>,
    pending: PendingMap,
    reader_task: Mutex<Option<JoinHandle<()>>>,
}

struct HttpState {
    url: Url,
    http_client: reqwest::Client,
    paths: AnycliPaths,
    creds: CredentialStore,
    server: McpServerConfig,
    session_id: Arc<Mutex<Option<String>>>,
}

struct SseState {
    post_url: Url,
    http_client: reqwest::Client,
    paths: AnycliPaths,
    creds: CredentialStore,
    server: McpServerConfig,
    pending: PendingMap,
    stream_task: Mutex<Option<JoinHandle<()>>>,
}

enum TransportInner {
    Stdio(StdioState),
    Http(HttpState),
    Sse(SseState),
}

pub struct McpClient {
    transport: TransportInner,
    next_id: AtomicU64,
    timeout: Duration,
    server_info: Option<ServerInfoSummary>,
}

fn jsonrpc_error_to_anycli(err_obj: &Value) -> AnycliError {
    let code = err_obj
        .get("code")
        .and_then(Value::as_i64)
        .unwrap_or(-32000);
    let message = err_obj
        .get("message")
        .and_then(Value::as_str)
        .unwrap_or("MCP JSON-RPC error");
    let mut err = if code == -32602 {
        AnycliError::validation(format!("MCP invalid parameters ({code}): {message}"))
    } else {
        AnycliError::connection(format!("MCP error ({code}): {message}"))
    };
    err = err.with_details(json!({
        "jsonrpcCode": code,
        "data": err_obj.get("data").cloned().unwrap_or(Value::Null),
    }));
    err
}

fn extract_jsonrpc_response(payload: &Value, expected_id: u64) -> Option<AnycliResult<Value>> {
    let obj = payload.as_object()?;
    let id_val = obj.get("id")?;
    let matches_id = id_val.as_u64() == Some(expected_id)
        || id_val.as_str().and_then(|s| s.parse::<u64>().ok()) == Some(expected_id);
    if !matches_id {
        return None;
    }

    if let Some(err_obj) = obj.get("error") {
        if !err_obj.is_null() {
            return Some(Err(jsonrpc_error_to_anycli(err_obj)));
        }
    }
    Some(Ok(obj.get("result").cloned().unwrap_or(Value::Null)))
}

fn build_custom_headers(server: &McpServerConfig) -> AnycliResult<HeaderMap> {
    let mut headers = HeaderMap::new();
    let mut merged: BTreeMap<String, String> = BTreeMap::new();

    if let Some(static_headers) = &server.headers {
        for (k, v) in static_headers {
            merged.insert(k.clone(), v.clone());
        }
    }
    if let Some(header_env) = &server.header_env {
        for (header_name, env_var) in header_env {
            let val = std::env::var(env_var).map_err(|_| {
                AnycliError::auth_required(format!(
                    "Missing environment variable '{env_var}' required for header '{header_name}' on server '{}'.",
                    server.name
                ))
                .with_hint(format!("Export {env_var} in your environment and retry."))
            })?;
            merged.insert(header_name.clone(), val);
        }
    }

    for (k, v) in merged {
        let name = HeaderName::from_bytes(k.as_bytes())
            .map_err(|e| AnycliError::validation(format!("Invalid HTTP header name '{k}': {e}")))?;
        let value = HeaderValue::from_str(&v).map_err(|e| {
            AnycliError::validation(format!("Invalid HTTP header value for '{k}': {e}"))
        })?;
        headers.insert(name, value);
    }

    Ok(headers)
}

async fn resolve_auth_header(
    paths: &AnycliPaths,
    creds: &CredentialStore,
    server: &McpServerConfig,
    http_client: &reqwest::Client,
) -> AnycliResult<Option<HeaderValue>> {
    let token = match &server.auth {
        McpAuthConfig::None => {
            if creds.get(&server.name)?.is_some() {
                ensure_valid_oauth_token(paths, creds, server, http_client).await?
            } else {
                return Ok(None);
            }
        }
        McpAuthConfig::Bearer { token, token_env } => {
            if let Some(raw) = token.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                raw.to_string()
            } else if let Some(env_name) = token_env {
                std::env::var(env_name)
                    .ok()
                    .map(|v| v.trim().to_string())
                    .filter(|v| !v.is_empty())
                    .ok_or_else(|| {
                        AnycliError::auth_required(format!(
                            "Missing bearer token environment variable '{env_name}' for server '{}'.",
                            server.name
                        ))
                        .with_hint(format!("Export {env_name} and retry."))
                    })?
            } else {
                return Err(AnycliError::auth_required(format!(
                    "Server '{}' is configured with bearer auth but no token is set.",
                    server.name
                )));
            }
        }
        McpAuthConfig::Oauth { .. } => {
            ensure_valid_oauth_token(paths, creds, server, http_client).await?
        }
    };

    let header_val = HeaderValue::from_str(&format!("Bearer {token}"))
        .map_err(|e| AnycliError::validation(format!("Invalid bearer token header: {e}")))?;
    Ok(Some(header_val))
}

fn auth_required_401_error(server: &McpServerConfig, detail: &str) -> AnycliError {
    let mut err = AnycliError::auth_required(format!(
        "MCP server '{}' rejected authentication (401 Unauthorized){}",
        server.name,
        if detail.is_empty() {
            String::new()
        } else {
            format!(": {detail}")
        }
    ));
    if matches!(
        server.auth,
        McpAuthConfig::Oauth { .. } | McpAuthConfig::None
    ) {
        err = err.with_hint(format!("Run: anycli mcp login {}", server.name));
    }
    err
}

async fn try_refresh_after_401(
    paths: &AnycliPaths,
    creds: &CredentialStore,
    server: &McpServerConfig,
    http_client: &reqwest::Client,
    rejected_auth_header: Option<&HeaderValue>,
) -> AnycliResult<Option<HeaderValue>> {
    if !matches!(
        server.auth,
        McpAuthConfig::Oauth { .. } | McpAuthConfig::None
    ) {
        return Ok(None);
    }
    let has_refresh = creds
        .get(&server.name)?
        .and_then(|c| c.refresh_token)
        .is_some_and(|t| !t.trim().is_empty());
    if !has_refresh {
        return Err(auth_required_401_error(
            server,
            "no refresh token available",
        ));
    }
    let rejected_token = rejected_auth_header
        .and_then(|h| h.to_str().ok())
        .and_then(|s| s.strip_prefix("Bearer "))
        .map(str::trim);
    let refreshed =
        refresh_token_locked_with_hint(paths, creds, server, http_client, rejected_token).await?;
    let val = HeaderValue::from_str(&format!("Bearer {}", refreshed.access_token))
        .map_err(|e| AnycliError::validation(format!("Invalid refreshed token header: {e}")))?;
    Ok(Some(val))
}

impl McpClient {
    pub async fn connect(
        paths: &AnycliPaths,
        creds: &CredentialStore,
        server: &McpServerConfig,
        timeout_ms: Option<u64>,
    ) -> AnycliResult<Self> {
        let effective_timeout_ms = timeout_ms
            .or(server.timeout_ms)
            .unwrap_or(DEFAULT_TIMEOUT_MS);
        let timeout = Duration::from_millis(effective_timeout_ms.max(100));

        let client = match server.transport {
            McpTransportType::Stdio => {
                let mut c = Self::connect_stdio(server, timeout).await?;
                c.perform_initialize().await?;
                c
            }
            McpTransportType::Http => {
                Self::connect_http_or_fallback(paths, creds, server, timeout).await?
            }
            McpTransportType::Sse => {
                let mut c = Self::connect_sse(paths, creds, server, timeout).await?;
                c.perform_initialize().await?;
                c
            }
        };

        Ok(client)
    }

    async fn perform_initialize(&mut self) -> AnycliResult<()> {
        let init_result = self
            .request(
                "initialize",
                json!({
                    "protocolVersion": MCP_PROTOCOL_VERSION,
                    "capabilities": {},
                    "clientInfo": {
                        "name": "anycli",
                        "version": env!("CARGO_PKG_VERSION")
                    }
                }),
            )
            .await?;

        self.apply_server_info(&init_result);

        let _ = self.notify("notifications/initialized", json!({})).await;
        Ok(())
    }

    fn apply_server_info(&mut self, init_result: &Value) {
        if let Some(info) = init_result.get("serverInfo") {
            let name = info
                .get("name")
                .and_then(Value::as_str)
                .map(ToOwned::to_owned);
            let version = info
                .get("version")
                .and_then(Value::as_str)
                .map(ToOwned::to_owned);
            if name.is_some() || version.is_some() {
                self.server_info = Some(ServerInfoSummary { name, version });
            }
        }
    }

    async fn connect_stdio(server: &McpServerConfig, timeout: Duration) -> AnycliResult<Self> {
        let command = server
            .command
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| {
                AnycliError::validation(format!(
                    "Stdio server '{}' is missing a 'command'.",
                    server.name
                ))
            })?;

        let mut cmd = Command::new(command);
        if let Some(args) = &server.args {
            cmd.args(args);
        }
        if let Some(cwd) = server
            .cwd
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            cmd.current_dir(cwd);
        }
        if let Some(env_map) = &server.env {
            cmd.envs(env_map);
        }
        cmd.stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true);

        let mut child = cmd.spawn().map_err(|e| {
            AnycliError::connection(format!(
                "Failed to spawn stdio MCP server '{}' ({command}): {e}",
                server.name
            ))
        })?;

        let stdin = child.stdin.take().ok_or_else(|| {
            AnycliError::connection(format!(
                "Failed to open stdin for stdio MCP server '{}'.",
                server.name
            ))
        })?;
        let stdout = child.stdout.take().ok_or_else(|| {
            AnycliError::connection(format!(
                "Failed to open stdout for stdio MCP server '{}'.",
                server.name
            ))
        })?;

        let pending: PendingMap = Arc::new(Mutex::new(HashMap::new()));
        let pending_reader = Arc::clone(&pending);
        let server_name = server.name.clone();

        let reader_task = tokio::spawn(async move {
            let mut lines = BufReader::new(stdout).lines();
            while let Ok(Some(line)) = lines.next_line().await {
                let trimmed = line.trim();
                if trimmed.is_empty() {
                    continue;
                }
                let Ok(value) = serde_json::from_str::<Value>(trimmed) else {
                    continue;
                };
                let Some(id_val) = value.get("id") else {
                    continue;
                };
                let Some(id) = id_val
                    .as_u64()
                    .or_else(|| id_val.as_str().and_then(|s| s.parse::<u64>().ok()))
                else {
                    continue;
                };
                if let Some(tx) = pending_reader.lock().await.remove(&id) {
                    if let Some(res) = extract_jsonrpc_response(&value, id) {
                        let _ = tx.send(res);
                    }
                }
            }
            let mut guard = pending_reader.lock().await;
            for (_, tx) in guard.drain() {
                let _ = tx.send(Err(AnycliError::connection(format!(
                    "Stdio MCP server '{server_name}' closed stdout unexpectedly."
                ))));
            }
        });

        Ok(Self {
            transport: TransportInner::Stdio(StdioState {
                stdin: Arc::new(Mutex::new(stdin)),
                child: Arc::new(Mutex::new(Some(child))),
                pending,
                reader_task: Mutex::new(Some(reader_task)),
            }),
            next_id: AtomicU64::new(1),
            timeout,
            server_info: None,
        })
    }

    async fn connect_http_or_fallback(
        paths: &AnycliPaths,
        creds: &CredentialStore,
        server: &McpServerConfig,
        timeout: Duration,
    ) -> AnycliResult<Self> {
        let raw_url = server.url.as_deref().ok_or_else(|| {
            AnycliError::validation(format!("HTTP server '{}' is missing a 'url'.", server.name))
        })?;
        let url = validate_http_url(raw_url, "MCP server")?;
        let http_client = reqwest::Client::builder()
            .timeout(timeout)
            .build()
            .map_err(|e| AnycliError::internal(format!("Failed to build HTTP client: {e}")))?;

        let http_state = HttpState {
            url,
            http_client,
            paths: paths.clone(),
            creds: creds.clone(),
            server: server.clone(),
            session_id: Arc::new(Mutex::new(None)),
        };

        let mut client = Self {
            transport: TransportInner::Http(http_state),
            next_id: AtomicU64::new(1),
            timeout,
            server_info: None,
        };

        // Probe with `initialize` directly; if Streamable HTTP returns 404 or 405, fall back to Legacy SSE.
        let init_id = client.next_id.fetch_add(1, Ordering::Relaxed);
        let init_payload = json!({
            "jsonrpc": "2.0",
            "id": init_id,
            "method": "initialize",
            "params": {
                "protocolVersion": MCP_PROTOCOL_VERSION,
                "capabilities": {},
                "clientInfo": {
                    "name": "anycli",
                    "version": env!("CARGO_PKG_VERSION")
                }
            }
        });

        match client.send_http_raw(&init_payload, Some(init_id)).await {
            Ok((status, result)) => {
                if status == reqwest::StatusCode::NOT_FOUND
                    || status == reqwest::StatusCode::METHOD_NOT_ALLOWED
                {
                    let mut sse_client = Self::connect_sse(paths, creds, server, timeout).await?;
                    sse_client.perform_initialize().await?;
                    return Ok(sse_client);
                }
                let init_result = result?;
                client.apply_server_info(&init_result);
                let _ = client.notify("notifications/initialized", json!({})).await;
                Ok(client)
            }
            Err(err) => Err(err),
        }
    }

    async fn connect_sse(
        paths: &AnycliPaths,
        creds: &CredentialStore,
        server: &McpServerConfig,
        timeout: Duration,
    ) -> AnycliResult<Self> {
        let raw_url = server.url.as_deref().ok_or_else(|| {
            AnycliError::validation(format!("SSE server '{}' is missing a 'url'.", server.name))
        })?;
        let base_url = validate_http_url(raw_url, "MCP SSE server")?;
        let http_client = reqwest::Client::builder()
            .build()
            .map_err(|e| AnycliError::internal(format!("Failed to build HTTP client: {e}")))?;

        let custom_headers = build_custom_headers(server)?;
        let auth_header = resolve_auth_header(paths, creds, server, &http_client).await?;

        let resp = {
            let mut req = http_client
                .get(base_url.clone())
                .headers(custom_headers.clone())
                .header(ACCEPT, "text/event-stream");
            if let Some(auth) = &auth_header {
                req = req.header(AUTHORIZATION, auth.clone());
            }

            let candidate = tokio::time::timeout(timeout, req.send())
                .await
                .map_err(|_| {
                    AnycliError::connection(format!(
                        "Timed out connecting to SSE server '{}'.",
                        server.name
                    ))
                })?
                .map_err(|e| {
                    AnycliError::connection(format!(
                        "Failed to connect to SSE server '{}': {e}",
                        server.name
                    ))
                })?;

            if candidate.status() == reqwest::StatusCode::UNAUTHORIZED {
                if let Some(new_auth) =
                    try_refresh_after_401(paths, creds, server, &http_client, auth_header.as_ref())
                        .await?
                {
                    let retry_req = http_client
                        .get(base_url.clone())
                        .headers(custom_headers.clone())
                        .header(ACCEPT, "text/event-stream")
                        .header(AUTHORIZATION, new_auth);
                    let retry_resp = tokio::time::timeout(timeout, retry_req.send())
                        .await
                        .map_err(|_| {
                            AnycliError::connection(format!(
                                "Timed out connecting to SSE server '{}'.",
                                server.name
                            ))
                        })?
                        .map_err(|e| {
                            AnycliError::connection(format!(
                                "Failed to connect to SSE server '{}': {e}",
                                server.name
                            ))
                        })?;
                    if retry_resp.status() == reqwest::StatusCode::UNAUTHORIZED {
                        return Err(auth_required_401_error(server, ""));
                    }
                    retry_resp
                } else {
                    return Err(auth_required_401_error(server, ""));
                }
            } else {
                candidate
            }
        };

        if !resp.status().is_success() {
            let status = resp.status();
            let body = resp.text().await.unwrap_or_default();
            return Err(AnycliError::connection(format!(
                "SSE server '{}' returned HTTP {status}: {body}",
                server.name
            )));
        }

        let mut byte_stream = resp.bytes_stream();
        let mut parser = SseParser::default();
        let (endpoint_tx, endpoint_rx) = oneshot::channel::<AnycliResult<Url>>();
        let mut endpoint_tx = Some(endpoint_tx);
        let pending: PendingMap = Arc::new(Mutex::new(HashMap::new()));
        let pending_reader = Arc::clone(&pending);
        let base_for_task = base_url.clone();
        let server_name = server.name.clone();

        let stream_task = tokio::spawn(async move {
            while let Some(next_chunk) = byte_stream.next().await {
                match next_chunk {
                    Ok(bytes) => {
                        for (event, data) in parser.push_bytes(&bytes) {
                            if event == "endpoint" {
                                if let Some(tx) = endpoint_tx.take() {
                                    let resolved = base_for_task
                                        .join(data.trim())
                                        .and_then(|u| {
                                            validate_http_url(u.as_str(), "SSE endpoint").map_err(
                                                |_| url::ParseError::RelativeUrlWithoutBase,
                                            )
                                        })
                                        .map_err(|e| {
                                            AnycliError::connection(format!(
                                                "Invalid SSE endpoint '{data}': {e}"
                                            ))
                                        });
                                    let _ = tx.send(resolved);
                                }
                                continue;
                            }
                            if let Ok(value) = serde_json::from_str::<Value>(&data) {
                                if let Some(id_val) = value.get("id") {
                                    if let Some(id) = id_val.as_u64().or_else(|| {
                                        id_val.as_str().and_then(|s| s.parse::<u64>().ok())
                                    }) {
                                        if let Some(tx) = pending_reader.lock().await.remove(&id) {
                                            if let Some(res) = extract_jsonrpc_response(&value, id)
                                            {
                                                let _ = tx.send(res);
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                    Err(err) => {
                        if let Some(tx) = endpoint_tx.take() {
                            let _ = tx.send(Err(AnycliError::connection(format!(
                                "SSE stream failed for '{server_name}': {err}"
                            ))));
                        }
                        break;
                    }
                }
            }

            if let Some(tx) = endpoint_tx.take() {
                let _ = tx.send(Err(AnycliError::connection(format!(
                    "SSE stream for '{server_name}' closed before emitting endpoint event."
                ))));
            }
            let mut guard = pending_reader.lock().await;
            for (_, tx) in guard.drain() {
                let _ = tx.send(Err(AnycliError::connection(format!(
                    "SSE stream closed for '{server_name}'."
                ))));
            }
        });

        let post_url = tokio::time::timeout(timeout, endpoint_rx)
            .await
            .map_err(|_| {
                AnycliError::connection(format!(
                    "Timed out waiting for SSE endpoint event from '{}'.",
                    server.name
                ))
            })?
            .map_err(|_| {
                AnycliError::connection(format!(
                    "SSE stream closed before emitting endpoint event for '{}'.",
                    server.name
                ))
            })??;

        Ok(Self {
            transport: TransportInner::Sse(SseState {
                post_url,
                http_client,
                paths: paths.clone(),
                creds: creds.clone(),
                server: server.clone(),
                pending,
                stream_task: Mutex::new(Some(stream_task)),
            }),
            next_id: AtomicU64::new(1),
            timeout,
            server_info: None,
        })
    }

    /// Connects an HTTP client and performs `initialize` via `connect_http_or_fallback`.
    /// Note: `connect_http_or_fallback` already performs `initialize` to allow 404/405 SSE fallback;
    /// `connect()` handles avoiding double-initialize for HTTP.
    pub fn server_info(&self) -> Option<&ServerInfoSummary> {
        self.server_info.as_ref()
    }

    async fn list_paginated<T: serde::de::DeserializeOwned>(
        &self,
        method: &str,
        field: &str,
    ) -> AnycliResult<Vec<T>> {
        let mut all = Vec::new();
        let mut cursor: Option<String> = None;

        loop {
            let params = match &cursor {
                Some(c) => json!({ "cursor": c }),
                None => json!({}),
            };
            let result = self.request(method, params).await?;
            let items_val = result
                .get(field)
                .cloned()
                .unwrap_or_else(|| Value::Array(Vec::new()));
            let page: Vec<T> = serde_json::from_value(items_val)?;
            all.extend(page);

            cursor = result
                .get("nextCursor")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(ToOwned::to_owned);
            if cursor.is_none() {
                break;
            }
        }

        Ok(all)
    }

    pub async fn list_tools(&self) -> AnycliResult<Vec<CachedTool>> {
        self.list_paginated("tools/list", "tools").await
    }

    pub async fn call_tool(&self, name: &str, args: Value) -> AnycliResult<Value> {
        let arguments = if args.is_null() { json!({}) } else { args };
        self.request(
            "tools/call",
            json!({
                "name": name,
                "arguments": arguments,
            }),
        )
        .await
    }

    pub async fn list_resources(&self) -> AnycliResult<Vec<CachedResource>> {
        self.list_paginated("resources/list", "resources").await
    }

    pub async fn read_resource(&self, uri: &str) -> AnycliResult<Value> {
        self.request("resources/read", json!({ "uri": uri })).await
    }

    pub async fn list_prompts(&self) -> AnycliResult<Vec<CachedPrompt>> {
        self.list_paginated("prompts/list", "prompts").await
    }

    pub async fn get_prompt(&self, name: &str, args: Option<Value>) -> AnycliResult<Value> {
        let mut params = serde_json::Map::new();
        params.insert("name".to_string(), Value::String(name.to_string()));
        if let Some(a) = args.filter(|v| !v.is_null()) {
            params.insert("arguments".to_string(), a);
        }
        self.request("prompts/get", Value::Object(params)).await
    }

    pub async fn close(&self) -> AnycliResult<()> {
        match &self.transport {
            TransportInner::Stdio(stdio) => {
                if let Some(handle) = stdio.reader_task.lock().await.take() {
                    handle.abort();
                }
                if let Some(mut child) = stdio.child.lock().await.take() {
                    let _ = child.kill().await;
                    let _ = child.wait().await;
                }
            }
            TransportInner::Http(http) => {
                let sid = http.session_id.lock().await.take();
                if let Some(session_id) = sid {
                    let custom_headers = build_custom_headers(&http.server).unwrap_or_default();
                    let auth_header = resolve_auth_header(
                        &http.paths,
                        &http.creds,
                        &http.server,
                        &http.http_client,
                    )
                    .await
                    .ok()
                    .flatten();
                    let mut req = http
                        .http_client
                        .delete(http.url.clone())
                        .headers(custom_headers)
                        .header("Mcp-Session-Id", session_id);
                    if let Some(auth) = auth_header {
                        req = req.header(AUTHORIZATION, auth);
                    }
                    let _ = tokio::time::timeout(Duration::from_secs(3), req.send()).await;
                }
            }
            TransportInner::Sse(sse) => {
                if let Some(handle) = sse.stream_task.lock().await.take() {
                    handle.abort();
                }
            }
        }
        Ok(())
    }

    async fn request(&self, method: &str, params: Value) -> AnycliResult<Value> {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let payload = json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": method,
            "params": params,
        });

        match &self.transport {
            TransportInner::Stdio(stdio) => {
                let (tx, rx) = oneshot::channel();
                stdio.pending.lock().await.insert(id, tx);

                let serialized = serde_json::to_string(&payload)? + "\n";
                {
                    let mut stdin = stdio.stdin.lock().await;
                    if let Err(err) = stdin.write_all(serialized.as_bytes()).await {
                        stdio.pending.lock().await.remove(&id);
                        return Err(AnycliError::connection(format!(
                            "Failed writing JSON-RPC request '{method}' to stdio MCP server: {err}"
                        )));
                    }
                    if let Err(err) = stdin.flush().await {
                        stdio.pending.lock().await.remove(&id);
                        return Err(AnycliError::connection(format!(
                            "Failed flushing stdin to stdio MCP server: {err}"
                        )));
                    }
                }

                match tokio::time::timeout(self.timeout, rx).await {
                    Ok(Ok(res)) => res,
                    Ok(Err(_)) => Err(AnycliError::connection(format!(
                        "Stdio MCP server terminated while handling '{method}'."
                    ))),
                    Err(_) => {
                        stdio.pending.lock().await.remove(&id);
                        Err(AnycliError::connection(format!(
                            "Timed out after {}ms waiting for MCP '{method}' response.",
                            self.timeout.as_millis()
                        )))
                    }
                }
            }
            TransportInner::Http(_) => {
                let (status, result) = self.send_http_raw(&payload, Some(id)).await?;
                if !status.is_success() {
                    return Err(AnycliError::connection(format!(
                        "HTTP MCP request '{method}' returned status {status}."
                    )));
                }
                result
            }
            TransportInner::Sse(sse) => {
                let (tx, rx) = oneshot::channel();
                sse.pending.lock().await.insert(id, tx);

                let post_res = self
                    .post_with_401_retry(
                        &sse.post_url,
                        &sse.http_client,
                        &sse.paths,
                        &sse.creds,
                        &sse.server,
                        None,
                        &payload,
                    )
                    .await;

                let resp = match post_res {
                    Ok(r) => r,
                    Err(e) => {
                        sse.pending.lock().await.remove(&id);
                        return Err(e);
                    }
                };

                let status = resp.status();
                if !status.is_success() {
                    sse.pending.lock().await.remove(&id);
                    let body = resp.text().await.unwrap_or_default();
                    return Err(AnycliError::connection(format!(
                        "SSE POST '{method}' returned HTTP {status}: {body}"
                    )));
                }

                let body_text = resp.text().await.unwrap_or_default();
                let trimmed = body_text.trim();
                if !trimmed.is_empty() {
                    if let Ok(val) = serde_json::from_str::<Value>(trimmed) {
                        if let Some(res) = extract_jsonrpc_response(&val, id) {
                            sse.pending.lock().await.remove(&id);
                            return res;
                        }
                    }
                }

                match tokio::time::timeout(self.timeout, rx).await {
                    Ok(Ok(res)) => res,
                    Ok(Err(_)) => Err(AnycliError::connection(format!(
                        "SSE stream closed while waiting for '{method}' response."
                    ))),
                    Err(_) => {
                        sse.pending.lock().await.remove(&id);
                        Err(AnycliError::connection(format!(
                            "Timed out after {}ms waiting for SSE '{method}' response.",
                            self.timeout.as_millis()
                        )))
                    }
                }
            }
        }
    }

    async fn notify(&self, method: &str, params: Value) -> AnycliResult<()> {
        let payload = json!({
            "jsonrpc": "2.0",
            "method": method,
            "params": params,
        });

        match &self.transport {
            TransportInner::Stdio(stdio) => {
                let line = serde_json::to_string(&payload)? + "\n";
                let mut stdin = stdio.stdin.lock().await;
                stdin.write_all(line.as_bytes()).await?;
                stdin.flush().await?;
                Ok(())
            }
            TransportInner::Http(_) => {
                let _ = self.send_http_raw(&payload, None).await?;
                Ok(())
            }
            TransportInner::Sse(sse) => {
                let _ = self
                    .post_with_401_retry(
                        &sse.post_url,
                        &sse.http_client,
                        &sse.paths,
                        &sse.creds,
                        &sse.server,
                        None,
                        &payload,
                    )
                    .await?;
                Ok(())
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    async fn post_with_401_retry(
        &self,
        url: &Url,
        http_client: &reqwest::Client,
        paths: &AnycliPaths,
        creds: &CredentialStore,
        server: &McpServerConfig,
        session_id: Option<&str>,
        payload: &Value,
    ) -> AnycliResult<reqwest::Response> {
        let custom_headers = build_custom_headers(server)?;
        let mut auth_header = resolve_auth_header(paths, creds, server, http_client).await?;

        for attempt in 0..2 {
            let mut req = http_client
                .post(url.clone())
                .headers(custom_headers.clone())
                .header(ACCEPT, "application/json, text/event-stream")
                .header(CONTENT_TYPE, "application/json")
                .json(payload);

            if let Some(sid) = session_id {
                req = req.header("Mcp-Session-Id", sid);
            }
            if let Some(auth) = &auth_header {
                req = req.header(AUTHORIZATION, auth.clone());
            }

            let resp = tokio::time::timeout(self.timeout, req.send())
                .await
                .map_err(|_| {
                    AnycliError::connection(format!(
                        "Timed out sending HTTP request to '{}'.",
                        server.name
                    ))
                })?
                .map_err(|e| {
                    AnycliError::connection(format!(
                        "HTTP request to '{}' failed: {e}",
                        server.name
                    ))
                })?;

            if resp.status() == reqwest::StatusCode::UNAUTHORIZED {
                if attempt == 0 {
                    if let Some(new_auth) = try_refresh_after_401(
                        paths,
                        creds,
                        server,
                        http_client,
                        auth_header.as_ref(),
                    )
                    .await?
                    {
                        auth_header = Some(new_auth);
                        continue;
                    }
                }
                return Err(auth_required_401_error(server, ""));
            }

            return Ok(resp);
        }

        Err(auth_required_401_error(server, ""))
    }

    async fn send_http_raw(
        &self,
        payload: &Value,
        expected_id: Option<u64>,
    ) -> AnycliResult<(reqwest::StatusCode, AnycliResult<Value>)> {
        let TransportInner::Http(http) = &self.transport else {
            return Err(AnycliError::internal("Expected HTTP transport state."));
        };

        let current_sid = http.session_id.lock().await.clone();
        let resp = self
            .post_with_401_retry(
                &http.url,
                &http.http_client,
                &http.paths,
                &http.creds,
                &http.server,
                current_sid.as_deref(),
                payload,
            )
            .await?;

        let status = resp.status();
        if status == reqwest::StatusCode::NOT_FOUND
            || status == reqwest::StatusCode::METHOD_NOT_ALLOWED
        {
            return Ok((
                status,
                Err(AnycliError::connection(format!(
                    "HTTP MCP endpoint returned {status}."
                ))),
            ));
        }

        if let Some(sid_header) = resp.headers().get("mcp-session-id") {
            if let Ok(sid_str) = sid_header.to_str() {
                let trimmed = sid_str.trim();
                if !trimmed.is_empty() {
                    *http.session_id.lock().await = Some(trimmed.to_string());
                }
            }
        }

        if !status.is_success() {
            let body = resp.text().await.unwrap_or_default();
            return Ok((
                status,
                Err(AnycliError::connection(format!(
                    "HTTP MCP server '{}' returned {status}: {body}",
                    http.server.name
                ))),
            ));
        }

        let Some(req_id) = expected_id else {
            return Ok((status, Ok(Value::Null)));
        };

        let content_type = resp
            .headers()
            .get(CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("")
            .to_ascii_lowercase();

        let body_text = resp.text().await.map_err(|e| {
            AnycliError::connection(format!(
                "Failed reading HTTP response from '{}': {e}",
                http.server.name
            ))
        })?;

        if content_type.contains("text/event-stream") {
            let mut parser = SseParser::default();
            let mut events = parser.push_bytes(body_text.as_bytes());
            events.extend(parser.finish());
            for (_ev, data) in events {
                if let Ok(val) = serde_json::from_str::<Value>(&data) {
                    if let Some(res) = extract_jsonrpc_response(&val, req_id) {
                        return Ok((status, res));
                    }
                }
            }
            return Ok((
                status,
                Err(AnycliError::connection(format!(
                    "SSE response from '{}' did not contain matching JSON-RPC id {req_id}.",
                    http.server.name
                ))),
            ));
        }

        let parsed: Value = serde_json::from_str(body_text.trim()).map_err(|e| {
            AnycliError::connection(format!(
                "Invalid JSON-RPC response from '{}': {e}",
                http.server.name
            ))
        })?;

        if let Some(arr) = parsed.as_array() {
            for item in arr {
                if let Some(res) = extract_jsonrpc_response(item, req_id) {
                    return Ok((status, res));
                }
            }
        } else if let Some(res) = extract_jsonrpc_response(&parsed, req_id) {
            return Ok((status, res));
        }

        Ok((
            status,
            Err(AnycliError::connection(format!(
                "Response from '{}' did not match JSON-RPC id {req_id}.",
                http.server.name
            ))),
        ))
    }
}
