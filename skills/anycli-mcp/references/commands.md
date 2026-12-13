# anycli MCP Command Reference

Complete flag and subcommand reference for `anycli` MCP management, progressive tool discovery, authentication, and vault backups.

## Global Options

- `--json` — Pretty-printed JSON envelope (default).
- `--compact` — Single-line JSON envelope (recommended for agent calls).
- `--text` — Human-readable plain text output.
- Environment variable `ANYCLI_HOME` — Overrides the default `~/.anycli` home directory.

---

## Tool Discovery & Execution

### `anycli search <query>`

Searches only the cached MCP tool catalog across all enabled servers using `BM25FInvertedIndex` (`data.hits[]`).

- `--server <name>` — Filter results to a single server.
- `--limit <n>` — Maximum number of results to return.

### `anycli find <query>`

Runs unified BM25F discovery across both cached MCP tools (`data.tools[]`) and global/local Agent Skills (`data.skills[]`), returning combined ranked entries in `data.hits[]`.

- `--server <name>` — Restrict search to tools from a single server.
- `--type <all|tools|skills>` — Scope search to tools, skills, or both.
- `--limit <n>` — Maximum number of results to return.

### `anycli tools list [server]`

Lists cached tools for all servers or a specific `<server>`.

### `anycli tools schema <server/tool>`

Returns the complete `inputSchema` and metadata for `<server/tool>` from cache (or refreshes if requested).

### `anycli call <server/tool>`

Invokes an MCP tool through its configured transport (`stdio`, `http`, or `sse`).

- `--args <json>` (alias `--json <json>`) — JSON object string containing tool arguments.
- `--args-file <path>` — Path to a JSON file containing tool arguments.
- `--stdin` — Read the JSON arguments object from standard input (for Bash pipelines).
- `--arg <key=val>` — Set individual scalar/JSON key-value pairs (repeatable).
- `--timeout <ms>` — Per-call timeout override in milliseconds.

## Composable Bash Pipeline Examples

Chain multiple `anycli` commands in one shell invocation to pass outputs directly between tools and avoid intermediate LLM turns:

```bash
# 1. Discover top matching MCP tools and inspect their schemas in one command
anycli search "kubernetes pod logs" --compact \
  | jq -r '.data.hits[:2][].ref' \
  | xargs -I{} anycli tools schema {} --compact

# 2. Pipe output of one MCP call directly into the next tool via jq + --stdin
anycli call linear/search_issues --args '{"query":"auth timeout"}' --compact \
  | jq -c '{issueId: (.data.issues[0].id)}' \
  | anycli call linear/get_issue_comments --stdin --compact

# 3. Batch multiple calls in a local loop and summarize only needed fields
anycli call github/list_repos --args '{"org":"acme"}' --compact \
  | jq -r '.data.repos[].name' \
  | while read -r repo; do
      anycli call github/list_pull_requests --args "{\"owner\":\"acme\",\"repo\":\"$repo\"}" --compact \
        | jq -c "{repo: \"$repo\", open_prs: (.data.prs | length)}"
    done
```

### `anycli sync [server]`

Connects to enabled MCP servers (or `[server]`), fetches `tools`, `resources`, and `prompts`, and updates `~/.anycli/cache/tools.json`.

---

## MCP Server Management

### `anycli mcp list`

Lists all configured servers with secrets redacted (`envKeys`, `headerKeys`, `hasToken`, `hasClientId`, `hasClientSecret`).

### `anycli mcp add <name>`

Registers an MCP server in the encrypted vault (`vault/servers.enc`).

Common options:
- `--transport <stdio|http|sse>` — Server transport type.
- `--description <text>` — Short description indexed for discovery.
- `--tags <csv>` — Comma-separated tags.
- `--timeout <ms>` — Default request timeout.

Stdio options:
- `--command <cmd>` — Executable to spawn.
- `--args <csv|repeated>` — Command arguments.
- `--cwd <dir>` — Working directory.
- `--env <KEY=VALUE>` — Environment variable (stored encrypted; repeatable).

Remote (`http` / `sse`) options:
- `--url <url>` — Remote MCP endpoint URL.
- `--header <KEY:VALUE>` — Static HTTP header (stored encrypted; repeatable).
- `--header-env <HEADER=ENV_VAR>` — Resolve header value from host environment variable at runtime.
- `--auth <none|bearer|oauth>` — Authentication strategy.
- `--token <secret>` — Static bearer token (for `--auth bearer`).
- `--token-env <ENV_VAR>` — Environment variable holding bearer token.
- `--client-id <id>` — Optional pre-registered OAuth client ID.
- `--client-secret <secret>` — Optional OAuth client secret.
- `--scopes <csv>` — Comma-separated OAuth scopes.
- `--callback-port <port>` — Preferred localhost OAuth callback port.

### `anycli mcp enable <name>` / `anycli mcp disable <name>`

Toggles whether a server is included in `sync`, `find`, and `call`.

### `anycli mcp remove <name>`

Deletes the server definition and any stored OAuth credentials for `<name>`.

### `anycli mcp import-from <source>`

Imports existing MCP server definitions from agent configs (such as `claude`, `codex`, `cursor`, `gemini`, or a file path) into the `anycli` encrypted vault.

---

## OAuth 2.1 & Credential Management

### `anycli mcp login <server>`

Runs an interactive browser-based OAuth 2.1 Authorization Code + PKCE (`S256`) loopback flow and stores tokens encrypted in `vault/credentials.enc`. Supports Dynamic Client Registration (RFC 7591) when no static `--client-id` is configured.

### `anycli mcp logout <server>`

Revokes/deletes local OAuth tokens for `<server>` from the vault.

### `anycli mcp auth-status [server]`

Reports current authentication state for one or all servers:
- `authenticated` — Valid OAuth token present.
- `expired_refreshable` — Access token expired; refresh token available.
- `expired` — Access token expired and cannot refresh automatically.
- `unauthenticated` — OAuth configured, no token stored yet.
- `bearer` / `env_bearer` — Static or env-backed bearer auth configured.
- `none` — No auth required.

---

## Vault, Diagnostics & Portable Backups

### `anycli init`

Initializes `~/.anycli`, generates `master.key` (`0600`) if missing, creates default `config.json`, and prepares empty encrypted vault files.

### `anycli doctor`

Checks `master.key` permissions (`0600`), home directory permissions (`0700`), `config.json`, vault decryption (`servers.enc`, `credentials.enc`), cache status, and global skill symlinks/copies.

### `anycli export --out <file.anycli.enc>`

Exports servers, skills, and OAuth tokens (included by default; pass `--exclude-credentials` to omit them) into a password-encrypted `.anycli.enc` bundle (`scrypt` + `AES-256-GCM`).

- `--only <all|mcps|skills>` — Limit exported scope.
- `--include-credentials` / `--exclude-credentials` — Control whether stored OAuth credentials are included (default: included).

### `anycli import <file.anycli.enc>`

Decrypts and restores a portable bundle.

- `--only <all|mcps|skills>` — Limit imported scope.
- `--strategy <merge|overwrite|skip>` — Conflict resolution policy.
- `--dry-run` — Preview changes without modifying the vault or disk.
