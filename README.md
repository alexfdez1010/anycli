<div align="center">

# 🛠️ anycli

**Agent-first native Rust MCP hub, OAuth 2.1 credential vault, and global Agent Skills search CLI.**

[![Website](https://img.shields.io/badge/Website-Live%20Demo-E86F3A?logo=githubpages&logoColor=white)](https://alexfdez1010.github.io/anycli/)
[![CI](https://img.shields.io/github/actions/workflow/status/alexfdez1010/anycli/ci.yml?branch=main&label=CI&logo=github)](https://github.com/alexfdez1010/anycli/actions/workflows/ci.yml)
[![Rust](https://img.shields.io/badge/Rust-Single%20Binary-DEA584?logo=rust&logoColor=white)](https://www.rust-lang.org/)
[![Cold Start](https://img.shields.io/badge/Cold%20Start-~2--5ms-brightgreen)](docs/architecture.md)
[![License: MIT](https://img.shields.io/badge/License-MIT-blue.svg)](LICENSE)
[![Agent Skills](https://img.shields.io/badge/Agent%20Skills-Open%20Standard-8A2BE2)](docs/skills-standard.md)
[![MCP](https://img.shields.io/badge/MCP-stdio%20%7C%20http%20%7C%20sse-orange)](docs/architecture.md)

</div>

---

## 🎬 Launch Video

<div align="center">

[![Watch the anycli launch video](docs/assets/anycli-preview.gif)](https://alexfdez1010.github.io/anycli/#video)

**[🌐 Interactive Website](https://alexfdez1010.github.io/anycli/)** · **[🎥 Full 1080p MP4 with Sound](https://alexfdez1010.github.io/anycli/assets/anycli-launch.mp4)**

</div>

---

## 💡 Why `anycli`?

Modern AI coding assistants (Claude Code, Codex CLI, Cursor, Gemini CLI, Antigravity, GitHub Copilot) each maintain their own MCP configuration files, auth flows, and skills folders—leading to constant friction:

- ⚡ **Native Rust speed (~2–5ms cold start)** — Compiled into a single standalone binary with **zero runtime dependencies** (no Node.js, no Python, no `node_modules`). Agents invoke `anycli` dozens of times per session without feeling CLI overhead.
- 🔗 **Composable Bash pipelines** — Every command outputs clean JSON and `anycli call --stdin` accepts piped JSON, letting agents chain multi-step MCP calls (`anycli call ... | jq ... | anycli call ... --stdin`) in a single shell turn without extra LLM round-trips.
- 🔁 **No more per-agent MCP duplication** — Define each `stdio`, `http`, or `sse` MCP server once in `anycli` instead of copying JSON snippets and env tokens across five different tools.
- 🪶 **Zero context-window bloat** — Loading dozens of MCP servers directly into an agent burns tens of thousands of tokens on unused JSON Schemas. `anycli` replaces eager loading with **3-step progressive tool discovery** (`find` → `tools schema` → `call`) powered by `BM25FInvertedIndex` (`src/search/`).
- 🔐 **Centralized OAuth 2.1 login** — Authenticate remote MCP servers once via a Codex-inspired browser PKCE loopback flow, with AES-256-GCM encrypted refresh tokens and PID-locked token rotation.
- 🧠 **Unified cross-agent global skills search** — Index, search (`BM25FInvertedIndex`), read on demand, validate, and sync Agent Skills across `~/.agents/skills`, `~/.claude/skills`, `~/.codex/skills`, `~/.gemini/skills`, and `~/.cursor/skills`.
- 📦 **Password-encrypted portable backups** — Export your entire MCP registry, skills, and (optionally) OAuth credentials into a single `scrypt` + `AES-256-GCM` `.anycli.enc` archive.

---

## 🏗️ Architecture

```mermaid
flowchart LR
  Agents["🤖 AI Coding Agents<br/>(Claude, Codex, Cursor, Gemini, Antigravity)"]
  CLI["⚡ anycli Rust Binary<br/>(~2-5ms Cold Start + JSON Envelopes)"]
  Vault["🔐 Encrypted Vault<br/>(master.key + AES-256-GCM)"]
  OAuth["🪪 OAuth 2.1 PKCE<br/>(Loopback + DCR + File Lock)"]
  MCP["🔌 MCP Servers<br/>(stdio / HTTP / SSE)"]
  Skills["🧠 Global Skills Warehouse<br/>(~/.anycli/skills + BM25FInvertedIndex)"]

  Agents -->|"find / schema / call / skills"| CLI
  CLI --> Vault
  CLI --> OAuth
  CLI --> Skills
  OAuth -->|"Loopback auth & token refresh"| MCP
  CLI -->|"Tool execution & catalog sync"| MCP
  Skills -->|"Symlink / Copy sync"| Agents
```

---

## ⚡ Quickstart

### Install via `curl` (macOS & Linux)

Downloads a prebuilt GitHub Release binary for your OS/architecture when available, or cleanly falls back to cloning and building from source with `cargo build --release`:

```bash
curl -fsSL https://raw.githubusercontent.com/alexfdez1010/anycli/main/install.sh | bash
```

### Install from a local checkout

Requires [Rust / Cargo](https://rustup.rs) (`cargo build --release`):

```bash
git clone https://github.com/alexfdez1010/anycli.git
cd anycli
./install.sh
```

> **Tip:** Pass `--dev` during local development to symlink `~/.local/bin/anycli` directly to `./target/release/anycli`, `--copy` to copy skills instead of symlinking, `--with-autolearn` to also install the optional self-improving `anycli-autolearn` skill, or `--agents agents,claude,codex,gemini,cursor` to target specific agent directories.

Verify your installation:

```bash
anycli doctor
```

Uninstall cleanly (preserves your encrypted vault and `master.key` unless `--purge` is passed):

```bash
./uninstall.sh
```

---

## 🗺️ CLI Cheat Sheet

| Task | Command |
| :--- | :--- |
| Initialize vault & config | `anycli init` |
| Verify installation & permissions | `anycli doctor --compact` |
| Add a local `stdio` MCP server | `anycli mcp add <name> --transport stdio --command <cmd> --args "..."` |
| Add a remote OAuth MCP server | `anycli mcp add <name> --transport http --url <url> --auth oauth` |
| Authenticate an OAuth server | `anycli mcp login <name>` |
| Import existing agent configs | `anycli mcp import-from <claude\|codex\|cursor\|gemini>` |
| Refresh cached MCP tool catalog | `anycli sync` |
| Search tools by intent (Level 1) | `anycli find "<intent>" --compact` |
| Inspect tool JSON Schema (Level 2) | `anycli tools schema <server/tool> --compact` |
| Invoke an MCP tool (Level 3) | `anycli call <server/tool> --args '{"...": "..."}' --compact` |
| Search Agent Skills (Level 1) | `anycli skills search "<query>" --compact` |
| Read `SKILL.md` (Level 2) | `anycli skills read <name> --compact` |
| Load bundled skill resource (Level 3) | `anycli skills resource <name> <relative-path> --compact` |
| Validate a skill directory | `anycli skills validate <dir> --compact` |
| Sync canonical skills to global agents | `anycli skills sync` |
| Export / import encrypted backup | `anycli export --out backup.anycli.enc` / `anycli import backup.anycli.enc` |

---

## 🔌 MCP Hub & OAuth 2.1

Register local `stdio` servers or remote `http` / `sse` MCP endpoints once in `~/.anycli/vault/servers.enc`:

```bash
# Local stdio MCP server
anycli mcp add filesystem \
  --transport stdio \
  --command npx \
  --args "-y,@modelcontextprotocol/server-filesystem,/Users/me/Projects" \
  --description "Read and write local workspace files"

# Remote HTTP MCP server with OAuth 2.1 PKCE
anycli mcp add linear \
  --transport http \
  --url https://mcp.linear.app/mcp \
  --auth oauth \
  --description "Linear issues, projects, and cycles"
```

### 🪪 Codex-Inspired OAuth 2.1 Loopback Login

Authenticate remote OAuth servers once from your terminal using Authorization Code + PKCE (`S256`), an ephemeral `127.0.0.1` loopback server, and Dynamic Client Registration (RFC 7591):

```bash
anycli mcp login linear
anycli mcp auth-status
```

### 📥 Import Existing Agent Configs

Already configured MCP servers in Claude Code, Codex, Cursor, or Gemini? Import them directly into the encrypted vault:

```bash
anycli mcp import-from claude
anycli mcp import-from cursor
anycli sync
```

---

## 🔍 Progressive Discovery for AI Agents

Agents use `anycli` in three lightweight steps—keeping context windows focused and fast:

1. **Discover tools by intent (`find`)**

   ```bash
   anycli find "create linear issue" --compact
   ```

2. **Inspect the exact schema on demand (`tools schema`)**

   ```bash
   anycli tools schema linear/create_issue --compact
   ```

3. **Invoke with validated JSON (`call`)**

   ```bash
   anycli call linear/create_issue --args '{"title":"Fix auth timeout","teamId":"ENG"}' --compact
   ```

### 📨 Deterministic JSON Envelopes & Exit Codes

Every command returns a structured JSON envelope (`--json`, `--compact`, or `--text`):

```json
{
  "ok": true,
  "command": "find",
  "data": { "hits": [{ "ref": "linear/create_issue", "score": 4.82 }] }
}
```

| Exit Code | Error Code | Meaning & Agent Behavior |
| :---: | :--- | :--- |
| `0` | `OK` | ✅ Success — parse `data`. |
| `1` | `ERROR` | ❌ Runtime, crypto, lock, or I/O failure. |
| `2` | `VALIDATION_ERROR` | ⚠️ Invalid CLI arguments or tool payload. |
| `3` | `AUTH_REQUIRED` | 🔑 OAuth login/renewal needed — prompt user to run `anycli mcp login <server>`. |
| `4` | `NOT_FOUND` | 🔎 Unknown server, tool, skill, or resource. |
| `5` | `CONNECTION_ERROR` | 🌐 Transport or upstream MCP server connection failure. |

---

## 🧠 Progressive Disclosure Skills Guide

`anycli` bundles two global skills (`anycli-mcp` and `anycli-skills`) and manages all your local and global Agent Skills using **3-tier progressive disclosure**:

```bash
# Level 1: Fast BM25F search across all installed skill roots
anycli skills search "oauth mcp" --compact

# Level 2: Read SKILL.md instructions for a chosen skill
anycli skills read anycli-mcp --compact

# Level 3: Load a specific bundled reference or script on demand
anycli skills resource anycli-mcp references/commands.md --compact

# Validate custom skills against the Agent Skills open standard
anycli skills validate ./my-skill

# Sync canonical skills (~/.anycli/skills) to global agent folders
anycli skills sync
```

- Always installs/syncs to `~/.agents/skills/` and `~/.claude/skills/`.
- Automatically syncs `~/.codex/skills/`, `~/.gemini/skills/` (**always copy mode** for Antigravity compatibility), and `~/.cursor/skills/` when present or requested.
- **Optional self-improving mode (`--with-autolearn`)**: Install `./install.sh --with-autolearn` to add `anycli-autolearn`, enabling agents to distill repeated multi-step MCP + Bash pipelines into validated, script-backed global skills automatically (without embedding credentials).

---

## 🔐 Encrypted Backups & Vault Security

- **At-Rest Vault Encryption**: `anycli init` generates a 256-bit `master.key` (`0600`) inside `~/.anycli` (`0700`) and encrypts `vault/servers.enc` and `vault/credentials.enc` using **AES-256-GCM**.
- **Automatic Redaction**: `anycli mcp list` never leaks secret values—returning only `envKeys`, `headerKeys`, `hasToken`, and `hasClientSecret`.
- **Encrypted Portable Bundles (`.anycli.enc`)**:

```bash
# Export MCP servers and canonical skills (add --include-credentials for OAuth tokens)
anycli export --out backup.anycli.enc

# Preview and restore on a new machine (scrypt + AES-256-GCM)
anycli import backup.anycli.enc --dry-run
anycli import backup.anycli.enc --strategy merge
```

---

## 🏎️ Benchmarks & Scale

`anycli` pairs a **~2–5ms single-binary cold start** with `BM25FInvertedIndex` (`src/search/`), an inverted multi-field BM25F search engine built for large multi-server tool catalogs and skill warehouses.

Run the scale suite and release benchmark locally:

```bash
# Scale integration test suite
cargo test --test search_scale

# Release benchmark harness
cargo run --release --example bench_search
```

> **Measured release benchmark** (`cargo run --release --example bench_search`, Apple Silicon arm64):
>
> | Corpus | Docs | R@1 | R@3 | R@5 | MRR | NDCG@5 | Build | p50 | p95 |
> | :--- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
> | **MCP Tools** | 200 | 1.000 | 1.000 | 1.000 | 1.000 | 1.000 | 3.05 ms | 0.019 ms | 0.128 ms |
> | **MCP Tools** | 1,000 | 1.000 | 1.000 | 1.000 | 1.000 | 1.000 | 9.52 ms | 0.047 ms | 0.242 ms |
> | **MCP Tools** | 2,000 | 1.000 | 1.000 | 1.000 | 1.000 | 1.000 | 15.66 ms | 0.059 ms | 0.412 ms |
> | **Skills** | 200 | 1.000 | 1.000 | 1.000 | 1.000 | 1.000 | 3.25 ms | 0.015 ms | 0.053 ms |
> | **Skills** | 500 | 1.000 | 1.000 | 1.000 | 1.000 | 1.000 | 7.15 ms | 0.018 ms | 0.068 ms |
> | **Skills** | 1,000 | 1.000 | 1.000 | 1.000 | 1.000 | 1.000 | 13.62 ms | 0.026 ms | 0.105 ms |

---

## 📚 Documentation

- 🏗️ [Architecture Overview](docs/architecture.md) — Rust native design, storage layout, `BM25FInvertedIndex`, MCP transports, OAuth 2.1 PKCE flow, and output contracts.
- 🔐 [Security Model](docs/security.md) — At-rest AES-256-GCM vault, secret redaction, `scrypt` bundles, and `with_file_lock` concurrency controls.
- 📏 [Agent Skills Standard](docs/skills-standard.md) — Three-tier progressive disclosure, strict validation rules, and cross-agent sync.

---

## 📄 License

Licensed under the [MIT License](LICENSE).
