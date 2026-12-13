use std::collections::{BTreeMap, HashMap};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine as _;
use chrono::{Duration as ChronoDuration, Utc};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use tempfile::TempDir;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio::sync::oneshot;
use url::Url;

use anycli::core::paths::AnycliPaths;
use anycli::mcp::catalog::ToolCatalog;
use anycli::mcp::client::McpClient;
use anycli::mcp::importers::import_mcp_servers_from_source;
use anycli::mcp::oauth::{
    login_oauth_server, parse_www_authenticate, refresh_token_locked, OAuthLoginOptions,
};
use anycli::mcp::search::search_tools;
use anycli::mcp::store::{redact_server, CredentialStore, ServerStore};
use anycli::types::mcp::{AuthStatusState, McpAuthConfig, McpServerConfig, McpTransportType};
use anycli::types::output::{ErrorCode, ExitCode};

fn make_paths(tmp: &TempDir) -> AnycliPaths {
    let paths = AnycliPaths::resolve(Some(tmp.path()));
    paths.ensure_base_dirs().expect("ensure base dirs");
    paths
}

fn make_stdio_mock_server(name: &str) -> McpServerConfig {
    let py_script = r#"
import json, sys

for line in sys.stdin:
    line = line.strip()
    if not line:
        continue
    msg = json.loads(line)
    method = msg.get("method")
    req_id = msg.get("id")
    params = msg.get("params") or {}

    if req_id is None:
        # Notification
        continue

    if method == "initialize":
        result = {
            "protocolVersion": "2025-03-26",
            "capabilities": {"tools": {}, "resources": {}, "prompts": {}},
            "serverInfo": {"name": "mock-stdio-mcp", "version": "1.2.3"},
        }
    elif method == "tools/list":
        result = {
            "tools": [
                {
                    "name": "create_issue",
                    "description": "Create a tracked engineering issue in the workspace",
                    "inputSchema": {
                        "type": "object",
                        "properties": {
                            "title": {"type": "string", "description": "Short issue summary"},
                            "teamId": {"type": "string", "description": "Target team key"}
                        },
                        "required": ["title", "teamId"]
                    }
                },
                {
                    "name": "list_projects",
                    "description": "List available projects",
                    "inputSchema": {
                        "type": "object",
                        "properties": {
                            "status": {"type": "string", "description": "Filter by status"}
                        },
                        "required": []
                    }
                }
            ]
        }
    elif method == "tools/call":
        tool_name = params.get("name")
        args = params.get("arguments") or {}
        if tool_name == "create_issue":
            result = {
                "content": [
                    {"type": "text", "text": f"Created issue '{args.get('title')}' in {args.get('teamId')}"}
                ]
            }
        else:
            result = {"content": [{"type": "text", "text": "ok"}]}
    elif method == "resources/list":
        result = {
            "resources": [
                {
                    "uri": "memo://welcome",
                    "name": "Welcome Memo",
                    "description": "Onboarding guide",
                    "mimeType": "text/plain"
                }
            ]
        }
    elif method == "resources/read":
        uri = params.get("uri")
        result = {
            "contents": [
                {"uri": uri, "mimeType": "text/plain", "text": "Hello from mock MCP resource!"}
            ]
        }
    elif method == "prompts/list":
        result = {
            "prompts": [
                {
                    "name": "summarize_bug",
                    "description": "Summarize a bug report",
                    "arguments": [
                        {"name": "severity", "description": "Bug severity", "required": True}
                    ]
                }
            ]
        }
    elif method == "prompts/get":
        name = params.get("name")
        args = params.get("arguments") or {}
        result = {
            "description": f"Prompt {name}",
            "messages": [
                {"role": "user", "content": {"type": "text", "text": f"Summarize severity={args.get('severity', 'normal')}"}}
            ]
        }
    else:
        sys.stdout.write(json.dumps({"jsonrpc": "2.0", "id": req_id, "error": {"code": -32601, "message": "Method not found"}}) + "\n")
        sys.stdout.flush()
        continue

    sys.stdout.write(json.dumps({"jsonrpc": "2.0", "id": req_id, "result": result}) + "\n")
    sys.stdout.flush()
"#;

    let now = Utc::now().to_rfc3339();
    let mut env = BTreeMap::new();
    env.insert(
        "SECRET_API_KEY".to_string(),
        "super-secret-env-value".to_string(),
    );

    McpServerConfig {
        name: name.to_string(),
        transport: McpTransportType::Stdio,
        enabled: true,
        description: Some("Mock stdio MCP server".to_string()),
        tags: Some(vec!["mock".to_string()]),
        command: Some("python3".to_string()),
        args: Some(vec![
            "-u".to_string(),
            "-c".to_string(),
            py_script.to_string(),
        ]),
        env: Some(env),
        cwd: None,
        url: None,
        headers: None,
        header_env: None,
        auth: McpAuthConfig::None,
        timeout_ms: Some(10_000),
        created_at: now.clone(),
        updated_at: now,
    }
}

