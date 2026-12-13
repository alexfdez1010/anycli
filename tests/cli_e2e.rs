use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

use serde_json::{json, Value};
use tempfile::TempDir;

const BIN: &str = env!("CARGO_BIN_EXE_anycli");

struct CliEnv {
    _root: TempDir,
    anycli_home: PathBuf,
    user_home: PathBuf,
}

impl CliEnv {
    fn new() -> Self {
        let root = TempDir::new().expect("failed to create temp dir");
        let anycli_home = root.path().join("anycli_home");
        let user_home = root.path().join("user_home");
        fs::create_dir_all(&user_home).expect("failed to create user_home");
        Self {
            _root: root,
            anycli_home,
            user_home,
        }
    }

    fn run(&self, args: &[&str]) -> Output {
        self.run_with_env_and_stdin(args, &[], None)
    }

    fn run_with_stdin(&self, args: &[&str], stdin_data: &str) -> Output {
        self.run_with_env_and_stdin(args, &[], Some(stdin_data))
    }

    fn run_with_env(&self, args: &[&str], extra_env: &[(&str, &str)]) -> Output {
        self.run_with_env_and_stdin(args, extra_env, None)
    }

    fn run_with_env_and_stdin(
        &self,
        args: &[&str],
        extra_env: &[(&str, &str)],
        stdin_data: Option<&str>,
    ) -> Output {
        let mut cmd = Command::new(BIN);
        cmd.args(args)
            .env("ANYCLI_HOME", &self.anycli_home)
            .env("HOME", &self.user_home)
            .env_remove("ANYCLI_MASTER_KEY")
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());

        for (k, v) in extra_env {
            cmd.env(k, v);
        }

        if stdin_data.is_some() {
            cmd.stdin(Stdio::piped());
        } else {
            cmd.stdin(Stdio::null());
        }

        let mut child = cmd.spawn().expect("failed to spawn anycli binary");
        if let Some(input) = stdin_data {
            let mut stdin = child.stdin.take().expect("stdin handle missing");
            stdin
                .write_all(input.as_bytes())
                .expect("failed writing stdin");
        }

        child.wait_with_output().expect("failed waiting on anycli")
    }

    fn run_json_ok(&self, args: &[&str]) -> Value {
        let output = self.run(args);
        let code = output.status.code().unwrap_or(-1);
        let stdout = String::from_utf8_lossy(&output.stdout);
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert_eq!(
            code, 0,
            "expected exit 0 for {:?}, got {code}\nstdout:\n{stdout}\nstderr:\n{stderr}",
            args
        );
        let parsed: Value = serde_json::from_str(&stdout).unwrap_or_else(|e| {
            panic!(
                "expected valid JSON stdout for {:?}: {e}\nstdout:\n{stdout}",
                args
            )
        });
        assert_eq!(
            parsed["ok"],
            Value::Bool(true),
            "expected ok=true: {parsed}"
        );
        parsed
    }

    fn run_json_err(&self, args: &[&str], expected_exit: i32, expected_code: &str) -> Value {
        let output = self.run(args);
        let code = output.status.code().unwrap_or(-1);
        let stdout = String::from_utf8_lossy(&output.stdout);
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert_eq!(
            code, expected_exit,
            "expected exit {expected_exit} for {:?}, got {code}\nstdout:\n{stdout}\nstderr:\n{stderr}",
            args
        );
        let parsed: Value = serde_json::from_str(&stdout).unwrap_or_else(|e| {
            panic!(
                "expected valid JSON error stdout for {:?}: {e}\nstdout:\n{stdout}",
                args
            )
        });
        assert_eq!(
            parsed["ok"],
            Value::Bool(false),
            "expected ok=false: {parsed}"
        );
        assert_eq!(
            parsed["error"]["code"],
            Value::String(expected_code.to_string()),
            "unexpected error code: {parsed}"
        );
        parsed
    }
}

