---
name: anycli-skills
description: Searches, reads, validates, and manages reusable Agent Skills across global AI coding agents using three-tier progressive disclosure via the anycli CLI. Use when an agent needs to discover installed skills, load SKILL.md instructions or bundled resources on demand, sync skills across agent directories, or validate a skill directory. Do not use for discovering or calling MCP server tools, managing OAuth tokens, or editing non-skill project files.
---

# anycli Global Skills Workflow

Use `anycli skills` to discover and load reusable Agent Skills across all configured global and local skill roots (`~/.anycli/skills`, `~/.agents/skills`, `~/.claude/skills`, `~/.codex/skills`, `~/.gemini/skills`, `~/.cursor/skills`) without overloading the context window.

## Three-Tier Progressive Disclosure

Load only the minimum skill content needed at each step:

### Level 1 — Search metadata and triggers

```bash
anycli skills search "<query>" --compact
```

- Uses BM25 weighted search across skill names, descriptions, tags, triggers, headings, and resource filenames.
- Returns matching skill names, descriptions, `skillDir`, `linkedIn`, and bundled `resources`.
- To list all discovered skills without a query:

```bash
anycli skills list --compact
```

### Level 2 — Read `SKILL.md` instructions

Once a relevant skill is identified, read its `SKILL.md` body:

```bash
anycli skills read <name> --compact
```

- Returns the skill's frontmatter, markdown instructions, and available Level 3 resource paths.

### Level 3 — Load bundled resources on demand

When instructions reference files in `references/`, `scripts/`, or `assets/`, load only the specific file needed:

```bash
anycli skills resource <name> <relative-path> --compact
```

Example:

```bash
anycli skills resource anycli-mcp references/commands.md --compact
```

## Validating & Syncing Skills

### Validate a skill directory

Before publishing or syncing a new or edited skill, run strict validation against the Agent Skills open standard:

```bash
anycli skills validate <dir> --compact
```

Verify that `valid` is `true` with zero `errors` and zero `warnings`.

### Rebuild index and sync global targets

- Rebuild the local skills search index (`~/.anycli/cache/skills.json`):

```bash
anycli skills index --compact
```

- Sync canonical skills from `~/.anycli/skills/` to configured agent directories (using copy mode for `~/.gemini/skills` and symlinks or copies for other targets):

```bash
anycli skills sync --compact
```

## Authoring Rules Reference

For full frontmatter requirements, naming conventions, third-person description rules, progressive disclosure guidelines, and common validation errors, read [references/authoring.md](references/authoring.md).