#[tokio::test]
async fn test_stdio_mcp_store_catalog_search_and_importers() {
    let tmp = TempDir::new().expect("tempdir");
    let paths = make_paths(&tmp);

    let servers = ServerStore::new(&paths).expect("server store");
    let creds = CredentialStore::new(&paths).expect("cred store");

    let mut stdio_server = make_stdio_mock_server("linear");
    stdio_server.headers = Some(BTreeMap::from([(
        "X-Api-Secret".to_string(),
        "raw-header-secret".to_string(),
    )]));
    stdio_server.auth = McpAuthConfig::Bearer {
        token: Some("raw-bearer-token".to_string()),
        token_env: None,
    };

    servers.upsert(stdio_server.clone()).expect("upsert");
    assert_eq!(servers.list().expect("list").len(), 1);
    assert!(servers.get("linear").expect("get").is_some());
    assert!(servers.require("missing").is_err());

    // Redaction must never expose raw tokens, secrets, header values, or env values
    let redacted = redact_server(&stdio_server);
    let redacted_json = serde_json::to_string(&redacted).expect("serialize redacted");
    assert!(!redacted_json.contains("super-secret-env-value"));
    assert!(!redacted_json.contains("raw-header-secret"));
    assert!(!redacted_json.contains("raw-bearer-token"));
    assert_eq!(redacted.env_keys, Some(vec!["SECRET_API_KEY".to_string()]));
    assert_eq!(redacted.header_keys, Some(vec!["X-Api-Secret".to_string()]));

    // Connect and exercise full stdio MCP lifecycle
    let client = McpClient::connect(&paths, &creds, &stdio_server, Some(10_000))
        .await
        .expect("connect stdio");
    assert_eq!(
        client.server_info().and_then(|s| s.name.as_deref()),
        Some("mock-stdio-mcp")
    );

    let tools = client.list_tools().await.expect("list_tools");
    assert_eq!(tools.len(), 2);

    let call_res = client
        .call_tool(
            "create_issue",
            json!({ "title": "Fix OAuth lock", "teamId": "ENG" }),
        )
        .await
        .expect("call_tool");
    assert_eq!(
        call_res["content"][0]["text"].as_str(),
        Some("Created issue 'Fix OAuth lock' in ENG")
    );

    let resources = client.list_resources().await.expect("list_resources");
    assert_eq!(resources.len(), 1);
    assert_eq!(resources[0].uri, "memo://welcome");

    let read_res = client
        .read_resource("memo://welcome")
        .await
        .expect("read_resource");
    assert_eq!(
        read_res["contents"][0]["text"].as_str(),
        Some("Hello from mock MCP resource!")
    );

    let prompts = client.list_prompts().await.expect("list_prompts");
    assert_eq!(prompts.len(), 1);
    assert_eq!(prompts[0].name, "summarize_bug");

    let prompt_res = client
        .get_prompt("summarize_bug", Some(json!({ "severity": "high" })))
        .await
        .expect("get_prompt");
    assert_eq!(
        prompt_res["messages"][0]["content"]["text"].as_str(),
        Some("Summarize severity=high")
    );

    client.close().await.expect("close");

    // Sync server into ToolCatalog & search with BM25F
    let catalog = ToolCatalog::new(&paths);
    let snapshot = catalog
        .sync_server(&creds, &stdio_server, Some(10_000))
        .await
        .expect("sync_server");
    assert_eq!(snapshot.tools.len(), 2);
    assert_eq!(snapshot.resources.len(), 1);
    assert_eq!(snapshot.prompts.len(), 1);

    let tool_entry = catalog
        .get_tool("linear/create_issue")
        .expect("get_tool")
        .expect("tool exists");
    assert_eq!(tool_entry.tool.name, "create_issue");

    let index = catalog.load().expect("load catalog");
    let hits = search_tools(&index, "create tracked issue", None, 5);
    assert!(!hits.is_empty());
    assert_eq!(hits[0].tool_ref, "linear/create_issue");
    assert_eq!(
        hits[0].required_params,
        vec!["title".to_string(), "teamId".to_string()]
    );

    // Also test sync_all bounded concurrency + per-server error capture
    let mut bad_server = make_stdio_mock_server("broken");
    bad_server.command = Some("/nonexistent/binary/for/anycli/test".to_string());
    let report = catalog
        .sync_all(&creds, &[stdio_server.clone(), bad_server], Some(3_000))
        .await
        .expect("sync_all");
    assert_eq!(report.synced, 1);
    assert_eq!(report.failed, 1);
    let reloaded = catalog.load().expect("reload catalog");
    assert!(reloaded.servers["broken"].last_error.is_some());

    // Test set_enabled and remove
    let disabled = servers.set_enabled("linear", false).expect("disable");
    assert!(!disabled.enabled);
    assert!(servers.remove("linear").expect("remove"));
    assert!(servers.get("linear").expect("get after remove").is_none());

    // Test importers (Codex TOML + Claude JSON)
    let codex_file = tmp.path().join("codex.toml");
    std::fs::write(
        &codex_file,
        r#"
[mcp_servers.github]
url = "https://api.githubcopilot.com/mcp/"
bearer_token_env_var = "GITHUB_PAT"

[mcp_servers.fs]
command = "npx"
args = ["-y", "@modelcontextprotocol/server-filesystem", "/tmp"]
"#,
    )
    .expect("write codex toml");
    let imported_codex =
        import_mcp_servers_from_source("codex", Some(&codex_file)).expect("import codex");
    assert_eq!(imported_codex.len(), 2);
    let gh = imported_codex
        .iter()
        .find(|s| s.name == "github")
        .expect("github server");
    assert_eq!(gh.transport, McpTransportType::Http);
    assert_eq!(
        gh.auth,
        McpAuthConfig::Bearer {
            token: None,
            token_env: Some("GITHUB_PAT".to_string())
        }
    );

    let json_file = tmp.path().join("claude.json");
    std::fs::write(
        &json_file,
        r#"{
  "mcpServers": {
    "sqlite": {
      "command": "uvx",
      "args": ["mcp-server-sqlite", "--db-path", "test.db"]
    }
  }
}"#,
    )
    .expect("write claude json");
    let imported_json =
        import_mcp_servers_from_source("claude-desktop", Some(&json_file)).expect("import json");
    assert_eq!(imported_json.len(), 1);
    assert_eq!(imported_json[0].name, "sqlite");
    assert_eq!(imported_json[0].transport, McpTransportType::Stdio);
}