fn write_mock_stdio_mcp_server(dir: &Path) -> PathBuf {
    let script_path = dir.join("mock_mcp_server.py");
    let script = r#"#!/usr/bin/env python3
import json
import sys

for line in sys.stdin:
    line = line.strip()
    if not line:
        continue
    msg = json.loads(line)
    msg_id = msg.get("id")
    method = msg.get("method")
    params = msg.get("params") or {}

    if msg_id is None:
        # Notification
        continue

    if method == "initialize":
        resp = {
            "jsonrpc": "2.0",
            "id": msg_id,
            "result": {
                "protocolVersion": "2025-03-26",
                "capabilities": {"tools": {}, "resources": {}, "prompts": {}},
                "serverInfo": {"name": "py-mock-server", "version": "1.2.3"},
            },
        }
    elif method == "tools/list":
        resp = {
            "jsonrpc": "2.0",
            "id": msg_id,
            "result": {
                "tools": [
                    {
                        "name": "echo_text",
                        "description": "Echoes a greeting string back to the caller",
                        "inputSchema": {
                            "type": "object",
                            "properties": {
                                "text": {"type": "string", "description": "Text to echo"}
                            },
                            "required": ["text"],
                        },
                        "annotations": {"readOnlyHint": True},
                    },
                    {
                        "name": "sum_numbers",
                        "description": "Adds two numeric values together",
                        "inputSchema": {
                            "type": "object",
                            "properties": {
                                "a": {"type": "number"},
                                "b": {"type": "number"},
                            },
                            "required": ["a", "b"],
                        },
                    },
                ]
            },
        }
    elif method == "tools/call":
        tool_name = params.get("name")
        arguments = params.get("arguments") or {}
        if tool_name == "echo_text":
            text = arguments.get("text", "")
            resp = {
                "jsonrpc": "2.0",
                "id": msg_id,
                "result": {
                    "content": [{"type": "text", "text": json.dumps({"echo": text})}],
                    "echo": text,
                },
            }
        elif tool_name == "sum_numbers":
            a = arguments.get("a", 0)
            b = arguments.get("b", 0)
            resp = {
                "jsonrpc": "2.0",
                "id": msg_id,
                "result": {
                    "content": [{"type": "text", "text": str(a + b)}],
                    "sum": a + b,
                },
            }
        else:
            resp = {
                "jsonrpc": "2.0",
                "id": msg_id,
                "error": {"code": -32601, "message": f"Unknown tool: {tool_name}"},
            }
    elif method == "resources/list":
        resp = {
            "jsonrpc": "2.0",
            "id": msg_id,
            "result": {
                "resources": [
                    {
                        "uri": "mock://docs/readme",
                        "name": "Mock Readme",
                        "description": "Test resource",
                        "mimeType": "text/plain",
                    }
                ]
            },
        }
    elif method == "resources/read":
        uri = params.get("uri")
        resp = {
            "jsonrpc": "2.0",
            "id": msg_id,
            "result": {
                "contents": [
                    {"uri": uri, "mimeType": "text/plain", "text": "hello resource"}
                ]
            },
        }
    elif method == "prompts/list":
        resp = {
            "jsonrpc": "2.0",
            "id": msg_id,
            "result": {
                "prompts": [
                    {
                        "name": "greet_prompt",
                        "description": "Greeting prompt template",
                        "arguments": [{"name": "who", "required": True}],
                    }
                ]
            },
        }
    elif method == "prompts/get":
        who = (params.get("arguments") or {}).get("who", "world")
        resp = {
            "jsonrpc": "2.0",
            "id": msg_id,
            "result": {
                "description": "Greeting",
                "messages": [
                    {
                        "role": "user",
                        "content": {"type": "text", "text": f"Hello, {who}!"},
                    }
                ],
            },
        }
    else:
        resp = {
            "jsonrpc": "2.0",
            "id": msg_id,
            "error": {"code": -32601, "message": f"Method not found: {method}"},
        }

    sys.stdout.write(json.dumps(resp) + "\n")
    sys.stdout.flush()
"#;
    fs::write(&script_path, script).expect("failed writing mock stdio mcp server");
    script_path
}

