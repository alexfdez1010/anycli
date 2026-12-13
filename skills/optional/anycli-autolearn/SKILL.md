---
name: anycli-autolearn
description: Distills completed multi-step anycli MCP workflows and Bash pipelines into reusable local Agent Skills with bundled scripts so future agent runs execute in one command. Use automatically after finishing a multi-step anycli workflow (3+ MCP calls, schema trial-and-error, or repeated jq transformations). Do not use for one-off queries, unverified experiments, or workflows containing plaintext secrets.
---

# anycli Self-Improving Workflow Distillation

Turn repeated or multi-step `anycli` workflows into fast, single-command Agent Skills when a task finishes cleanly. Future sessions across all local agents can then discover and run the distilled skill immediately instead of repeating tool searches, schema inspections, and trial-and-error pipelines.

## When to Distill a New Skill

Create or update a skill only when **all** of these conditions hold:

1. **Non-trivial reuse:** The completed task required 3+ `anycli` calls, non-obvious parameter mappings, or a multi-stage Bash + `jq` pipeline likely to recur.
2. **Verified execution:** Every MCP call and script step succeeded on the final run.
3. **Zero hardcoded secrets:** No API keys, bearer tokens, passwords, or private tenant credentials appear in `SKILL.md` or `scripts/`. Parameterize inputs via CLI arguments or environment variable names, relying on `anycli`'s encrypted vault for auth.

## Distillation Workflow

### 1. Check for an existing skill first

```bash
anycli skills search "<workflow keywords>" --compact
```

- If a matching skill already exists, inspect it with `anycli skills read <name> --compact` and extend or refine it instead of creating duplicates.

### 2. Create a minimal, script-backed skill folder

Use a temporary staging directory (e.g. `/tmp/<skill-name>`) with lowercase hyphenated naming (`^[a-z0-9]+(-[a-z0-9]+)*$`):

```text
<skill-name>/
├── SKILL.md          # Concise trigger metadata + usage (<120 lines)
└── scripts/
    └── run.sh        # Composable Bash + anycli --compact + jq pipeline (chmod +x)
```

- Put the deterministic Bash pipeline directly inside `scripts/run.sh` (`#!/usr/bin/env bash` with `set -euo pipefail`) so future agents execute the entire multi-step MCP workflow in one command.
- Keep `SKILL.md` third-person, concise, and explicit about required inputs, flags, and exit code `3` (`AUTH_REQUIRED`).

### 3. Validate and install globally

```bash
anycli skills validate /tmp/<skill-name> --compact
anycli skills add /tmp/<skill-name> --compact
```

- Never install a skill unless `skills validate` reports `"valid": true` with zero errors.
- `anycli skills add` copies the validated skill into `~/.anycli/skills/<skill-name>` and syncs it to `~/.agents/skills`, `~/.claude/skills`, and other configured global agent directories automatically.

## Reference Templates & Safety Checklist

For `SKILL.md` and `scripts/run.sh` templates, secret-redaction checks, and deduplication guidelines, read [references/distillation-guide.md](references/distillation-guide.md).