#[derive(Default)]
struct OAuthMockState {
    registered_clients: HashMap<String, String>,
    auth_codes: HashMap<String, AuthCodeEntry>,
    active_access_tokens: HashMap<String, String>,
    refresh_tokens: HashMap<String, String>,
    token_seq: u64,
    refresh_calls: u64,
    deleted_sessions: Vec<String>,
}

struct AuthCodeEntry {
    client_id: String,
    redirect_uri: String,
    code_challenge: String,
    scope: String,
}

async fn send_resp(
    mut stream: tokio::net::TcpStream,
    status: &str,
    extra_headers: Vec<(&str, String)>,
    body_str: String,
) {
    let mut raw = format!(
        "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n",
        body_str.len()
    );
    for (k, v) in extra_headers {
        raw.push_str(&format!("{k}: {v}\r\n"));
    }
    raw.push_str("\r\n");
    raw.push_str(&body_str);
    let _ = stream.write_all(raw.as_bytes()).await;
    let _ = stream.flush().await;
}

async fn handle_mock_http_connection(
    mut stream: tokio::net::TcpStream,
    base_url: String,
    state: Arc<Mutex<OAuthMockState>>,
) {
    let mut buf = Vec::new();
    let mut temp = [0u8; 4096];
    let mut header_end: Option<usize> = None;

    while header_end.is_none() {
        let Ok(n) = stream.read(&mut temp).await else {
            return;
        };
        if n == 0 {
            return;
        }
        buf.extend_from_slice(&temp[..n]);
        if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            header_end = Some(pos + 4);
        }
    }

    let hdr_end = header_end.unwrap_or(buf.len());
    let header_str = String::from_utf8_lossy(&buf[..hdr_end]).into_owned();
    let mut lines = header_str.split("\r\n");
    let request_line = lines.next().unwrap_or("");
    let mut req_parts = request_line.split_whitespace();
    let method = req_parts.next().unwrap_or("GET").to_string();
    let target = req_parts.next().unwrap_or("/").to_string();

    let mut headers: HashMap<String, String> = HashMap::new();
    for line in lines {
        if let Some((k, v)) = line.split_once(':') {
            headers.insert(k.trim().to_ascii_lowercase(), v.trim().to_string());
        }
    }

    let content_length = headers
        .get("content-length")
        .and_then(|v| v.parse::<usize>().ok())
        .unwrap_or(0);

    while buf.len() < hdr_end + content_length {
        let Ok(n) = stream.read(&mut temp).await else {
            return;
        };
        if n == 0 {
            break;
        }
        buf.extend_from_slice(&temp[..n]);
    }
    let body = if buf.len() >= hdr_end + content_length {
        buf[hdr_end..hdr_end + content_length].to_vec()
    } else {
        buf[hdr_end..].to_vec()
    };

    let parsed = Url::parse(&format!("http://127.0.0.1{target}")).expect("parse target");
    let path = parsed.path().to_string();

    if method == "GET"
        && (path == "/.well-known/oauth-protected-resource"
            || path == "/.well-known/oauth-protected-resource/mcp")
    {
        let payload = json!({
            "resource": format!("{base_url}/mcp"),
            "authorization_servers": [base_url],
            "scopes_supported": ["mcp:tools", "offline_access"]
        })
        .to_string();
        send_resp(
            stream,
            "200 OK",
            vec![("Content-Type", "application/json".to_string())],
            payload,
        )
        .await;
        return;
    }

    if method == "GET" && path == "/.well-known/oauth-authorization-server" {
        let payload = json!({
            "issuer": base_url,
            "authorization_endpoint": format!("{base_url}/authorize"),
            "token_endpoint": format!("{base_url}/token"),
            "registration_endpoint": format!("{base_url}/register"),
            "scopes_supported": ["mcp:tools", "offline_access"],
            "code_challenge_methods_supported": ["S256"]
        })
        .to_string();
        send_resp(
            stream,
            "200 OK",
            vec![("Content-Type", "application/json".to_string())],
            payload,
        )
        .await;
        return;
    }

    if method == "POST" && path == "/register" {
        let req_json: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
        let redirect_uri = req_json["redirect_uris"][0]
            .as_str()
            .unwrap_or("")
            .to_string();
        let client_id = "dcr-client-123".to_string();
        state
            .lock()
            .expect("lock")
            .registered_clients
            .insert(client_id.clone(), redirect_uri);
        let payload = json!({
            "client_id": client_id,
            "token_endpoint_auth_method": "none"
        })
        .to_string();
        send_resp(
            stream,
            "201 Created",
            vec![("Content-Type", "application/json".to_string())],
            payload,
        )
        .await;
        return;
    }

    if method == "GET" && path == "/authorize" {
        let mut params = HashMap::new();
        for (k, v) in parsed.query_pairs() {
            params.insert(k.into_owned(), v.into_owned());
        }
        let client_id = params.get("client_id").cloned().unwrap_or_default();
        let redirect_uri = params.get("redirect_uri").cloned().unwrap_or_default();
        let state_param = params.get("state").cloned().unwrap_or_default();
        let code_challenge = params.get("code_challenge").cloned().unwrap_or_default();
        let method_param = params
            .get("code_challenge_method")
            .cloned()
            .unwrap_or_default();
        let scope = params.get("scope").cloned().unwrap_or_default();

        if method_param != "S256" || code_challenge.is_empty() {
            send_resp(
                stream,
                "400 Bad Request",
                vec![("Content-Type", "text/plain".to_string())],
                "PKCE S256 required".to_string(),
            )
            .await;
            return;
        }

        let code = "auth-code-xyz".to_string();
        state.lock().expect("lock").auth_codes.insert(
            code.clone(),
            AuthCodeEntry {
                client_id,
                redirect_uri: redirect_uri.clone(),
                code_challenge,
                scope,
            },
        );

        let mut redir = Url::parse(&redirect_uri).expect("redirect uri");
        redir
            .query_pairs_mut()
            .append_pair("code", &code)
            .append_pair("state", &state_param);

        send_resp(
            stream,
            "302 Found",
            vec![("Location", redir.to_string())],
            String::new(),
        )
        .await;
        return;
    }

    if method == "POST" && path == "/token" {
        let form_str = String::from_utf8_lossy(&body);
        let params: HashMap<String, String> = url::form_urlencoded::parse(form_str.as_bytes())
            .into_owned()
            .collect();
        let grant_type = params.get("grant_type").map(String::as_str).unwrap_or("");

        let (status_line, payload) = {
            let mut st = state.lock().expect("lock");
            if grant_type == "authorization_code" {
                let code = params.get("code").cloned().unwrap_or_default();
                let verifier = params.get("code_verifier").cloned().unwrap_or_default();
                let redirect_uri = params.get("redirect_uri").cloned().unwrap_or_default();
                let client_id = params.get("client_id").cloned().unwrap_or_default();

                if let Some(entry) = st.auth_codes.remove(&code) {
                    let computed = URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()));
                    if computed != entry.code_challenge
                        || redirect_uri != entry.redirect_uri
                        || client_id != entry.client_id
                    {
                        (
                            "400 Bad Request",
                            json!({"error": "invalid_grant", "error_description": "PKCE check failed"})
                                .to_string(),
                        )
                    } else {
                        st.token_seq += 1;
                        let access_token = format!("access-tok-{}", st.token_seq);
                        let refresh_token = format!("refresh-tok-{}", st.token_seq);
                        st.active_access_tokens
                            .insert(access_token.clone(), entry.scope.clone());
                        st.refresh_tokens
                            .insert(refresh_token.clone(), entry.scope.clone());

                        (
                            "200 OK",
                            json!({
                                "access_token": access_token,
                                "refresh_token": refresh_token,
                                "token_type": "Bearer",
                                "expires_in": 3600,
                                "scope": entry.scope
                            })
                            .to_string(),
                        )
                    }
                } else {
                    (
                        "400 Bad Request",
                        json!({"error": "invalid_grant"}).to_string(),
                    )
                }
            } else if grant_type == "refresh_token" {
                let rt = params.get("refresh_token").cloned().unwrap_or_default();
                if let Some(scope) = st.refresh_tokens.remove(&rt) {
                    st.refresh_calls += 1;
                    st.token_seq += 1;
                    let access_token = format!("access-tok-{}", st.token_seq);
                    let new_refresh = format!("refresh-tok-{}", st.token_seq);
                    st.active_access_tokens.clear();
                    st.active_access_tokens
                        .insert(access_token.clone(), scope.clone());
                    st.refresh_tokens.insert(new_refresh.clone(), scope.clone());

                    (
                        "200 OK",
                        json!({
                            "access_token": access_token,
                            "refresh_token": new_refresh,
                            "token_type": "Bearer",
                            "expires_in": 3600,
                            "scope": scope
                        })
                        .to_string(),
                    )
                } else {
                    (
                        "400 Bad Request",
                        json!({"error": "invalid_grant", "error_description": "Refresh token invalid or already rotated"})
                            .to_string(),
                    )
                }
            } else {
                (
                    "400 Bad Request",
                    json!({"error": "unsupported_grant_type"}).to_string(),
                )
            }
        };

        send_resp(
            stream,
            status_line,
            vec![("Content-Type", "application/json".to_string())],
            payload,
        )
        .await;
        return;
    }

    if path == "/mcp" {
        if method == "DELETE" {
            if let Some(sid) = headers.get("mcp-session-id") {
                state
                    .lock()
                    .expect("lock")
                    .deleted_sessions
                    .push(sid.clone());
            }
            send_resp(stream, "204 No Content", vec![], String::new()).await;
            return;
        }

        let auth_hdr = headers.get("authorization").cloned().unwrap_or_default();
        let token = auth_hdr.strip_prefix("Bearer ").unwrap_or("").trim();
        let authorized = !token.is_empty()
            && state
                .lock()
                .expect("lock")
                .active_access_tokens
                .contains_key(token);

        if !authorized {
            send_resp(
                stream,
                "401 Unauthorized",
                vec![(
                    "WWW-Authenticate",
                    format!(
                        "Bearer resource_metadata=\"{base_url}/.well-known/oauth-protected-resource/mcp\", scope=\"mcp:tools\""
                    ),
                )],
                json!({"error": "unauthorized"}).to_string(),
            )
            .await;
            return;
        }

        let req_json: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
        let req_method = req_json["method"].as_str().unwrap_or("");
        let req_id = req_json.get("id").cloned();

        if req_id.is_none() {
            send_resp(
                stream,
                "202 Accepted",
                vec![("Mcp-Session-Id", "sess-oauth-1".to_string())],
                String::new(),
            )
            .await;
            return;
        }

        let result = match req_method {
            "initialize" => json!({
                "protocolVersion": "2025-03-26",
                "capabilities": {"tools": {}},
                "serverInfo": {"name": "mock-oauth-http-mcp", "version": "2.0.0"}
            }),
            "tools/list" => json!({
                "tools": [
                    {
                        "name": "whoami",
                        "description": "Return current authenticated user",
                        "inputSchema": {"type": "object", "properties": {}, "required": []}
                    }
                ]
            }),
            "tools/call" => {
                let name = req_json["params"]["name"].as_str().unwrap_or("");
                json!({
                    "content": [{"type": "text", "text": format!("called:{name}:token={token}")}]
                })
            }
            _ => {
                let err_resp = json!({
                    "jsonrpc": "2.0",
                    "id": req_id,
                    "error": {"code": -32601, "message": "Method not found"}
                })
                .to_string();
                send_resp(
                    stream,
                    "200 OK",
                    vec![
                        ("Content-Type", "application/json".to_string()),
                        ("Mcp-Session-Id", "sess-oauth-1".to_string()),
                    ],
                    err_resp,
                )
                .await;
                return;
            }
        };

        let resp_body = json!({
            "jsonrpc": "2.0",
            "id": req_id,
            "result": result
        })
        .to_string();
        send_resp(
            stream,
            "200 OK",
            vec![
                ("Content-Type", "application/json".to_string()),
                ("Mcp-Session-Id", "sess-oauth-1".to_string()),
            ],
            resp_body,
        )
        .await;
        return;
    }

    send_resp(stream, "404 Not Found", vec![], "not found".to_string()).await;
}