#[test]
fn test_init_status_doctor_and_clap_errors() {
    let env = CliEnv::new();

    // Help and version exit 0
    let help_out = env.run(&["--help"]);
    assert_eq!(help_out.status.code(), Some(0));
    let ver_out = env.run(&["--version"]);
    assert_eq!(ver_out.status.code(), Some(0));

    // Invalid clap args emit JSON error envelope with exit code 2
    let bad_cli = env.run_json_err(&["--unknown-flag"], 2, "VALIDATION_ERROR");
    assert!(bad_cli["error"]["message"].as_str().is_some());

    // Invalid clap args with --text exit 2 without JSON envelope
    let bad_cli_text = env.run(&["--text", "--unknown-flag"]);
    assert_eq!(bad_cli_text.status.code(), Some(2));
    assert!(bad_cli_text.stdout.is_empty());
    assert!(!bad_cli_text.stderr.is_empty());

    // Non-mutating status before init
    let status_before = env.run_json_ok(&["status", "--compact"]);
    assert_eq!(status_before["data"]["initialized"], json!(false));
    assert!(!env.anycli_home.exists());

    // Initialize home
    let init_res = env.run_json_ok(&["init", "--compact"]);
    assert_eq!(init_res["command"], json!("init"));
    assert_eq!(init_res["data"]["masterKeyCreated"], json!(true));
    assert!(env.anycli_home.join("master.key").is_file());
    assert!(env.anycli_home.join("config.json").is_file());
    assert!(env.anycli_home.join("vault").join("servers.enc").is_file());
    assert!(env
        .anycli_home
        .join("vault")
        .join("credentials.enc")
        .is_file());

    // Doctor reports healthy: true
    let doctor_res = env.run_json_ok(&["doctor", "--compact"]);
    assert_eq!(doctor_res["command"], json!("doctor"));
    assert_eq!(doctor_res["data"]["healthy"], json!(true));
    let checks = doctor_res["data"]["checks"]
        .as_array()
        .expect("checks should be an array");
    assert!(checks.iter().all(|c| c["ok"] == json!(true)));

    // Status after init
    let status_after = env.run_json_ok(&["status"]);
    assert_eq!(status_after["data"]["initialized"], json!(true));
}

