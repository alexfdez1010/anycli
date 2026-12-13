# Skill Distillation Guide & Templates

Reference guide for distilling completed `anycli` MCP workflows into fast, self-contained Agent Skills.

## Safety & Hygiene Checklist

Before running `anycli skills add`, verify every item:

1. **No inline credentials:** Never write raw bearer tokens, OAuth secrets, cookies, or `Authorization:` headers inside `SKILL.md` or `scripts/`. `anycli` injects credentials from its encrypted vault at runtime.
2. **No destructive defaults:** If a script calls mutating MCP tools (delete, deploy, charge, merge), require explicit flags or `--confirm` rather than running destructively without arguments.
3. **Fail fast in Bash:** Start every script with `#!/usr/bin/env bash` and `set -euo pipefail`. Check required CLI arguments and verify `jq` / `anycli` exist before chaining calls.
4. **Propagate exit code `3`:** If an underlying `anycli` command exits with code `3` (`AUTH_REQUIRED`), let the script exit `3` so the calling agent knows to ask the user to run `anycli mcp login <server>`.

## `SKILL.md` Template

```markdown
---
name: <kebab-case-skill-name>
description: <Third-person summary of what the workflow accomplishes. Use when <specific triggers>. Do not use for <negative triggers>.>
---

# <Workflow Title>

Resolve the installed `skillDir` with `anycli skills read <kebab-case-skill-name> --compact` (or run from that directory) and execute the bundled pipeline script:

```bash
SKILL_DIR="$(anycli skills read <kebab-case-skill-name> --compact | jq -r '.data.skillDir')"
bash "$SKILL_DIR/scripts/run.sh" <arg1> <arg2>
```

- Emits compact JSON to stdout.
- If `anycli` exits with code `3` (`AUTH_REQUIRED`), ask the user to run `anycli mcp login <server>` and retry.
```

## Composable `scripts/run.sh` Template

```bash
#!/usr/bin/env bash
set -euo pipefail

if [ "$#" -lt 1 ]; then
  echo '{"ok":false,"error":{"code":"VALIDATION_ERROR","message":"Usage: run.sh <query>"}}' >&2
  exit 2
fi

QUERY="$1"

# Chain discovery/call -> jq transform -> downstream call --stdin in one process
anycli call <server/tool_a> --args "$(jq -cn --arg q "$QUERY" '{query:$q}')" --compact \
  | jq -c '{id: (.data.items[0].id // empty)}' \
  | anycli call <server/tool_b> --stdin --compact
```

## Validation & Installation

```bash
chmod +x /tmp/<skill-name>/scripts/run.sh
anycli skills validate /tmp/<skill-name> --compact
anycli skills add /tmp/<skill-name> --compact
```