async fn spawn_oauth_http_server() -> (
    String,
    Arc<Mutex<OAuthMockState>>,
    tokio::task::JoinHandle<()>,
) {
    let listener = TcpListener::bind(("127.0.0.1", 0))
        .await
        .expect("bind mock oauth http");
    let port = listener.local_addr().expect("local addr").port();
    let base_url = format!("http://127.0.0.1:{port}");
    let state = Arc::new(Mutex::new(OAuthMockState::default()));

    let server_base = base_url.clone();
    let server_state = Arc::clone(&state);
    let handle = tokio::spawn(async move {
        loop {
            let Ok((stream, _)) = listener.accept().await else {
                break;
            };
            let b = server_base.clone();
            let s = Arc::clone(&server_state);
            tokio::spawn(async move {
                handle_mock_http_connection(stream, b, s).await;
            });
        }
    });

    (base_url, state, handle)
}

#[tokio::test]
async fn test_oauth_loopback_pkce_refresh_lock_and_logout() {
    let challenge = parse_www_authenticate(
        r#"Bearer resource_metadata="https://example.com/.well-known/oauth-protected-resource", scope="mcp:tools read""#,
    );
    assert_eq!(
        challenge.resource_metadata.as_deref(),
        Some("https://example.com/.well-known/oauth-protected-resource")
    );
    assert_eq!(challenge.scope.as_deref(), Some("mcp:tools read"));

    let (base_url, mock_state, server_handle) = spawn_oauth_http_server().await;

    let tmp = TempDir::new().expect("tempdir");
    let paths = make_paths(&tmp);
    let servers = ServerStore::new(&paths).expect("server store");
    let creds = CredentialStore::new(&paths).expect("cred store");

    let now = Utc::now().to_rfc3339();
    let oauth_server = McpServerConfig {
        name: "remote-oauth".to_string(),
        transport: McpTransportType::Http,
        enabled: true,
        description: Some("Mock OAuth 2.1 HTTP MCP server".to_string()),
        tags: None,
        command: None,
        args: None,
        env: None,
        cwd: None,
        url: Some(format!("{base_url}/mcp")),
        headers: None,
        header_env: None,
        auth: McpAuthConfig::Oauth {
            client_id: None,
            client_secret: None,
            scopes: None,
            callback_port: None,
        },
        timeout_ms: Some(10_000),
        created_at: now.clone(),
        updated_at: now,
    };
    servers.upsert(oauth_server.clone()).expect("upsert");

    // 1. Unauthenticated connection returns AUTH_REQUIRED (exit code 3)
    let unauth_err = match McpClient::connect(&paths, &creds, &oauth_server, Some(5_000)).await {
        Ok(_) => panic!("unauthenticated connect should fail"),
        Err(e) => e,
    };
    assert_eq!(unauth_err.code, ErrorCode::AuthRequired);
    assert_eq!(unauth_err.exit_code, ExitCode::AuthRequired);
    assert_eq!(unauth_err.exit_code.as_i32(), 3);
    assert_eq!(
        creds.get_auth_status(&oauth_server).state,
        AuthStatusState::Unauthenticated
    );

    // 2. Full loopback OAuth 2.1 login flow (DCR + PKCE S256 + state + callback + token exchange)
    let (auth_url_tx, auth_url_rx) = oneshot::channel::<String>();
    let browser_task = tokio::spawn(async move {
        let auth_url = auth_url_rx.await.expect("receive auth_url");
        let client = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::limited(5))
            .build()
            .expect("reqwest client");
        let resp = client.get(&auth_url).send().await.expect("follow auth url");
        assert!(resp.status().is_success());
    });

    let login_res = login_oauth_server(
        &paths,
        &creds,
        &oauth_server,
        OAuthLoginOptions {
            no_browser: true,
            timeout_ms: Some(10_000),
            scopes: None,
            callback_port: None,
            on_auth_url: Some(Box::new(move |url| {
                let _ = auth_url_tx.send(url.to_string());
            })),
        },
    )
    .await
    .expect("login_oauth_server");

    browser_task.await.expect("browser task");
    assert!(login_res.authenticated);
    assert_eq!(login_res.server, "remote-oauth");
    assert_eq!(login_res.scopes, vec!["mcp:tools".to_string()]);
    assert_eq!(
        creds.get_auth_status(&oauth_server).state,
        AuthStatusState::Authenticated
    );

    // 3. Authenticated Streamable HTTP call_tool + DELETE session on close
    let client = McpClient::connect(&paths, &creds, &oauth_server, Some(10_000))
        .await
        .expect("authenticated connect");
    let call_res = client
        .call_tool("whoami", json!({}))
        .await
        .expect("authenticated call_tool");
    assert_eq!(
        call_res["content"][0]["text"].as_str(),
        Some("called:whoami:token=access-tok-1")
    );
    client.close().await.expect("close http");
    assert_eq!(
        mock_state.lock().expect("lock").deleted_sessions,
        vec!["sess-oauth-1".to_string()]
    );

    // 4. Force expiry & test locked token refresh + concurrency safety (no refresh rotation race!)
    let mut stored = creds
        .get("remote-oauth")
        .expect("read cred")
        .expect("cred exists");
    stored.expires_at = Some((Utc::now() - ChronoDuration::minutes(5)).to_rfc3339());
    creds.set(stored).expect("expire cred");
    assert_eq!(
        creds.get_auth_status(&oauth_server).state,
        AuthStatusState::ExpiredRefreshable
    );

    // Concurrent refresh_token_locked calls: only ONE should hit /token, the second sees fresh token on disk!
    let http_client = reqwest::Client::builder()
        .timeout(Duration::from_secs(10))
        .build()
        .expect("http client");
    let (r1, r2) = tokio::join!(
        refresh_token_locked(&paths, &creds, &oauth_server, &http_client),
        refresh_token_locked(&paths, &creds, &oauth_server, &http_client),
    );
    let c1 = r1.expect("concurrent refresh 1");
    let c2 = r2.expect("concurrent refresh 2");
    assert_eq!(c1.access_token, "access-tok-2");
    assert_eq!(c2.access_token, "access-tok-2");
    assert_eq!(mock_state.lock().expect("lock").refresh_calls, 1);

    // Also verify reactive 401 refresh inside McpClient when server invalidates token out-of-band
    mock_state
        .lock()
        .expect("lock")
        .active_access_tokens
        .clear();
    let client2 = McpClient::connect(&paths, &creds, &oauth_server, Some(10_000))
        .await
        .expect("reactive 401 refresh connect");
    let call_res2 = client2
        .call_tool("whoami", json!({}))
        .await
        .expect("call_tool after reactive 401 refresh");
    assert_eq!(
        call_res2["content"][0]["text"].as_str(),
        Some("called:whoami:token=access-tok-3")
    );
    client2.close().await.expect("close 2");

    // 5. Logout clears credentials and returns AuthRequired again
    assert!(creds.delete("remote-oauth").expect("delete cred"));
    assert_eq!(
        creds.get_auth_status(&oauth_server).state,
        AuthStatusState::Unauthenticated
    );
    let after_logout_err =
        match McpClient::connect(&paths, &creds, &oauth_server, Some(5_000)).await {
            Ok(_) => panic!("connect after logout should fail"),
            Err(e) => e,
        };
    assert_eq!(after_logout_err.code, ErrorCode::AuthRequired);
    assert_eq!(after_logout_err.exit_code.as_i32(), 3);

    server_handle.abort();
}