#[test]
fn test_stdio_mcp_lifecycle_find_schema_call_and_stdin_pipeline() {
    let env = CliEnv::new();
    env.run_json_ok(&["init"]);

    let script_dir = TempDir::new().expect("temp dir for mock server");
    let script_path = write_mock_stdio_mcp_server(script_dir.path());
    let script_str = script_path.to_string_lossy().into_owned();

    // Add stdio server with trailing `--` and env secret
    let add_res = env.run_json_ok(&[
        "mcp",
        "add",
        "py-mock",
        "--description",
        "Python mock MCP server",
        "--tags",
        "mock,python",
        "--env",
        "API_SECRET=super-secret-env-value",
        "--",
        "python3",
        &script_str,
    ]);
    assert_eq!(add_res["data"]["syncStatus"], json!("synced"));
    assert_eq!(add_res["data"]["toolCount"], json!(2));
    assert_eq!(add_res["data"]["resourceCount"], json!(1));
    assert_eq!(add_res["data"]["promptCount"], json!(1));

    // Add bearer server to verify secret redaction
    let add_bearer = env.run_json_ok(&[
        "mcp",
        "add",
        "bearer-mock",
        "--url",
        "https://example.com/mcp",
        "--auth",
        "bearer",
        "--token",
        "top-secret-bearer-token",
        "--no-sync",
    ]);
    assert_eq!(add_bearer["data"]["syncStatus"], json!("skipped"));

    // List servers must never leak secrets
    let list_out = env.run(&["mcp", "list", "--compact"]);
    assert_eq!(list_out.status.code(), Some(0));
    let list_raw = String::from_utf8_lossy(&list_out.stdout);
    assert!(!list_raw.contains("super-secret-env-value"));
    assert!(!list_raw.contains("top-secret-bearer-token"));
    let list_json: Value = serde_json::from_str(&list_raw).expect("valid json");
    assert_eq!(list_json["data"].as_array().map(Vec::len), Some(2));

    // Get server details
    let get_res = env.run_json_ok(&["mcp", "get", "py-mock"]);
    assert_eq!(get_res["data"]["cachedToolCount"], json!(2));
    assert_eq!(get_res["data"]["server"]["envKeys"], json!(["API_SECRET"]));

    // Test live connectivity
    let test_res = env.run_json_ok(&["mcp", "test", "py-mock"]);
    assert_eq!(test_res["data"]["connected"], json!(true));
    assert_eq!(
        test_res["data"]["serverInfo"]["name"],
        json!("py-mock-server")
    );
    assert_eq!(test_res["data"]["toolCount"], json!(2));

    // Explicit sync
    let sync_res = env.run_json_ok(&["sync", "py-mock", "--compact"]);
    assert_eq!(sync_res["data"]["synced"], json!(1));
    assert_eq!(sync_res["data"]["failed"], json!(0));

    // Find & search
    let find_res = env.run_json_ok(&["find", "echo greeting", "--server", "py-mock"]);
    let tools = find_res["data"]["tools"].as_array().expect("tools array");
    assert!(!tools.is_empty());
    assert_eq!(tools[0]["ref"], json!("py-mock/echo_text"));
    assert!(find_res["data"]["skills"]
        .as_array()
        .expect("skills array")
        .is_empty());
    let hits = find_res["data"]["hits"].as_array().expect("hits array");
    assert_eq!(hits[0]["kind"], json!("tool"));

    let search_res = env.run_json_ok(&["search", "sum numeric"]);
    assert_eq!(
        search_res["data"]["hits"][0]["ref"],
        json!("py-mock/sum_numbers")
    );

    // Tools list & schema (both `server/tool` and `server tool`)
    let tools_list = env.run_json_ok(&["tools", "list", "py-mock"]);
    assert_eq!(tools_list["data"]["count"], json!(2));

    let schema_slash = env.run_json_ok(&["tools", "schema", "py-mock/echo_text"]);
    assert_eq!(schema_slash["data"]["name"], json!("echo_text"));
    assert_eq!(
        schema_slash["data"]["inputSchema"]["required"],
        json!(["text"])
    );
    assert_eq!(
        schema_slash["data"]["annotations"]["readOnlyHint"],
        json!(true)
    );

    let schema_space = env.run_json_ok(&["tools", "schema", "py-mock", "sum_numbers"]);
    assert_eq!(schema_space["data"]["ref"], json!("py-mock/sum_numbers"));

    // Call with --args
    let call_args = env.run_json_ok(&[
        "call",
        "py-mock/echo_text",
        "--args",
        r#"{"text":"hello-args"}"#,
        "--compact",
    ]);
    assert_eq!(call_args["data"]["echo"], json!("hello-args"));

    // Call with --json <JSON_OBJECT> alias
    let call_json_alias = env.run_json_ok(&[
        "call",
        "py-mock/echo_text",
        "--json",
        r#"{"text":"hello-json-alias"}"#,
    ]);
    assert_eq!(call_json_alias["data"]["echo"], json!("hello-json-alias"));

    // Call with --arg key=val (numeric parsing)
    let call_kv = env.run_json_ok(&[
        "call",
        "py-mock",
        "sum_numbers",
        "--arg",
        "a=15",
        "--arg",
        "b=27",
    ]);
    assert_eq!(call_kv["data"]["sum"], json!(42));

    // Call piping JSON via stdin (`--stdin`) for Bash pipelines
    let stdin_out = env.run_with_stdin(
        &["call", "py-mock/echo_text", "--stdin", "--compact"],
        r#"{"text":"from-stdin-pipeline"}"#,
    );
    assert_eq!(stdin_out.status.code(), Some(0));
    let stdin_json: Value =
        serde_json::from_slice(&stdin_out.stdout).expect("valid stdin call JSON");
    assert_eq!(stdin_json["ok"], json!(true));
    assert_eq!(stdin_json["data"]["echo"], json!("from-stdin-pipeline"));

    // Resources and prompts
    let res_list = env.run_json_ok(&["resources", "list", "py-mock"]);
    assert_eq!(res_list["data"]["count"], json!(1));
    let res_read = env.run_json_ok(&["resources", "read", "py-mock", "mock://docs/readme"]);
    assert_eq!(
        res_read["data"]["contents"][0]["text"],
        json!("hello resource")
    );

    let prompts_list = env.run_json_ok(&["prompts", "list", "py-mock"]);
    assert_eq!(prompts_list["data"]["count"], json!(1));
    let prompt_get = env.run_json_ok(&[
        "prompts",
        "get",
        "py-mock",
        "greet_prompt",
        "--args",
        r#"{"who":"Ada"}"#,
    ]);
    assert_eq!(
        prompt_get["data"]["messages"][0]["content"]["text"],
        json!("Hello, Ada!")
    );

    // Disable / enable / remove
    let disabled = env.run_json_ok(&["mcp", "disable", "py-mock"]);
    assert_eq!(disabled["data"]["enabled"], json!(false));
    env.run_json_err(&["call", "py-mock/echo_text"], 2, "VALIDATION_ERROR");

    let enabled = env.run_json_ok(&["mcp", "enable", "py-mock"]);
    assert_eq!(enabled["data"]["enabled"], json!(true));

    let removed = env.run_json_ok(&["mcp", "remove", "py-mock"]);
    assert_eq!(removed["data"]["removed"], json!(true));
    assert_eq!(removed["data"]["catalogRemoved"], json!(true));
}

