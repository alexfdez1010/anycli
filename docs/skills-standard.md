# Agent Skills Standard & Progressive Disclosure

`anycli` implements the **Agent Skills open standard** across global AI coding assistants, pairing strict validation with sub-millisecond `BM25FInvertedIndex` discovery (`src/search/`) and cross-agent directory synchronization.

---

## Three-Tier Progressive Disclosure

Loading every installed skill's full instructions into an agent's context window wastes tokens and degrades reasoning accuracy. `anycli` enforces three explicit tiers:

| Tier | Command | Loaded Data | Purpose |
| :--- | :--- | :--- | :--- |
| **Level 1** | `anycli skills search "<query>"` / `list` | `name`, `description`, `tags`, `linkedIn`, `resources` list | Decide *which* skill applies to the task |
| **Level 2** | `anycli skills read <name>` | Full `SKILL.md` frontmatter & markdown instructions | Follow the skill's core workflow |
| **Level 3** | `anycli skills resource <name> <path>` | Individual file under `references/`, `scripts/`, or `assets/` | Load deep docs, templates, or scripts only when needed |

---

## Skill Directory Structure

```text
<skill-name>/
├── SKILL.md            # Required entry file with YAML frontmatter + concise instructions
├── references/         # Optional deep documentation loaded at Level 3
├── scripts/            # Optional helper scripts
└── assets/             # Optional templates, schemas, or static files
```

---

## Validation Rules (`anycli skills validate <dir>`)

`anycli` distinguishes between blocking `errors` and non-blocking `warnings`. Production and bundled skills should pass with **0 errors and 0 warnings**.

### Frontmatter Rules

1. `SKILL.md` must start on line 1 with `---` and contain valid YAML frontmatter.
2. **`name`** (required):
   - Must match the parent directory name exactly.
   - Must match `^[a-z0-9]+(-[a-z0-9]+)*$` (lowercase alphanumeric + single hyphens, 1–64 chars).
3. **`description`** (required):
   - Maximum **1024 characters**.
   - Written in **third-person** voice (avoid `"I can"`, `"I will"`, `"You should"`, `"You can"`, `"We"`).
   - Must contain clear **positive triggers** (`"Use when..."`) and explicit **negative triggers** (`"Do not use for..."`).

### Body & Resource Rules

- Keep `SKILL.md` focused and concise (target **< 200 lines**, hard ceiling < 500 lines).
- Offload exhaustive command tables, schemas, and examples to `references/`.
- All relative links in `SKILL.md` must use forward slashes (`/`) and point to existing files inside the skill directory.
- Do not embed credentials, API keys, or environment-specific absolute paths.

---

## Cross-Agent Global Sync

`anycli` treats `~/.anycli/skills/` as the canonical local warehouse and mirrors skills to global agent directories:

| Agent | Global Skills Path | Sync Mode | Notes |
| :--- | :--- | :--- | :--- |
| Universal (Codex, Cursor, Copilot, Gemini CLI, Antigravity) | `~/.agents/skills/` | Symlink (or `--copy`) | Open cross-agent standard path |
| Claude Code | `~/.claude/skills/` | Symlink (or `--copy`) | Always synced by default |
| Codex CLI | `~/.codex/skills/` | Symlink (or `--copy`) | Synced when `~/.codex` exists or targeted |
| Gemini CLI / Antigravity | `~/.gemini/skills/` | **Always copy** | Directory walkers in Gemini/Antigravity can skip symlinks |
| Cursor | `~/.cursor/skills/` | Symlink (or `--copy`) | Synced when `~/.cursor` exists or targeted |

Run `anycli skills sync` to propagate updates from `~/.anycli/skills/` to configured targets, and `anycli skills index` to refresh the `BM25FInvertedIndex` cache in `~/.anycli/cache/skills.json`.

---

## Optional Self-Improving Skill (`--with-autolearn`)

During installation (`./install.sh --with-autolearn`), users can opt in to installing `skills/optional/anycli-autolearn`. When enabled, agents that complete a reusable multi-step `anycli` workflow (3+ chained MCP calls or complex `jq` pipelines) can automatically distill that pipeline into a validated local skill with a bundled `scripts/run.sh`, check for duplicates with `anycli skills search`, validate with `anycli skills validate`, and register it globally via `anycli skills add`—never embedding plaintext credentials.
