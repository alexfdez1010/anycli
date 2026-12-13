# anycli Architecture

`anycli` is an agent-first local CLI hub written in **Rust** that consolidates Model Context Protocol (MCP) servers, OAuth 2.1 credentials, progressive tool discovery, and global Agent Skills into a single native binary with **~2–5ms cold start** and **zero runtime dependencies**.

---

## Design Principles

1. **Progressive Disclosure First** — AI agents never pay the token cost of loading hundreds of MCP tool schemas or dozens of full `SKILL.md` guides into context at startup. Both MCP tools and Agent Skills expose lightweight search metadata first, full schemas or instructions second, and raw resources or invocation third.
2. **Single Native Binary Speed** — Built in Rust (`clap` + `tokio` + `rustls`), `anycli` starts in ~2–5ms with no interpreter warm-up, no `node_modules`, and no runtime version conflicts.
3. **Single Encrypted Source of Truth** — Server definitions, environment variables, headers, and OAuth tokens live once in `~/.anycli/vault/` rather than being duplicated across per-agent JSON config files.
4. **Structured Machine Output** — Every command emits a deterministic JSON envelope (`--json` or `--compact`) with stable exit codes so agents can branch reliably without brittle regex parsing.
5. **Zero-Config Local State** — All runtime state lives under `ANYCLI_HOME` (default `~/.anycli`), with atomic file writes and cross-process file locking.

---

## High-Level Component Diagram

```mermaid
flowchart LR
  Agents["AI Coding Agents<br/>(Claude Code, Codex, Cursor, Gemini, Antigravity)"]
  CLI["anycli Native Rust Binary<br/>(~2-5ms Cold Start + JSON Envelopes)"]
  Vault["Encrypted Vault<br/>(servers.enc + credentials.enc)"]
  OAuth["OAuth 2.1 PKCE Engine<br/>(Loopback + Dynamic Registration + Refresh Lock)"]
  MCP["Upstream MCP Servers<br/>(stdio / HTTP / SSE)"]
  Catalog["Tool Catalog Cache<br/>(cache/tools.json + BM25FInvertedIndex)"]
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
├── src/                     # Optional self-managed source checkout used during build
├── master.key               # 32-byte random master key (mode 0600)
├── config.json              # Non-secret configuration (skillRoots, globalSyncTargets, timeouts)
├── vault/
│   ├── servers.enc          # AES-256-GCM encrypted MCP server configurations
│   └── credentials.enc      # AES-256-GCM encrypted OAuth 2.1 tokens and client metadata
├── cache/
│   ├── tools.json           # Cached tools, resources, prompts, and sync timestamps
│   └── skills.json          # Fingerprinted BM25F index cache for discovered skills
├── locks/                   # PID-tracked file locks (e.g., per-server OAuth token refresh)
└── skills/                  # Canonical local warehouse of global Agent Skills
```

The compiled native binary lives in `$BIN_DIR/anycli` (default `~/.local/bin/anycli`). Directories are created with mode `0700` and sensitive files with `0600` using atomic write-to-temp, `sync_all`, and rename operations.

---

## Search Engine (`BM25FInvertedIndex`)

Both `anycli find` (MCP tools) and `anycli skills search` (Agent Skills) are powered by `BM25FInvertedIndex` in `src/search/`:

- **Multi-field BM25F scoring** — Weights matches differently across structured fields (e.g., tool/skill name, server/tags, description, parameter names, triggers, headings, and resource filenames).
- **Code-aware tokenization** — Splits `camelCase`, `snake_case`, kebab-case, and dotted identifiers so natural-language queries match programmatic tool and parameter names cleanly.
- **Inverted index lookup** — Evaluates only candidate documents containing query terms instead of scanning every tool or skill linearly.

Verify scale behavior and measure throughput with:

```bash
cargo test --test search_scale
cargo run --release --example bench_search
```

Measured release results (`cargo run --release --example bench_search`):

| Corpus | Docs | R@1 | R@3 | R@5 | MRR | NDCG@5 | Build (ms) | p50 (ms) | p95 (ms) |
| :--- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| MCP Tools | 200 | 1.000 | 1.000 | 1.000 | 1.000 | 1.000 | 3.05 | 0.019 | 0.128 |
| MCP Tools | 1,000 | 1.000 | 1.000 | 1.000 | 1.000 | 1.000 | 9.52 | 0.047 | 0.242 |
| MCP Tools | 2,000 | 1.000 | 1.000 | 1.000 | 1.000 | 1.000 | 15.66 | 0.059 | 0.412 |
| Skills | 200 | 1.000 | 1.000 | 1.000 | 1.000 | 1.000 | 3.25 | 0.015 | 0.053 |
| Skills | 500 | 1.000 | 1.000 | 1.000 | 1.000 | 1.000 | 7.15 | 0.018 | 0.068 |
| Skills | 1,000 | 1.000 | 1.000 | 1.000 | 1.000 | 1.000 | 13.62 | 0.026 | 0.105 |

---

## MCP Hub & Transport Layer

`anycli` implements native Rust async MCP JSON-RPC 2.0 transport clients (`tokio` + `reqwest` with `rustls-tls`) across three transport types:

- **`stdio`** — Spawns a local subprocess via `tokio::process` with configured `command`, `args`, `cwd`, and decrypted `env` variables.
- **`http`** — Connects to Streamable HTTP MCP endpoints over `reqwest` (`rustls-tls`) with optional static headers, `headerEnv` host-env resolution, bearer auth, or OAuth 2.1 tokens.
- **`sse`** — Connects to Server-Sent Events MCP endpoints with the same authentication and header injection pipeline.

### Progressive Tool Discovery

Instead of injecting all tool schemas into an agent's system prompt, agents follow a three-step loop:

1. `anycli find "<intent>"` queries `cache/tools.json` via `BM25FInvertedIndex`, returning compact `ToolSearchHit` records (`ref`, `description`, `requiredParams`, `score`).
2. `anycli tools schema <server/tool>` returns the full `inputSchema` and annotations for a single tool.
3. `anycli call <server/tool> --args '{...}'` opens a connection to the target server (refreshing OAuth tokens if needed) and returns the tool output inside the standard CLI envelope.

---

## OAuth 2.1 Loopback PKCE Flow

Remote MCP servers configured with `--auth oauth` follow a Codex-inspired browser PKCE flow:

1. **Discovery** — Fetches OAuth 2.0 Authorization Server / OpenID Provider metadata (and Protected Resource Metadata when advertised).
2. **Client Registration** — Uses configured `clientId` / `clientSecret` or performs Dynamic Client Registration (RFC 7591) when supported by the authorization server.
3. **Loopback Callback** — Binds an ephemeral `127.0.0.1` `tokio::net::TcpListener` callback server (or `--callback-port` if fixed), generates a cryptographic `state` and PKCE `code_verifier` / `S256` `code_challenge`, and launches the user's browser.
4. **Encrypted Persistence & Locking** — Exchanges the authorization code for tokens and stores `StoredOAuthCredential` inside `vault/credentials.enc`. Concurrent refreshes are serialized per server via `with_file_lock` in `locks/` (`src/core/lock.rs`) to prevent refresh-token rotation races.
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