#[test]
fn test_exit_codes_not_found_validation_and_auth_required() {
    let env = CliEnv::new();
    env.run_json_ok(&["init"]);

    // 4 (NOT_FOUND): missing server and missing tool
    env.run_json_err(&["tools", "schema", "missing/tool"], 4, "NOT_FOUND");
    env.run_json_err(
        &["call", "missing-server/some_tool", "--args", "{}"],
        4,
        "NOT_FOUND",
    );

    // Register a stdio server for invalid-arg validation checks
    let script_dir = TempDir::new().expect("temp dir");
    let script_path = write_mock_stdio_mcp_server(script_dir.path());
    env.run_json_ok(&[
        "mcp",
        "add",
        "py-mock",
        "--",
        "python3",
        &script_path.to_string_lossy(),
    ]);

    // 4 (NOT_FOUND): missing tool on registered server
    env.run_json_err(
        &["call", "py-mock/does_not_exist", "--args", "{}"],
        4,
        "NOT_FOUND",
    );

    // 2 (VALIDATION_ERROR): invalid JSON in --args, --arg, and --stdin
    env.run_json_err(
        &["call", "py-mock/echo_text", "--args", "{bad-json"],
        2,
        "VALIDATION_ERROR",
    );
    env.run_json_err(
        &["call", "py-mock/echo_text", "--arg", "missing_equals"],
        2,
        "VALIDATION_ERROR",
    );
    let bad_stdin = env.run_with_stdin(&["call", "py-mock/echo_text", "--stdin"], "not-json");
    assert_eq!(bad_stdin.status.code(), Some(2));
    let bad_stdin_json: Value = serde_json::from_slice(&bad_stdin.stdout).expect("json error");
    assert_eq!(bad_stdin_json["error"]["code"], json!("VALIDATION_ERROR"));

    // 3 (AUTH_REQUIRED): unauthenticated OAuth server
    env.run_json_ok(&[
        "mcp",
        "add",
        "oauth-srv",
        "--url",
        "https://mcp.example.com/mcp",
        "--auth",
        "oauth",
        "--no-sync",
    ]);
    let auth_status = env.run_json_ok(&["mcp", "auth-status", "oauth-srv"]);
    assert_eq!(auth_status["data"]["state"], json!("unauthenticated"));

    env.run_json_err(&["sync", "oauth-srv"], 3, "AUTH_REQUIRED");
    env.run_json_err(&["call", "oauth-srv/some_tool"], 3, "AUTH_REQUIRED");
}

