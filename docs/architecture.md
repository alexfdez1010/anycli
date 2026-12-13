# anycli Architecture

`anycli` is an agent-first local CLI hub that consolidates Model Context Protocol (MCP) servers, OAuth 2.1 credentials, progressive tool discovery, and global Agent Skills into a single local control plane.

---

## Design Principles

1. **Progressive Disclosure First** — AI agents never pay the token cost of loading hundreds of MCP tool schemas or dozens of full `SKILL.md` guides into context at startup. Both MCP tools and Agent Skills expose lightweight search metadata first, full schemas or instructions second, and raw resources or invocation third.
2. **Single Encrypted Source of Truth** — Server definitions, environment variables, headers, and OAuth tokens live once in `~/.anycli/vault/` rather than being duplicated across per-agent JSON config files.
3. **Structured Machine Output** — Every command emits a deterministic JSON envelope (`--json` or `--compact`) with stable exit codes so agents can branch reliably without brittle regex parsing.
4. **Zero-Config Local State** — All runtime state lives under `ANYCLI_HOME` (default `~/.anycli`), with atomic file writes and cross-process file locking.

---

## High-Level Component Diagram

```mermaid
flowchart LR
  Agents["AI Coding Agents<br/>(Claude Code, Codex, Cursor, Gemini, Antigravity)"]
  CLI["anycli CLI<br/>(JSON Envelopes + Exit Codes)"]
  Vault["Encrypted Vault<br/>(servers.enc + credentials.enc)"]
  OAuth["OAuth 2.1 PKCE Engine<br/>(Loopback + Dynamic Registration + Refresh Lock)"]
  MCP["Upstream MCP Servers<br/>(stdio / HTTP / SSE)"]
  Catalog["Tool Catalog Cache<br/>(cache/tools.json + BM25 Search)"]
  Warehouse["Canonical Skills Warehouse<br/>(~/.anycli/skills + cache/skills.json)"]
  Targets["Global Agent Skill Targets<br/>(.agents, .claude, .codex, .gemini, .cursor)"]

  Agents -->|"3-step discovery & skills CLI"| CLI
  CLI --> Vault
  CLI --> OAuth
  CLI --> Catalog
  CLI --> Warehouse
  OAuth -->|"Token refresh & loopback callback"| MCP
  CLI -->|"Tool calls & sync"| MCP
  Warehouse -->|"Symlink or copy sync"| Targets
```

---

## Storage Layout (`ANYCLI_HOME`)

`ANYCLI_HOME` defaults to `~/.anycli` and can be overridden per invocation via `ANYCLI_HOME=/custom/path`:

```text
~/.anycli/
├── app/                     # Optional self-managed installation directory
├── master.key               # 32-byte random master key (mode 0600)
├── config.json              # Non-secret configuration (skillRoots, globalSyncTargets, timeouts)
├── vault/
│   ├── servers.enc          # AES-256-GCM encrypted MCP server configurations
│   └── credentials.enc      # AES-256-GCM encrypted OAuth 2.1 tokens and client metadata
├── cache/
│   ├── tools.json           # Cached tools, resources, prompts, and sync timestamps
│   └── skills.json          # Fingerprinted BM25 index for discovered skills
├── locks/                   # PID-tracked file locks (e.g., per-server OAuth token refresh)
└── skills/                  # Canonical local warehouse of global Agent Skills
```

Directories are created with mode `0700` and sensitive files with `0600` using atomic write-to-temp-and-rename operations.

---

## MCP Hub & Transport Layer

`anycli` uses `@modelcontextprotocol/sdk` to connect to three transport types:

- **`stdio`** — Spawns a local subprocess with configured `command`, `args`, `cwd`, and decrypted `env` variables.
- **`http`** — Connects to Streamable HTTP MCP endpoints with optional static headers, `headerEnv` host-env resolution, bearer auth, or OAuth 2.1 tokens.
- **`sse`** — Connects to Server-Sent Events MCP endpoints with the same authentication and header injection pipeline.

### Progressive Tool Discovery

Instead of injecting all tool schemas into an agent's system prompt, agents follow a three-step loop:

1. `anycli find "<intent>"` searches `cache/tools.json` using weighted BM25 scoring across server name, tool name, description, and parameter names, returning compact `ToolSearchHit` records (`ref`, `description`, `requiredParams`, `score`).
2. `anycli tools schema <server/tool>` returns the full `inputSchema` and annotations for a single tool.
3. `anycli call <server/tool> --args '{...}'` opens a connection to the target server (refreshing OAuth tokens if needed) and returns the tool output inside the standard CLI envelope.

---

## OAuth 2.1 Loopback PKCE Flow

Remote MCP servers configured with `--auth oauth` follow a Codex-inspired browser PKCE flow:

1. **Discovery** — Fetches OAuth 2.0 Authorization Server / OpenID Provider metadata (and Protected Resource Metadata when advertised).
2. **Client Registration** — Uses configured `clientId` / `clientSecret` or performs Dynamic Client Registration (RFC 7591) when supported by the authorization server.
3. **Loopback Callback** — Binds an ephemeral `127.0.0.1` HTTP callback server (or `--callback-port` if fixed), generates a cryptographic `state` and PKCE `code_verifier` / `S256` `code_challenge`, and launches the user's browser.
4. **Encrypted Persistence & Locking** — Exchanges the authorization code for tokens and stores `StoredOAuthCredential` inside `vault/credentials.enc`. Concurrent refreshes are serialized per server via `withFileLock` in `locks/` to prevent refresh-token rotation races.
5. **Agent Handoff (`Exit Code 3`)** — Non-interactive agent calls never hang waiting for a browser; when authentication is missing or unrefreshable, `anycli` immediately returns `AUTH_REQUIRED` with exit code `3` and a clear `anycli mcp login <server>` hint.

---

## Output Envelope & Exit Codes

All commands emit a consistent `CliEnvelope`:

```json
{
  "ok": true,
  "command": "find",
  "data": {},
  "meta": {}
}
```

On failure:

```json
{
  "ok": false,
  "command": "call",
  "error": {
    "code": "AUTH_REQUIRED",
    "message": "Server 'github' requires authentication.",
    "hint": "Run: anycli mcp login github"
  }
}
```

| Exit Code | Constant | Error Codes Mapped | Meaning |
| :--- | :--- | :--- | :--- |
| `0` | `OK` | — | Command succeeded |
| `1` | `ERROR` | `CONFLICT`, `CRYPTO_ERROR`, `BUNDLE_ERROR`, `IO_ERROR`, `INTERNAL_ERROR` | General runtime, vault, or lock failure |
| `2` | `USAGE` | `VALIDATION_ERROR` | Invalid CLI flags, arguments, or schema |
| `3` | `AUTH_REQUIRED` | `AUTH_REQUIRED` | Missing or expired credentials; user login required |
| `4` | `NOT_FOUND` | `NOT_FOUND` | Server, tool, skill, or resource does not exist |
| `5` | `CONNECTION` | `CONNECTION_ERROR` | Failed to reach or initialize MCP transport |
