use std::collections::BTreeMap;
use std::process::Stdio;
use std::time::Duration;

use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine as _;
use chrono::{Duration as ChronoDuration, Utc};
use rand::rngs::OsRng;
use rand::RngCore;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpListener;
use url::Url;

use crate::core::errors::{AnycliError, AnycliResult};
use crate::core::lock::{with_file_lock, LockOptions};
use crate::core::paths::AnycliPaths;
use crate::mcp::store::CredentialStore;
use crate::types::mcp::{McpAuthConfig, McpServerConfig, StoredOAuthCredential};

const PKCE_CHARSET: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-._~";
const DEFAULT_OAUTH_TIMEOUT_MS: u64 = 120_000;
const EXPIRY_SKEW_SECONDS: i64 = 30;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct WwwAuthenticateChallenge {
    pub scheme: Option<String>,
    pub resource_metadata: Option<String>,
    pub scope: Option<String>,
    pub error: Option<String>,
    pub error_description: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct ProtectedResourceMetadata {
    pub resource: Option<String>,
    #[serde(default)]
    pub authorization_servers: Vec<String>,
    #[serde(default)]
    pub scopes_supported: Vec<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct AuthorizationServerMetadata {
    pub issuer: Option<String>,
    pub authorization_endpoint: String,
    pub token_endpoint: String,
    pub registration_endpoint: Option<String>,
    #[serde(default)]
    pub scopes_supported: Vec<String>,
}

#[derive(Debug, Clone, Deserialize)]
struct DynamicClientRegistrationResponse {
    client_id: String,
    #[serde(default)]
    client_secret: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
struct TokenEndpointResponse {
    access_token: String,
    #[serde(default)]
    refresh_token: Option<String>,
    #[serde(default)]
    token_type: Option<String>,
    #[serde(default)]
    expires_in: Option<u64>,
    #[serde(default)]
    scope: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OAuthLoginResult {
    pub authenticated: bool,
    pub server: String,
    pub authorization_url: String,
    pub scopes: Vec<String>,
}

pub struct OAuthLoginOptions {
    pub no_browser: bool,
    pub timeout_ms: Option<u64>,
    pub scopes: Option<Vec<String>>,
    pub callback_port: Option<u16>,
    pub on_auth_url: Option<Box<dyn FnOnce(&str) + Send>>,
}

impl Default for OAuthLoginOptions {
    fn default() -> Self {
        Self {
            no_browser: false,
            timeout_ms: None,
            scopes: None,
            callback_port: None,
            on_auth_url: None,
        }
    }
}

/// Validates that a URL uses an explicit `http` or `https` scheme and includes a host.
pub fn validate_http_url(raw: &str, label: &str) -> AnycliResult<Url> {
    let parsed = Url::parse(raw.trim()).map_err(|err| {
        AnycliError::validation(format!("Invalid {label} URL '{raw}': {err}"))
    })?;
    match parsed.scheme() {
        "http" | "https" if parsed.host_str().is_some() => Ok(parsed),
        scheme => Err(AnycliError::validation(format!(
            "Unsupported URL scheme '{scheme}' for {label}; only http and https are allowed."
        ))),
    }
}

/// Parses an HTTP `WWW-Authenticate` header (e.g., `Bearer resource_metadata="...", scope="..."`).
pub fn parse_www_authenticate(header: &str) -> WwwAuthenticateChallenge {
    let mut challenge = WwwAuthenticateChallenge::default();
    let trimmed = header.trim();
    if trimmed.is_empty() {
        return challenge;
    }

    let rest = if let Some((first, tail)) = trimmed.split_once(char::is_whitespace) {
        if !first.contains('=') {
            challenge.scheme = Some(first.trim().to_string());
            tail.trim()
        } else {
            trimmed
        }
    } else {
        if !trimmed.contains('=') {
            challenge.scheme = Some(trimmed.to_string());
            return challenge;
        }
        trimmed
    };

    let mut params = BTreeMap::new();
    let bytes = rest.as_bytes();
    let mut i = 0;

    while i < bytes.len() {
        while i < bytes.len() && (bytes[i] == b' ' || bytes[i] == b',' || bytes[i] == b'\t') {
            i += 1;
        }
        if i >= bytes.len() {
            break;
        }

        let key_start = i;
        while i < bytes.len() && bytes[i] != b'=' && bytes[i] != b',' {
            i += 1;
        }
        if i >= bytes.len() || bytes[i] != b'=' {
            while i < bytes.len() && bytes[i] != b',' {
                i += 1;
            }
            continue;
        }
        let key = rest[key_start..i].trim().to_ascii_lowercase();
        i += 1; // skip '='

        while i < bytes.len() && (bytes[i] == b' ' || bytes[i] == b'\t') {
            i += 1;
        }
        if i >= bytes.len() {
            break;
        }

        let value = if bytes[i] == b'"' {
            i += 1;
            let mut buf = String::new();
            while i < bytes.len() {
                if bytes[i] == b'\\' && i + 1 < bytes.len() {
                    buf.push(bytes[i + 1] as char);
                    i += 2;
                } else if bytes[i] == b'"' {
                    i += 1;
                    break;
                } else {
                    buf.push(bytes[i] as char);
                    i += 1;
                }
            }
            buf
        } else {
            let val_start = i;
            while i < bytes.len() && bytes[i] != b',' {
                i += 1;
            }
            rest[val_start..i].trim().to_string()
        };

        if !key.is_empty() {
            params.insert(key, value);
        }
    }

    challenge.resource_metadata = params.remove("resource_metadata");
    challenge.scope = params.remove("scope");
    challenge.error = params.remove("error");
    challenge.error_description = params.remove("error_description");
    challenge
}

/// Generates a 64-character URL-safe PKCE `code_verifier` and its `S256` `code_challenge`.
pub fn generate_pkce_pair() -> (String, String) {
    let mut verifier = String::with_capacity(64);
    let mut random_bytes = [0u8; 64];
    OsRng.fill_bytes(&mut random_bytes);
    for byte in random_bytes {
        let idx = (byte as usize) % PKCE_CHARSET.len();
        verifier.push(PKCE_CHARSET[idx] as char);
    }

    let digest = Sha256::digest(verifier.as_bytes());
    let challenge = URL_SAFE_NO_PAD.encode(digest);
    (verifier, challenge)
}

/// Generates a cryptographic random CSRF state parameter.
pub fn generate_state() -> String {
    let mut bytes = [0u8; 32];
    OsRng.fill_bytes(&mut bytes);
    URL_SAFE_NO_PAD.encode(bytes)
}

/// Opens an `http` or `https` URL in the platform's default browser.
pub fn open_browser(url: &str) -> AnycliResult<()> {
    let validated = validate_http_url(url, "browser authorization")?;
    let target = validated.as_str();

    #[cfg(target_os = "macos")]
    {
        std::process::Command::new("open")
            .arg(target)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| AnycliError::io(format!("Failed to launch browser with 'open': {e}")))?;
        return Ok(());
    }

    #[cfg(target_os = "linux")]
    {
        std::process::Command::new("xdg-open")
            .arg(target)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| {
                AnycliError::io(format!("Failed to launch browser with 'xdg-open': {e}"))
            })?;
        return Ok(());
    }

    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    {
        let _ = target;
        Ok(())
    }
}

fn origin_string(url: &Url) -> AnycliResult<String> {
    let host = url
        .host_str()
        .ok_or_else(|| AnycliError::validation("URL is missing a host."))?;
    let mut origin = format!("{}://{host}", url.scheme());
    if let Some(port) = url.port() {
        origin.push(':');
        origin.push_str(&port.to_string());
    }
    Ok(origin)
}

fn normalize_resource_url(server_url: &Url) -> String {
    let mut cloned = server_url.clone();
    cloned.set_fragment(None);
    cloned.to_string()
}

fn build_protected_resource_candidates(
    server_url: &Url,
    explicit_metadata_url: Option<&str>,
) -> AnycliResult<Vec<Url>> {
    let mut candidates = Vec::new();
    if let Some(raw) = explicit_metadata_url {
        candidates.push(validate_http_url(raw, "resource_metadata")?);
    }

    let origin = origin_string(server_url)?;
    let path = server_url.path().trim_matches('/');
    if !path.is_empty() {
        let path_aware = format!("{origin}/.well-known/oauth-protected-resource/{path}");
        if let Ok(u) = Url::parse(&path_aware) {
            if !candidates.contains(&u) {
                candidates.push(u);
            }
        }
    }

    let root = Url::parse(&format!("{origin}/.well-known/oauth-protected-resource"))
        .map_err(|e| AnycliError::validation(format!("Invalid PRM discovery URL: {e}")))?;
    if !candidates.contains(&root) {
        candidates.push(root);
    }

    Ok(candidates)
}

fn build_auth_server_candidates(issuer_url: &Url) -> AnycliResult<Vec<Url>> {
    let origin = origin_string(issuer_url)?;
    let path = issuer_url.path().trim_matches('/');
    let mut raw_candidates = Vec::new();

    if !path.is_empty() {
        raw_candidates.push(format!("{origin}/.well-known/oauth-authorization-server/{path}"));
        raw_candidates.push(format!("{origin}/.well-known/openid-configuration/{path}"));
        raw_candidates.push(format!("{origin}/{path}/.well-known/openid-configuration"));
    }
    raw_candidates.push(format!("{origin}/.well-known/oauth-authorization-server"));
    raw_candidates.push(format!("{origin}/.well-known/openid-configuration"));

    let mut urls = Vec::new();
    for raw in raw_candidates {
        let parsed = validate_http_url(&raw, "authorization server metadata")?;
        if !urls.contains(&parsed) {
            urls.push(parsed);
        }
    }
    Ok(urls)
}

async fn discover_protected_resource_metadata(
    http_client: &reqwest::Client,
    server_url: &Url,
    explicit_metadata_url: Option<&str>,
) -> Option<ProtectedResourceMetadata> {
    let candidates = build_protected_resource_candidates(server_url, explicit_metadata_url).ok()?;
    for candidate in candidates {
        let Ok(resp) = http_client.get(candidate).send().await else {
            continue;
        };
        if !resp.status().is_success() {
            continue;
        }
        if let Ok(prm) = resp.json::<ProtectedResourceMetadata>().await {
            return Some(prm);
        }
    }
    None
}

async fn discover_authorization_server_metadata(
    http_client: &reqwest::Client,
    issuer_url: &Url,
) -> AnycliResult<AuthorizationServerMetadata> {
    let candidates = build_auth_server_candidates(issuer_url)?;
    let mut last_error: Option<String> = None;

    for candidate in candidates {
        match http_client.get(candidate.clone()).send().await {
            Ok(resp) if resp.status().is_success() => {
                match resp.json::<AuthorizationServerMetadata>().await {
                    Ok(meta) => {
                        validate_http_url(&meta.authorization_endpoint, "authorization_endpoint")?;
                        validate_http_url(&meta.token_endpoint, "token_endpoint")?;
                        if let Some(reg) = meta.registration_endpoint.as_deref() {
                            validate_http_url(reg, "registration_endpoint")?;
                        }
                        return Ok(meta);
                    }
                    Err(err) => {
                        last_error = Some(format!("Invalid metadata JSON from {candidate}: {err}"));
                    }
                }
            }
            Ok(resp) => {
                last_error = Some(format!(
                    "Metadata request to {candidate} returned HTTP {}",
                    resp.status()
                ));
            }
            Err(err) => {
                last_error = Some(format!("Metadata request to {candidate} failed: {err}"));
            }
        }
    }

    Err(AnycliError::connection(format!(
        "Failed to discover OAuth 2.1 authorization server metadata for {}: {}",
        issuer_url,
        last_error.unwrap_or_else(|| "no well-known metadata endpoint succeeded".to_string())
    )))
}

async fn probe_www_authenticate(
    http_client: &reqwest::Client,
    server_url: &Url,
) -> Option<WwwAuthenticateChallenge> {
    let resp = http_client
        .post(server_url.clone())
        .header("Accept", "application/json, text/event-stream")
        .json(&serde_json::json!({
            "jsonrpc": "2.0",
            "id": 0,
            "method": "initialize",
            "params": {
                "protocolVersion": "2025-03-26",
                "capabilities": {},
                "clientInfo": { "name": "anycli", "version": env!("CARGO_PKG_VERSION") }
            }
        }))
        .send()
        .await
        .ok()?;

    if resp.status() == reqwest::StatusCode::UNAUTHORIZED {
        if let Some(val) = resp.headers().get(reqwest::header::WWW_AUTHENTICATE) {
            if let Ok(s) = val.to_str() {
                return Some(parse_www_authenticate(s));
            }
        }
    }
    None
}

async fn register_dynamic_client(
    http_client: &reqwest::Client,
    registration_endpoint: &str,
    redirect_uri: &str,
) -> AnycliResult<DynamicClientRegistrationResponse> {
    let validated = validate_http_url(registration_endpoint, "registration_endpoint")?;
    let payload = serde_json::json!({
        "client_name": "anycli",
        "redirect_uris": [redirect_uri],
        "grant_types": ["authorization_code", "refresh_token"],
        "response_types": ["code"],
        "token_endpoint_auth_method": "none"
    });

    let resp = http_client
        .post(validated)
        .json(&payload)
        .send()
        .await
        .map_err(|e| AnycliError::connection(format!("Dynamic client registration failed: {e}")))?;

    if !resp.status().is_success() {
        let status = resp.status();
        let body = resp.text().await.unwrap_or_default();
        return Err(AnycliError::auth_required(format!(
            "OAuth dynamic client registration failed with HTTP {status}: {body}"
        )));
    }

    resp.json::<DynamicClientRegistrationResponse>()
        .await
        .map_err(|e| AnycliError::connection(format!("Invalid dynamic client registration response: {e}")))
}

fn sanitize_lock_name(server_name: &str) -> String {
    server_name
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect()
}

fn is_credential_fresh(cred: &StoredOAuthCredential) -> bool {
    match cred.expires_at.as_deref() {
        None => true,
        Some(raw) => match chrono::DateTime::parse_from_rfc3339(raw) {
            Ok(dt) => dt.with_timezone(&Utc) > Utc::now() + ChronoDuration::seconds(EXPIRY_SKEW_SECONDS),
            Err(_) => false,
        },
    }
}

fn compute_expires_at(expires_in: Option<u64>) -> Option<String> {
    expires_in.map(|secs| (Utc::now() + ChronoDuration::seconds(secs as i64)).to_rfc3339())
}

/// Ensures an OAuth credential is available and fresh, using locked refresh if needed.
pub async fn ensure_valid_oauth_token(
    paths: &AnycliPaths,
    creds: &CredentialStore,
    server: &McpServerConfig,
    http_client: &reqwest::Client,
) -> AnycliResult<String> {
    let existing = creds.get(&server.name)?.ok_or_else(|| {
        AnycliError::auth_required(format!(
            "MCP server '{}' requires OAuth authentication.",
            server.name
        ))
        .with_hint(format!("Run: anycli mcp login {}", server.name))
    })?;

    if is_credential_fresh(&existing) {
        return Ok(existing.access_token);
    }

    if existing
        .refresh_token
        .as_ref()
        .is_some_and(|t| !t.trim().is_empty())
    {
        let refreshed = refresh_token_locked(paths, creds, server, http_client).await?;
        return Ok(refreshed.access_token);
    }

    Err(AnycliError::auth_required(format!(
        "OAuth token for '{}' has expired and cannot be refreshed.",
        server.name
    ))
    .with_hint(format!("Run: anycli mcp login {}", server.name)))
}

/// Refreshes an OAuth access token under a per-server PID-tracked file lock,
/// re-checking disk state after acquiring the lock to avoid rotating-refresh-token races.
pub async fn refresh_token_locked(
    paths: &AnycliPaths,
    creds: &CredentialStore,
    server: &McpServerConfig,
    http_client: &reqwest::Client,
) -> AnycliResult<StoredOAuthCredential> {
    refresh_token_locked_with_hint(paths, creds, server, http_client, None).await
}

/// Refreshes an OAuth access token under a per-server file lock.
/// When `rejected_access_token` is provided (from a reactive 401 response), refresh is skipped
/// only if disk state already holds a different, fresh token.
pub async fn refresh_token_locked_with_hint(
    paths: &AnycliPaths,
    creds: &CredentialStore,
    server: &McpServerConfig,
    http_client: &reqwest::Client,
    rejected_access_token: Option<&str>,
) -> AnycliResult<StoredOAuthCredential> {
    let lock_file = paths
        .locks_dir
        .join(format!("oauth-{}.lock", sanitize_lock_name(&server.name)));
    let paths_owned = paths.clone();
    let creds_owned = creds.clone();
    let server_owned = server.clone();
    let client_owned = http_client.clone();
    let rejected_owned = rejected_access_token.map(ToOwned::to_owned);

    with_file_lock(&lock_file, LockOptions::default(), move || async move {
        let current = creds_owned.get(&server_owned.name)?.ok_or_else(|| {
            AnycliError::auth_required(format!(
                "MCP server '{}' is not authenticated.",
                server_owned.name
            ))
            .with_hint(format!("Run: anycli mcp login {}", server_owned.name))
        })?;

        // Another process may have already refreshed the token while we waited for the lock.
        let still_rejected = rejected_owned
            .as_deref()
            .is_some_and(|tok| current.access_token == tok);
        if !still_rejected && is_credential_fresh(&current) {
            return Ok(current);
        }

        let refresh_token = current
            .refresh_token
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| {
                AnycliError::auth_required(format!(
                    "OAuth credential for '{}' has no refresh token.",
                    server_owned.name
                ))
                .with_hint(format!("Run: anycli mcp login {}", server_owned.name))
            })?
            .to_string();

        let token_endpoint = if let Some(ep) = current.token_endpoint.as_deref() {
            validate_http_url(ep, "token_endpoint")?.to_string()
        } else {
            let server_url_raw = server_owned.url.as_deref().ok_or_else(|| {
                AnycliError::validation(format!(
                    "Server '{}' is missing a URL for OAuth token refresh.",
                    server_owned.name
                ))
            })?;
            let server_url = validate_http_url(server_url_raw, "server url")?;
            let prm = discover_protected_resource_metadata(&client_owned, &server_url, None).await;
            let issuer_url = if let Some(issuer_raw) =
                prm.as_ref().and_then(|p| p.authorization_servers.first())
            {
                validate_http_url(issuer_raw, "authorization server")?
            } else {
                Url::parse(&origin_string(&server_url)?)
                    .map_err(|e| AnycliError::validation(format!("Invalid issuer URL: {e}")))?
            };
            let meta = discover_authorization_server_metadata(&client_owned, &issuer_url).await?;
            meta.token_endpoint
        };

        let (cfg_client_id, cfg_client_secret) = match &server_owned.auth {
            McpAuthConfig::Oauth {
                client_id,
                client_secret,
                ..
            } => (client_id.clone(), client_secret.clone()),
            _ => (None, None),
        };

        let client_id = current.client_id.clone().or(cfg_client_id);
        let client_secret = current.client_secret.clone().or(cfg_client_secret);

        let mut form: Vec<(&str, String)> = vec![
            ("grant_type", "refresh_token".to_string()),
            ("refresh_token", refresh_token.clone()),
        ];
        if let Some(cid) = client_id.as_ref().filter(|s| !s.trim().is_empty()) {
            form.push(("client_id", cid.clone()));
        }
        if let Some(csec) = client_secret.as_ref().filter(|s| !s.trim().is_empty()) {
            form.push(("client_secret", csec.clone()));
        }
        if let Some(url_raw) = server_owned.url.as_deref() {
            if let Ok(parsed) = validate_http_url(url_raw, "resource") {
                form.push(("resource", normalize_resource_url(&parsed)));
            }
        }

        let _ = &paths_owned;
        let resp = client_owned
            .post(&token_endpoint)
            .form(&form)
            .send()
            .await
            .map_err(|e| {
                AnycliError::connection(format!(
                    "Failed to contact OAuth token endpoint for '{}': {e}",
                    server_owned.name
                ))
            })?;

        if !resp.status().is_success() {
            let status = resp.status();
            let body = resp.text().await.unwrap_or_default();
            return Err(AnycliError::auth_required(format!(
                "OAuth token refresh failed for '{}' (HTTP {status}): {body}",
                server_owned.name
            ))
            .with_hint(format!("Run: anycli mcp login {}", server_owned.name)));
        }

        let token_resp: TokenEndpointResponse = resp.json().await.map_err(|e| {
            AnycliError::auth_required(format!(
                "Invalid OAuth refresh token response for '{}': {e}",
                server_owned.name
            ))
            .with_hint(format!("Run: anycli mcp login {}", server_owned.name))
        })?;

        let updated = StoredOAuthCredential {
            server_name: server_owned.name.clone(),
            server_url: current.server_url.clone(),
            access_token: token_resp.access_token,
            refresh_token: token_resp.refresh_token.or(Some(refresh_token)),
            token_type: token_resp.token_type.or(current.token_type),
            expires_at: compute_expires_at(token_resp.expires_in),
            scope: token_resp.scope.or(current.scope),
            client_id,
            client_secret,
            token_endpoint: Some(token_endpoint),
            issuer: current.issuer,
            updated_at: Utc::now().to_rfc3339(),
        };

        creds_owned.set(updated)
    })
    .await
}

async fn write_http_response(
    stream: &mut tokio::net::TcpStream,
    status_line: &str,
    body_html: &str,
) -> AnycliResult<()> {
    let response = format!(
        "HTTP/1.1 {status_line}\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body_html}",
        body_html.len()
    );
    stream.write_all(response.as_bytes()).await?;
    stream.flush().await?;
    let _ = stream.shutdown().await;
    Ok(())
}

async fn wait_for_loopback_callback(
    listener: TcpListener,
    expected_state: &str,
    timeout: Duration,
) -> AnycliResult<String> {
    tokio::time::timeout(timeout, async {
        loop {
            let (mut stream, _) = listener.accept().await.map_err(|e| {
                AnycliError::io(format!("OAuth loopback callback accept failed: {e}"))
            })?;

            let mut reader = BufReader::new(&mut stream);
            let mut request_line = String::new();
            let bytes_read = reader.read_line(&mut request_line).await?;
            if bytes_read == 0 {
                continue;
            }

            // Drain HTTP headers before sending the response.
            loop {
                let mut line = String::new();
                let n = reader.read_line(&mut line).await?;
                if n == 0 || line == "\r\n" || line == "\n" {
                    break;
                }
            }

            let mut parts = request_line.split_whitespace();
            let method = parts.next().unwrap_or("");
            let target = parts.next().unwrap_or("");

            if !method.eq_ignore_ascii_case("GET") {
                let _ = write_http_response(
                    &mut stream,
                    "405 Method Not Allowed",
                    "<html><body><h1>Method Not Allowed</h1></body></html>",
                )
                .await;
                continue;
            }

            let Ok(parsed_req) = Url::parse(&format!("http://127.0.0.1{target}")) else {
                let _ = write_http_response(
                    &mut stream,
                    "400 Bad Request",
                    "<html><body><h1>Bad Request</h1></body></html>",
                )
                .await;
                continue;
            };

            if parsed_req.path() != "/callback" {
                let _ = write_http_response(
                    &mut stream,
                    "404 Not Found",
                    "<html><body><h1>Not Found</h1></body></html>",
                )
                .await;
                continue;
            }

            let mut code: Option<String> = None;
            let mut state: Option<String> = None;
            let mut oauth_error: Option<String> = None;
            let mut oauth_error_desc: Option<String> = None;

            for (k, v) in parsed_req.query_pairs() {
                match k.as_ref() {
                    "code" => code = Some(v.into_owned()),
                    "state" => state = Some(v.into_owned()),
                    "error" => oauth_error = Some(v.into_owned()),
                    "error_description" => oauth_error_desc = Some(v.into_owned()),
                    _ => {}
                }
            }

            if let Some(err_code) = oauth_error {
                let detail = oauth_error_desc.unwrap_or_default();
                let _ = write_http_response(
                    &mut stream,
                    "400 Bad Request",
                    "<html><body><h1>Authentication Failed</h1><p>You may close this window.</p></body></html>",
                )
                .await;
                return Err(AnycliError::auth_required(format!(
                    "Authorization server returned error '{err_code}': {detail}"
                )));
            }

            if state.as_deref() != Some(expected_state) {
                let _ = write_http_response(
                    &mut stream,
                    "400 Bad Request",
                    "<html><body><h1>Invalid OAuth State</h1><p>CSRF state validation failed.</p></body></html>",
                )
                .await;
                return Err(AnycliError::auth_required(
                    "OAuth callback CSRF state mismatch.",
                ));
            }

            let Some(auth_code) = code.filter(|c| !c.trim().is_empty()) else {
                let _ = write_http_response(
                    &mut stream,
                    "400 Bad Request",
                    "<html><body><h1>Missing Authorization Code</h1></body></html>",
                )
                .await;
                return Err(AnycliError::auth_required(
                    "OAuth callback did not include an authorization code.",
                ));
            };

            write_http_response(
                &mut stream,
                "200 OK",
                "<html><body><h1>Authentication Complete</h1><p>You may close this window and return to anycli.</p></body></html>",
            )
            .await?;

            return Ok(auth_code);
        }
    })
    .await
    .map_err(|_| {
        AnycliError::auth_required("Timed out waiting for OAuth browser callback.")
    })?
}

/// Runs the Codex-inspired OAuth 2.1 browser PKCE loopback login flow for an MCP server.
pub async fn login_oauth_server(
    paths: &AnycliPaths,
    creds: &CredentialStore,
    server: &McpServerConfig,
    mut opts: OAuthLoginOptions,
) -> AnycliResult<OAuthLoginResult> {
    let _ = paths;
    let raw_url = server.url.as_deref().ok_or_else(|| {
        AnycliError::validation(format!(
            "MCP server '{}' does not define a remote URL.",
            server.name
        ))
    })?;
    let server_url = validate_http_url(raw_url, "server url")?;

    let (cfg_client_id, cfg_client_secret, cfg_scopes, cfg_port) = match &server.auth {
        McpAuthConfig::Oauth {
            client_id,
            client_secret,
            scopes,
            callback_port,
        } => (
            client_id.clone(),
            client_secret.clone(),
            scopes.clone(),
            *callback_port,
        ),
        McpAuthConfig::None | McpAuthConfig::Bearer { .. } => (None, None, None, None),
    };

    let http_client = reqwest::Client::builder()
        .timeout(Duration::from_secs(30))
        .build()
        .map_err(|e| AnycliError::internal(format!("Failed to build HTTP client: {e}")))?;

    let challenge = probe_www_authenticate(&http_client, &server_url).await;
    let prm = discover_protected_resource_metadata(
        &http_client,
        &server_url,
        challenge.as_ref().and_then(|c| c.resource_metadata.as_deref()),
    )
    .await;

    let issuer_url = if let Some(issuer_raw) =
        prm.as_ref().and_then(|p| p.authorization_servers.first())
    {
        validate_http_url(issuer_raw, "authorization server")?
    } else {
        Url::parse(&origin_string(&server_url)?)
            .map_err(|e| AnycliError::validation(format!("Invalid issuer URL: {e}")))?
    };

    let as_meta = discover_authorization_server_metadata(&http_client, &issuer_url).await?;

    // Bind the loopback listener before Dynamic Client Registration so `redirect_uri` is exact.
    let bind_port = opts.callback_port.or(cfg_port).unwrap_or(0);
    let listener = TcpListener::bind(("127.0.0.1", bind_port))
        .await
        .map_err(|e| {
            AnycliError::io(format!(
                "Failed to bind local OAuth callback listener on 127.0.0.1:{bind_port}: {e}"
            ))
        })?;
    let local_port = listener
        .local_addr()
        .map_err(|e| AnycliError::io(format!("Failed to inspect callback listener address: {e}")))?
        .port();
    let redirect_uri = format!("http://127.0.0.1:{local_port}/callback");

    let (client_id, client_secret) = match cfg_client_id.filter(|s| !s.trim().is_empty()) {
        Some(cid) => (cid, cfg_client_secret),
        None => {
            let reg_endpoint = as_meta.registration_endpoint.as_deref().ok_or_else(|| {
                AnycliError::auth_required(format!(
                    "Server '{}' has no configured clientId and authorization server does not expose a registration_endpoint.",
                    server.name
                ))
            })?;
            let registered =
                register_dynamic_client(&http_client, reg_endpoint, &redirect_uri).await?;
            (registered.client_id, registered.client_secret)
        }
    };

    let resolved_scopes: Vec<String> = opts
        .scopes
        .take()
        .filter(|s| !s.is_empty())
        .or_else(|| cfg_scopes.filter(|s| !s.is_empty()))
        .or_else(|| {
            challenge
                .as_ref()
                .and_then(|c| c.scope.as_deref())
                .map(|s| s.split_whitespace().map(ToOwned::to_owned).collect())
                .filter(|v: &Vec<String>| !v.is_empty())
        })
        .or_else(|| {
            prm.as_ref()
                .map(|p| p.scopes_supported.clone())
                .filter(|v| !v.is_empty())
        })
        .or_else(|| {
            let s = as_meta.scopes_supported.clone();
            if s.is_empty() {
                None
            } else {
                Some(s)
            }
        })
        .unwrap_or_default();

    let (code_verifier, code_challenge) = generate_pkce_pair();
    let state = generate_state();
    let resource_indicator = prm
        .as_ref()
        .and_then(|p| p.resource.clone())
        .unwrap_or_else(|| normalize_resource_url(&server_url));

    let mut auth_url = validate_http_url(&as_meta.authorization_endpoint, "authorization_endpoint")?;
    {
        let mut pairs = auth_url.query_pairs_mut();
        pairs.append_pair("response_type", "code");
        pairs.append_pair("client_id", &client_id);
        pairs.append_pair("redirect_uri", &redirect_uri);
        pairs.append_pair("code_challenge", &code_challenge);
        pairs.append_pair("code_challenge_method", "S256");
        pairs.append_pair("state", &state);
        pairs.append_pair("resource", &resource_indicator);
        if !resolved_scopes.is_empty() {
            pairs.append_pair("scope", &resolved_scopes.join(" "));
        }
    }
    let authorization_url = auth_url.to_string();

    if let Some(callback) = opts.on_auth_url.take() {
        callback(&authorization_url);
    }

    if !opts.no_browser {
        let _ = open_browser(&authorization_url);
    }

    let timeout = Duration::from_millis(opts.timeout_ms.unwrap_or(DEFAULT_OAUTH_TIMEOUT_MS));
    let auth_code = wait_for_loopback_callback(listener, &state, timeout).await?;

    let token_endpoint =
        validate_http_url(&as_meta.token_endpoint, "token_endpoint")?.to_string();
    let mut form: Vec<(&str, String)> = vec![
        ("grant_type", "authorization_code".to_string()),
        ("code", auth_code),
        ("redirect_uri", redirect_uri),
        ("client_id", client_id.clone()),
        ("code_verifier", code_verifier),
        ("resource", resource_indicator),
    ];
    if let Some(secret) = client_secret.as_ref().filter(|s| !s.trim().is_empty()) {
        form.push(("client_secret", secret.clone()));
    }

    let token_resp = http_client
        .post(&token_endpoint)
        .form(&form)
        .send()
        .await
        .map_err(|e| {
            AnycliError::connection(format!(
                "Failed to exchange authorization code for '{}': {e}",
                server.name
            ))
        })?;

    if !token_resp.status().is_success() {
        let status = token_resp.status();
        let body = token_resp.text().await.unwrap_or_default();
        return Err(AnycliError::auth_required(format!(
            "OAuth token exchange failed for '{}' (HTTP {status}): {body}",
            server.name
        )));
    }

    let token_data: TokenEndpointResponse = token_resp.json().await.map_err(|e| {
        AnycliError::auth_required(format!(
            "Invalid OAuth token response for '{}': {e}",
            server.name
        ))
    })?;

    let stored_scope = token_data.scope.clone().or_else(|| {
        if resolved_scopes.is_empty() {
            None
        } else {
            Some(resolved_scopes.join(" "))
        }
    });
    let final_scopes = stored_scope
        .as_deref()
        .map(|s| s.split_whitespace().map(ToOwned::to_owned).collect::<Vec<_>>())
        .unwrap_or(resolved_scopes);

    let cred = StoredOAuthCredential {
        server_name: server.name.clone(),
        server_url: server_url.to_string(),
        access_token: token_data.access_token,
        refresh_token: token_data.refresh_token,
        token_type: token_data.token_type.or_else(|| Some("Bearer".to_string())),
        expires_at: compute_expires_at(token_data.expires_in),
        scope: stored_scope,
        client_id: Some(client_id),
        client_secret,
        token_endpoint: Some(token_endpoint),
        issuer: as_meta.issuer.or_else(|| Some(issuer_url.to_string())),
        updated_at: Utc::now().to_rfc3339(),
    };

    creds.set(cred)?;

    Ok(OAuthLoginResult {
        authenticated: true,
        server: server.name.clone(),
        authorization_url,
        scopes: final_scopes,
    })
}
