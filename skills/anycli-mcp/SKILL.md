---
name: anycli-mcp
description: Discovers, inspects, and invokes MCP tools through the anycli local hub using progressive three-step discovery and structured JSON envelopes. Use when an agent needs to find an MCP tool by intent, inspect its input schema, call a tool, or handle MCP OAuth authentication errors. Do not use for searching or authoring Agent Skills, managing local shell scripts unrelated to MCP, or storing non-MCP passwords.
---

# anycli MCP Workflow

Use `anycli` as a unified local MCP hub instead of loading every MCP server schema into the context window up front. All commands emit structured JSON envelopes (`{ ok, command, data }` on success; `{ ok: false, error: { code, message, hint } }` on failure). Pass `--compact` to minimize token usage or `--text` for human-readable output.

## Three-Step Tool Workflow

Follow this progressive discovery sequence whenever an MCP tool is needed:

### 1. Find candidate tools by intent

```bash
# Search cached MCP tools only
anycli search "<intent or keywords>" --compact

# Or search across both MCP tools and Agent Skills
anycli find "<intent or keywords>" --compact
```

- `search` returns ranked MCP tool hits in `data.hits` (`ref` as `<server>/<tool>`, `description`, `requiredParams`, and relevance `score`).
- `find` returns separate `data.tools`, `data.skills`, and combined `data.hits`.
- If the local tool catalog is empty or stale, refresh it with `anycli sync` (or `anycli sync <server>` to exit `3` immediately when that server requires login):

```bash
anycli sync
```

### 2. Inspect the exact input schema

```bash
anycli tools schema <server/tool> --compact
```

- Loads the full JSON Schema (`inputSchema`) and annotations for only the chosen tool.
- Verify required fields, types, and enums before constructing arguments.

### 3. Execute the tool call

```bash
anycli call <server/tool> --args '{"key":"value"}' --compact
```

- Always pass valid JSON to `--args`, `--args-file <path>`, or `--stdin` (ideal for piping from `jq`).
- Inspect `data` in the returned JSON envelope.

## Composable Bash Pipelines (Single-Turn Chaining)

Because `anycli` is a deterministic JSON CLI, agents should compose multi-step MCP workflows inside a **single Bash command** instead of burning separate LLM round-trips between dependent calls:

- **Pipe tool output straight into the next MCP tool (`--stdin`):** Filter or transform the first call's JSON envelope with `jq` and feed the resulting argument object directly into `--stdin` of the next `anycli call`.
- **Chain discovery + schema inspection:** Search and inspect top matches in one shell command so all schemas arrive together.
- **Filter fields locally:** Trim large MCP payloads with `jq` before returning them to the model context, or loop over IDs in Bash (`while read -r id`) to batch calls in one turn.

```bash
# Chain two MCP calls in a single Bash invocation without an extra LLM turn
anycli call github/list_pull_requests --args '{"repo":"org/app","state":"open"}' --compact \
  | jq -c '{owner:"org",repo:"app",pull_number:.data.content[0].text | fromjson | .[0].number}' \
  | anycli call github/get_pull_request --stdin --compact
```

See [references/commands.md](references/commands.md) for additional multi-step pipeline patterns.

## Handling Authentication & Exit Codes

Check the process exit code whenever a command fails:

| Exit Code | Error Code | Meaning & Agent Action |
| :--- | :--- | :--- |
| `0` | `OK` | Command succeeded; read `data`. |
| `1` | `ERROR` | Internal, crypto, bundle, I/O, or conflict error (`BUNDLE_ERROR`, `CRYPTO_ERROR`, etc.); inspect `error.message` and `error.hint`. |
| `2` | `VALIDATION_ERROR` | Invalid arguments or usage; check schema with `anycli tools schema <server/tool>`. |
| `3` | `AUTH_REQUIRED` | Server requires login or token renewal. Stop and ask the user to run `anycli mcp login <server>` in a terminal. |
| `4` | `NOT_FOUND` | Server or tool not found; run `anycli mcp list` or `anycli sync`. |
| `5` | `CONNECTION_ERROR` | Transport/network failure; run `anycli doctor` or verify server status. |

### Exit Code 3 (`AUTH_REQUIRED`) Protocol

Never attempt to bypass OAuth flows or fabricate credentials. When `anycli` exits with code `3`:

1. Inform the user which server needs authentication (`error.details` or `<server>`).
2. Instruct the user to run:

```bash
anycli mcp login <server>
```

3. Wait for the user to complete the browser PKCE loopback login, then retry the original `anycli sync` or `anycli call` command.

## Quick Diagnostics

- List configured servers: `anycli mcp list --compact`
- Check OAuth/bearer status: `anycli mcp auth-status --compact`
- Verify hub health and vault integrity: `anycli doctor --compact`

## Full Command Reference

For server registration (`stdio`, `http`, `sse`), importing existing agent configs (`mcp import-from`), OAuth configuration flags, and encrypted backup commands, read [references/commands.md](references/commands.md).