#[test]
fn test_skills_validate_bundled_and_progressive_disclosure() {
    let env = CliEnv::new();
    env.run_json_ok(&["init"]);

    let repo_root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let bundled_skills = [
        repo_root.join("skills/anycli-mcp"),
        repo_root.join("skills/anycli-skills"),
        repo_root.join("skills/optional/anycli-autolearn"),
    ];

    for skill_dir in &bundled_skills {
        let dir_str = skill_dir.to_string_lossy().into_owned();
        let res = env.run_json_ok(&["skills", "validate", &dir_str, "--compact"]);
        assert_eq!(
            res["data"]["valid"],
            json!(true),
            "expected valid=true for {dir_str}: {res}"
        );
        assert_eq!(
            res["data"]["errors"],
            json!([]),
            "expected no errors for {dir_str}: {res}"
        );
        assert_eq!(
            res["data"]["warnings"],
            json!([]),
            "expected no warnings for {dir_str}: {res}"
        );
    }

    // Add a skill and verify Level 1/2/3 + unified find + remove
    let mcp_skill_dir = repo_root.join("skills/anycli-mcp");
    let add_res = env.run_json_ok(&[
        "skills",
        "add",
        &mcp_skill_dir.to_string_lossy(),
        "--compact",
    ]);
    assert_eq!(add_res["data"]["name"], json!("anycli-mcp"));
    assert_eq!(add_res["data"]["validation"]["valid"], json!(true));

    // Verify synced to ~/.agents/skills and ~/.claude/skills
    assert!(env
        .user_home
        .join(".agents/skills/anycli-mcp/SKILL.md")
        .exists());
    assert!(env
        .user_home
        .join(".claude/skills/anycli-mcp/SKILL.md")
        .exists());

    // Level 1 list & search
    let list_res = env.run_json_ok(&["skills", "list"]);
    assert!(list_res["data"]["count"].as_u64().unwrap_or(0) >= 1);

    let search_res = env.run_json_ok(&["skills", "search", "progressive discovery oauth"]);
    let hits = search_res["data"]["hits"].as_array().expect("hits array");
    assert!(!hits.is_empty());
    assert_eq!(hits[0]["name"], json!("anycli-mcp"));

    // Unified find across skills
    let find_skill = env.run_json_ok(&["find", "oauth", "--type", "skills"]);
    assert_eq!(find_skill["data"]["skills"][0]["name"], json!("anycli-mcp"));
    assert_eq!(find_skill["data"]["hits"][0]["kind"], json!("skill"));

    // Level 2 read
    let read_res = env.run_json_ok(&["skills", "read", "anycli-mcp"]);
    assert_eq!(read_res["data"]["name"], json!("anycli-mcp"));
    assert!(read_res["data"]["body"]
        .as_str()
        .is_some_and(|b| b.contains("Three-Step Tool Workflow")));

    // Level 3 resource
    let resource_res =
        env.run_json_ok(&["skills", "resource", "anycli-mcp", "references/commands.md"]);
    assert_eq!(resource_res["data"]["skill"], json!("anycli-mcp"));
    assert_eq!(
        resource_res["data"]["relativePath"],
        json!("references/commands.md")
    );
    assert!(resource_res["data"]["content"]
        .as_str()
        .is_some_and(|c| c.contains("anycli MCP Command Reference")));

    // Rebuild index explicitly
    let index_res = env.run_json_ok(&["skills", "index"]);
    assert!(index_res["data"]["count"].as_u64().unwrap_or(0) >= 1);

    // Remove skill
    let remove_res = env.run_json_ok(&["skills", "remove", "anycli-mcp"]);
    assert_eq!(remove_res["data"]["removed"], json!(true));
    assert!(!env.anycli_home.join("skills/anycli-mcp").exists());
}