#[tokio::test]
async fn test_legacy_sse_fallback_and_transport() {
    let listener = TcpListener::bind(("127.0.0.1", 0))
        .await
        .expect("bind sse mock");
    let port = listener.local_addr().expect("local addr").port();
    let base_url = format!("http://127.0.0.1:{port}");

    let (sse_tx, sse_rx) = tokio::sync::mpsc::unbounded_channel::<String>();
    let sse_tx = Arc::new(sse_tx);
    let sse_rx_shared = Arc::new(tokio::sync::Mutex::new(Some(sse_rx)));

    let server_handle = tokio::spawn(async move {
        loop {
            let Ok((mut stream, _)) = listener.accept().await else {
                break;
            };
            let sse_tx = Arc::clone(&sse_tx);
            let sse_rx_shared = Arc::clone(&sse_rx_shared);

            tokio::spawn(async move {
                let mut buf = Vec::new();
                let mut temp = [0u8; 4096];
                let mut header_end = None;
                while header_end.is_none() {
                    let Ok(n) = stream.read(&mut temp).await else {
                        return;
                    };
                    if n == 0 {
                        return;
                    }
                    buf.extend_from_slice(&temp[..n]);
                    if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                        header_end = Some(pos + 4);
                    }
                }
                let hdr_end = header_end.unwrap_or(buf.len());
                let header_str = String::from_utf8_lossy(&buf[..hdr_end]).into_owned();
                let mut lines = header_str.split("\r\n");
                let request_line = lines.next().unwrap_or("");
                let mut parts = request_line.split_whitespace();
                let method = parts.next().unwrap_or("GET").to_string();
                let target = parts.next().unwrap_or("/").to_string();

                let mut content_length = 0usize;
                for line in lines {
                    if let Some((k, v)) = line.split_once(':') {
                        if k.trim().eq_ignore_ascii_case("content-length") {
                            content_length = v.trim().parse::<usize>().unwrap_or(0);
                        }
                    }
                }
                while buf.len() < hdr_end + content_length {
                    let Ok(n) = stream.read(&mut temp).await else {
                        return;
                    };
                    if n == 0 {
                        break;
                    }
                    buf.extend_from_slice(&temp[..n]);
                }
                let body = &buf[hdr_end..hdr_end.saturating_add(content_length).min(buf.len())];

                if method == "POST" && target == "/sse" {
                    // Simulate legacy SSE server rejecting Streamable HTTP POST with 405
                    send_resp(stream, "405 Method Not Allowed", vec![], String::new()).await;
                    return;
                }

                if method == "GET" && target == "/sse" {
                    let rx_opt = sse_rx_shared.lock().await.take();
                    let Some(mut rx) = rx_opt else {
                        send_resp(stream, "409 Conflict", vec![], String::new()).await;
                        return;
                    };
                    let head = "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nCache-Control: no-cache\r\nConnection: keep-alive\r\n\r\nevent: endpoint\ndata: /messages?sessionId=s1\n\n";
                    if stream.write_all(head.as_bytes()).await.is_err() {
                        return;
                    }
                    let _ = stream.flush().await;
                    while let Some(event_data) = rx.recv().await {
                        let chunk = format!("event: message\ndata: {event_data}\n\n");
                        if stream.write_all(chunk.as_bytes()).await.is_err() {
                            break;
                        }
                        let _ = stream.flush().await;
                    }
                    return;
                }

                if method == "POST" && target.starts_with("/messages") {
                    let req_json: Value = serde_json::from_slice(body).unwrap_or(Value::Null);
                    let req_method = req_json["method"].as_str().unwrap_or("");
                    let req_id = req_json.get("id").cloned();

                    if let Some(id) = req_id {
                        let result = match req_method {
                            "initialize" => json!({
                                "protocolVersion": "2024-11-05",
                                "capabilities": {"tools": {}},
                                "serverInfo": {"name": "legacy-sse-mock", "version": "0.1.0"}
                            }),
                            "tools/list" => json!({
                                "tools": [{
                                    "name": "ping",
                                    "description": "Legacy SSE ping",
                                    "inputSchema": {"type": "object", "properties": {}}
                                }]
                            }),
                            _ => json!({}),
                        };
                        let resp_payload = json!({
                            "jsonrpc": "2.0",
                            "id": id,
                            "result": result
                        })
                        .to_string();
                        let _ = sse_tx.send(resp_payload);
                    }
                    send_resp(stream, "202 Accepted", vec![], String::new()).await;
                    return;
                }

                send_resp(stream, "404 Not Found", vec![], String::new()).await;
            });
        }
    });

    let tmp = TempDir::new().expect("tempdir");
    let paths = make_paths(&tmp);
    let creds = CredentialStore::new(&paths).expect("cred store");
    let now = Utc::now().to_rfc3339();
    let server = McpServerConfig {
        name: "legacy".to_string(),
        transport: McpTransportType::Http, // Configured as Http, expects 405 -> fallback to Sse!
        enabled: true,
        description: None,
        tags: None,
        command: None,
        args: None,
        env: None,
        cwd: None,
        url: Some(format!("{base_url}/sse")),
        headers: None,
        header_env: None,
        auth: McpAuthConfig::None,
        timeout_ms: Some(10_000),
        created_at: now.clone(),
        updated_at: now,
    };

    let client = McpClient::connect(&paths, &creds, &server, Some(10_000))
        .await
        .expect("connect with SSE fallback");
    assert_eq!(
        client.server_info().and_then(|s| s.name.as_deref()),
        Some("legacy-sse-mock")
    );
    let tools = client.list_tools().await.expect("list_tools over SSE");
    assert_eq!(tools.len(), 1);
    assert_eq!(tools[0].name, "ping");
    client.close().await.expect("close SSE");

    server_handle.abort();
}
