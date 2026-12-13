import fs from "node:fs";
import path from "node:path";
import { expandTilde } from "../core/paths.js";
import type { SkillRecord } from "../types/skills.js";
import { parseSkillDir } from "./parser.js";

/**
 * Resolves configured skill roots plus optional project-local `.agents/skills` and
 * `.claude/skills` directories, deduplicated in discovery order.
 */
export function resolveEffectiveSkillRoots(roots: string[], cwd?: string): string[] {
  const combined: string[] = [...roots];
  if (cwd && cwd.trim().length > 0) {
    const resolvedCwd = path.resolve(expandTilde(cwd.trim()));
    combined.push(
      path.join(resolvedCwd, ".agents", "skills"),
      path.join(resolvedCwd, ".claude", "skills"),
    );
  }

  const seen = new Set<string>();
  const normalized: string[] = [];
  for (const rawRoot of combined) {
    const trimmed = rawRoot.trim();
    if (trimmed.length === 0) {
      continue;
    }
    const resolved = path.resolve(expandTilde(trimmed));
    if (!seen.has(resolved)) {
      seen.add(resolved);
      normalized.push(resolved);
    }
  }
  return normalized;
}

/**
 * Scans global and optional project-local skill roots, deduplicating symlinked skills
 * by `fs.realpathSync(skillDir)` and recording all discovered locations in `linkedIn`.
 */
export function scanSkillRoots(roots: string[], cwd?: string): SkillRecord[] {
  const effectiveRoots = resolveEffectiveSkillRoots(roots, cwd);
  const byRealDir = new Map<string, SkillRecord>();

  for (const root of effectiveRoots) {
    let entries: fs.Dirent[];
    try {
      const rootStat = fs.statSync(root);
      if (!rootStat.isDirectory()) {
        continue;
      }
      entries = fs.readdirSync(root, { withFileTypes: true });
    } catch {
      continue;
    }

    entries.sort((a, b) => a.name.localeCompare(b.name));

    for (const entry of entries) {
      if (entry.name.startsWith(".")) {
        continue;
      }

      const candidateDir = path.join(root, entry.name);
      let realDir: string;
      try {
        realDir = fs.realpathSync(candidateDir);
        const stat = fs.statSync(realDir);
        if (!stat.isDirectory()) {
          continue;
        }
      } catch {
        continue;
      }

      const existing = byRealDir.get(realDir);
      if (existing) {
        if (!existing.linkedIn.includes(candidateDir)) {
          existing.linkedIn.push(candidateDir);
        }
        continue;
      }

      const parsed = parseSkillDir(candidateDir, root);
      if (parsed) {
        byRealDir.set(realDir, parsed);
      }
    }
  }

  return Array.from(byRealDir.values()).sort((a, b) => a.name.localeCompare(b.name));
}