#[test]
fn test_export_and_import_roundtrip() {
    let source_env = CliEnv::new();
    source_env.run_json_ok(&["init"]);

    let script_dir = TempDir::new().expect("temp dir");
    let script_path = write_mock_stdio_mcp_server(script_dir.path());
    source_env.run_json_ok(&[
        "mcp",
        "add",
        "py-mock",
        "--description",
        "Exported mock server",
        "--",
        "python3",
        &script_path.to_string_lossy(),
    ]);

    let repo_root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    source_env.run_json_ok(&[
        "skills",
        "add",
        &repo_root.join("skills/anycli-skills").to_string_lossy(),
        "--no-sync",
    ]);

    let bundle_dir = TempDir::new().expect("bundle temp dir");
    let bundle_path = bundle_dir.path().join("backup.anycli.enc");
    let bundle_str = bundle_path.to_string_lossy().into_owned();

    let export_out = source_env.run_with_env(
        &[
            "export",
            "--out",
            &bundle_str,
            "--password-env",
            "ANYCLI_TEST_BUNDLE_PW",
            "--compact",
        ],
        &[("ANYCLI_TEST_BUNDLE_PW", "correct-horse-battery-staple")],
    );
    assert_eq!(export_out.status.code(), Some(0));
    let export_json: Value = serde_json::from_slice(&export_out.stdout).expect("valid export json");
    assert_eq!(export_json["ok"], json!(true));
    assert_eq!(export_json["data"]["serversCount"], json!(1));
    assert_eq!(export_json["data"]["skillsCount"], json!(1));
    assert!(bundle_path.is_file());

    // Restore into a fresh ANYCLI_HOME
    let target_env = CliEnv::new();

    // Dry-run import should not mutate target_env
    let dry_out = target_env.run_with_env(
        &[
            "import",
            &bundle_str,
            "--password-env",
            "ANYCLI_TEST_BUNDLE_PW",
            "--dry-run",
            "--compact",
        ],
        &[("ANYCLI_TEST_BUNDLE_PW", "correct-horse-battery-staple")],
    );
    assert_eq!(dry_out.status.code(), Some(0));
    let dry_json: Value = serde_json::from_slice(&dry_out.stdout).expect("valid dry-run json");
    assert_eq!(dry_json["data"]["dryRun"], json!(true));
    assert_eq!(dry_json["data"]["servers"]["imported"], json!(["py-mock"]));
    assert_eq!(
        dry_json["data"]["skills"]["imported"],
        json!(["anycli-skills"])
    );
    assert!(!target_env.anycli_home.exists());

    // Real import with --strategy overwrite
    let import_out = target_env.run_with_env(
        &[
            "import",
            &bundle_str,
            "--password-env",
            "ANYCLI_TEST_BUNDLE_PW",
            "--strategy",
            "overwrite",
            "--compact",
        ],
        &[("ANYCLI_TEST_BUNDLE_PW", "correct-horse-battery-staple")],
    );
    assert_eq!(import_out.status.code(), Some(0));
    let import_json: Value = serde_json::from_slice(&import_out.stdout).expect("valid import json");
    assert_eq!(import_json["data"]["dryRun"], json!(false));
    assert_eq!(
        import_json["data"]["servers"]["imported"],
        json!(["py-mock"])
    );
    assert_eq!(
        import_json["data"]["skills"]["imported"],
        json!(["anycli-skills"])
    );

    // Re-importing with overwrite marks existing items under overwritten
    let overwrite_out = target_env.run_with_env(
        &[
            "import",
            &bundle_str,
            "--password-env",
            "ANYCLI_TEST_BUNDLE_PW",
            "--strategy",
            "overwrite",
            "--compact",
        ],
        &[("ANYCLI_TEST_BUNDLE_PW", "correct-horse-battery-staple")],
    );
    assert_eq!(overwrite_out.status.code(), Some(0));
    let overwrite_json: Value =
        serde_json::from_slice(&overwrite_out.stdout).expect("valid overwrite json");
    assert_eq!(
        overwrite_json["data"]["servers"]["overwritten"],
        json!(["py-mock"])
    );
    assert_eq!(
        overwrite_json["data"]["skills"]["overwritten"],
        json!(["anycli-skills"])
    );

    // Verify restored server and skill work in target_env
    let call_restored = target_env.run_json_ok(&[
        "call",
        "py-mock/echo_text",
        "--args",
        r#"{"text":"restored"}"#,
    ]);
    assert_eq!(call_restored["data"]["echo"], json!("restored"));

    let read_restored_skill = target_env.run_json_ok(&["skills", "read", "anycli-skills"]);
    assert_eq!(read_restored_skill["data"]["name"], json!("anycli-skills"));
}
