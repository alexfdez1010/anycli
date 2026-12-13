<div align="center">

<img src="docs/assets/anycli-icon.png" alt="anycli" width="76" height="76">

# anycli

**Agent-first native Rust MCP hub, OAuth 2.1 credential vault, and global Agent Skills search CLI.**

[![Website](https://img.shields.io/badge/Website-Live%20Demo-E86F3A?logo=githubpages&logoColor=white)](https://alexfdez1010.github.io/anycli/)
[![CI](https://img.shields.io/github/actions/workflow/status/alexfdez1010/anycli/ci.yml?branch=main&label=CI&logo=github)](https://github.com/alexfdez1010/anycli/actions/workflows/ci.yml)
[![Rust](https://img.shields.io/badge/Rust-Single%20Binary-DEA584?logo=rust&logoColor=white)](https://www.rust-lang.org/)
[![License: MIT](https://img.shields.io/badge/License-MIT-blue.svg)](LICENSE)

</div>

## 🎬 Launch Video

<div align="center">

[![Watch the anycli launch video](docs/assets/anycli-preview.gif)](https://alexfdez1010.github.io/anycli/#video)

**[▶ Watch 1080p Video with Voiceover & Sound](https://alexfdez1010.github.io/anycli/#video)** · **[🌐 Website](https://alexfdez1010.github.io/anycli/)** · **[🎥 Direct MP4](https://alexfdez1010.github.io/anycli/assets/anycli-launch.mp4)**

</div>

## 💡 Why `anycli`

- ⚡ **Native Rust speed (~2–5ms cold start)** — Single standalone binary with zero runtime dependencies (no Node.js, no Python, no `node_modules`).
- 🪶 **Zero context-window bloat** — Replaces eager MCP schema loading with 3-step progressive discovery (`find` → `tools schema` → `call`) powered by `BM25FInvertedIndex` (`src/search/`).
- 🔗 **Composable Bash pipelines** — Clean JSON envelopes and `anycli call --stdin` let agents chain multi-step calls (`anycli call ... | jq ... | anycli call ... --stdin`) in a single turn.
- 🧠 **Self-improving workflows (`anycli-autolearn`)** — Agents automatically distill repeated 3+ step MCP + Bash pipelines into validated, script-backed global Agent Skills.
- 🔐 **One OAuth 2.1 vault & skills hub for all agents** — Define `stdio`, `http`, or `sse` servers once, authenticate via PKCE loopback login, and sync skills across `~/.agents/skills`, `~/.claude/skills`, `~/.codex/skills`, `~/.gemini/skills` (copy mode), and `~/.cursor/skills`.

## ⚡ Quickstart

```bash
# Default install (macOS & Linux — prebuilt release binary or Cargo source fallback)
curl -fsSL https://alexfdez1010.github.io/anycli/install.sh | bash

# Recommended: include self-improving workflows (anycli-autolearn)
curl -fsSL https://alexfdez1010.github.io/anycli/install.sh | bash -s -- --with-autolearn
```

Local checkout & uninstall:

```bash
git clone https://github.com/alexfdez1010/anycli.git && cd anycli && ./install.sh --with-autolearn
anycli doctor --compact
./uninstall.sh   # preserves encrypted vault and master.key unless --purge is passed
```

> Installer flags: `--dev` (symlink `./target/release/anycli`), `--copy` (copy skills instead of symlinking), `--agents agents,claude,codex,gemini,cursor`.

## 🧠 Self-Improving Workflows (`anycli-autolearn`)

Install with `--with-autolearn` so coding agents turn recurring MCP tasks into fast, single-command skills:

1. **Capture** — After completing a 3+ step `anycli` + Bash/`jq` workflow, the agent checks `anycli skills search` to avoid duplicating an existing skill.
2. **Distill** — It writes a concise `SKILL.md` and executable `scripts/run.sh` (`set -euo pipefail`) using parameterized inputs and vault auth—**zero hardcoded secrets**.
3. **Validate & sync** — Strict validation and global cross-agent distribution in two commands:

```bash
anycli skills validate /tmp/<skill-name> --compact
anycli skills add /tmp/<skill-name> --compact
```

## 🗺️ CLI Cheat Sheet

| Task | Command |
| :--- | :--- |
| Initialize vault & config | `anycli init` |
| Verify installation & permissions | `anycli doctor --compact` |
| Add a local `stdio` MCP server | `anycli mcp add <name> --transport stdio --command <cmd> --args "..."` |
| Add a remote OAuth MCP server | `anycli mcp add <name> --transport http --url <url> --auth oauth` |
| Authenticate / check OAuth status | `anycli mcp login <name>` / `anycli mcp auth-status` |
| Import existing agent configs | `anycli mcp import-from <claude\|codex\|cursor\|gemini>` |
| Refresh cached MCP tool catalog | `anycli sync` |
| Search tools by intent (Level 1) | `anycli find "<intent>" --compact` |
| Inspect tool JSON Schema (Level 2) | `anycli tools schema <server/tool> --compact` |
| Invoke an MCP tool (Level 3) | `anycli call <server/tool> --args '{"...": "..."}' --compact` |
| Search Agent Skills (Level 1) | `anycli skills search "<query>" --compact` |
| Read `SKILL.md` (Level 2) | `anycli skills read <name> --compact` |
| Load bundled skill resource (Level 3) | `anycli skills resource <name> <relative-path> --compact` |
| Validate / install / sync skills | `anycli skills validate <dir> --compact` / `anycli skills add <dir> --compact` / `anycli skills sync` |
| Export / import encrypted backup | `anycli export --out backup.anycli.enc` / `anycli import backup.anycli.enc` |

## 🔍 Progressive Discovery & Exit Codes

```bash
anycli find "create linear issue" --compact
anycli tools schema linear/create_issue --compact
anycli call linear/create_issue --args '{"title":"Fix auth timeout","teamId":"ENG"}' --compact
```

Every command returns a deterministic JSON envelope (`--json`, `--compact`, or `--text`):

```json
{ "ok": true, "command": "find", "data": { "hits": [{ "ref": "linear/create_issue", "score": 4.82 }] } }
```

| Exit Code | Error Code | Meaning & Agent Behavior |
| :---: | :--- | :--- |
| `0` | `OK` | ✅ Success — parse `data` |
| `1` | `ERROR` | ❌ Runtime, crypto, lock, or I/O failure |
| `2` | `VALIDATION_ERROR` | ⚠️ Invalid CLI arguments or tool payload |
| `3` | `AUTH_REQUIRED` | 🔑 OAuth login/renewal needed — prompt user to run `anycli mcp login <server>` |
| `4` | `NOT_FOUND` | 🔎 Unknown server, tool, skill, or resource |
| `5` | `CONNECTION_ERROR` | 🌐 Transport or upstream MCP server connection failure |

## 🏎️ Measured Rust Benchmarks

Run the scale suite and release benchmark locally with `cargo test --test search_scale` and `cargo run --release --example bench_search`.

Measured release benchmark (`cargo run --release --example bench_search`, Apple Silicon arm64):

| Corpus | Docs | R@1 | R@3 | R@5 | MRR | NDCG@5 | Build | p50 | p95 |
| :--- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| **MCP Tools** | 200 | 1.000 | 1.000 | 1.000 | 1.000 | 1.000 | 3.05 ms | 0.019 ms | 0.128 ms |
| **MCP Tools** | 1,000 | 1.000 | 1.000 | 1.000 | 1.000 | 1.000 | 9.52 ms | 0.047 ms | 0.242 ms |
| **MCP Tools** | 2,000 | 1.000 | 1.000 | 1.000 | 1.000 | 1.000 | 15.66 ms | 0.059 ms | 0.412 ms |
| **Skills** | 200 | 1.000 | 1.000 | 1.000 | 1.000 | 1.000 | 3.25 ms | 0.015 ms | 0.053 ms |
| **Skills** | 500 | 1.000 | 1.000 | 1.000 | 1.000 | 1.000 | 7.15 ms | 0.018 ms | 0.068 ms |
| **Skills** | 1,000 | 1.000 | 1.000 | 1.000 | 1.000 | 1.000 | 13.62 ms | 0.026 ms | 0.105 ms |

## 🔐 Security & Encrypted Backups

- **AES-256-GCM vault**: `anycli init` creates a 256-bit `master.key` (`0600`) inside `~/.anycli` (`0700`) and encrypts `vault/servers.enc` and `vault/credentials.enc`.
- **OAuth 2.1 PKCE + secret redaction**: Authorization Code + PKCE (`S256`) over an ephemeral `127.0.0.1` loopback with RFC 7591 DCR and PID-locked token rotation; `anycli mcp list` returns only `envKeys`, `headerKeys`, `hasToken`, and `hasClientSecret`.
- **Portable `scrypt` + `AES-256-GCM` archives (`.anycli.enc`)**:

```bash
anycli export --out backup.anycli.enc          # add --include-credentials for OAuth tokens
anycli import backup.anycli.enc --dry-run
anycli import backup.anycli.enc --strategy merge
```

## 📚 Documentation & License

- 🏗️ [Architecture Overview](docs/architecture.md) — Rust design, storage layout, `BM25FInvertedIndex`, transports, OAuth 2.1 PKCE, output contracts
- 🔐 [Security Model](docs/security.md) — AES-256-GCM vault, secret redaction, `scrypt` bundles, `with_file_lock` concurrency
- 📏 [Agent Skills Standard](docs/skills-standard.md) — Three-tier progressive disclosure, strict validation, cross-agent sync
- 📄 Licensed under the [MIT License](LICENSE)
