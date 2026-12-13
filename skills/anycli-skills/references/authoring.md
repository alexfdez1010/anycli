# Agent Skills Authoring & Validation Rules

This guide summarizes the Agent Skills open standard enforced by `anycli skills validate <dir>`.

## Directory Layout

Every skill lives in its own directory whose folder name matches the skill `name`:

```text
my-skill/
├── SKILL.md            # Required: YAML frontmatter + concise markdown instructions
├── references/         # Optional: detailed docs loaded on demand (Level 3)
├── scripts/            # Optional: helper scripts executed or inspected as needed
└── assets/             # Optional: templates, schemas, or static assets
```

## YAML Frontmatter Requirements

`SKILL.md` must begin on line 1 with `---`, followed by valid YAML and a closing `---`.

### `name` (required)

- Must match the parent directory name exactly.
- Lowercase alphanumeric characters and single hyphens only: `^[a-z0-9]+(-[a-z0-9]+)*$`.
- Maximum 64 characters.
- No leading, trailing, or consecutive hyphens (`--`), underscores, spaces, or uppercase letters.

### `description` (required)

- Maximum 1024 characters.
- Must be written in **third-person** voice (avoid `"I can"`, `"I will"`, `"You should"`, `"You can"`, `"We"`).
- Must include clear **positive triggers** (`"Use when..."`) so agents know when to activate the skill.
- Must include explicit **negative triggers** (`"Do not use for..."`) to prevent false-positive activation.

### Optional Metadata

- `tags` — Array of lowercase keywords for search indexing.
- `triggers` — Array of short trigger phrases.
- `version` — Semantic version string.
- `author` — Author name or handle.

## Body & Progressive Disclosure Rules

- Keep `SKILL.md` concise and actionable: aim for **under 200 lines** (validators warn or fail when files grow bloated, and always keep below 500 lines).
- Move exhaustive command references, large schemas, and long examples into `references/*.md` and link to them with relative paths (`[references/guide.md](references/guide.md)`).
- Always use forward slashes (`/`) in relative paths.
- Never reference files outside the skill directory or include broken relative links.
- Never embed raw API keys, OAuth tokens, or passwords in skill files.

## Pre-Sync Checklist

1. Folder name equals `frontmatter.name`.
2. `description` is third-person, <= 1024 chars, and states both positive and negative triggers.
3. `SKILL.md` body is < 200 lines with clear imperative steps.
4. All linked `references/`, `scripts/`, and `assets/` paths exist inside the skill directory.
5. `anycli skills validate <dir>` reports `valid: true`, `0` errors, and `0` warnings.
6. Run `anycli skills sync` and `anycli skills index` after adding or updating canonical skills in `~/.anycli/skills/`.
