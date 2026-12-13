import { execFileSync } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import type { ConfigStore } from "../core/config.js";
import { AnycliError } from "../core/errors.js";
import {
  ensureDirSecure,
  expandTilde,
  type AnycliPaths,
  type GlobalAgentSkillTarget,
} from "../core/paths.js";
import type {
  SkillRecord,
  SkillSearchHit,
  SkillValidationResult,
} from "../types/skills.js";
import { isPathInsideRoot, parseSkillDir, parseSkillMarkdown } from "./parser.js";
import { scanSkillRoots } from "./scanner.js";
import {
  loadOrBuildSkillIndex,
  matchesSourceFilter,
  searchSkills,
} from "./search.js";
import { validateSkillDir } from "./validator.js";

export type GlobalSyncAgent = GlobalAgentSkillTarget["agent"];

export interface SyncedSkillEntry {
  skill: string;
  target: string;
  mode: "symlink" | "copy";
}

const IGNORED_COPY_DIRS = new Set([".git", "node_modules"]);

function isGitSource(source: string): boolean {
  const trimmed = source.trim();
  if (/^(https?:\/\/|git@|ssh:\/\/|git:\/\/)/i.test(trimmed)) {
    return true;
  }
  if (trimmed.endsWith(".git")) {
    const localCandidate = path.resolve(expandTilde(trimmed));
    return !fs.existsSync(localCandidate);
  }
  return false;
}

function removeEntryIfExists(targetPath: string): boolean {
  try {
    const stat = fs.lstatSync(targetPath);
    if (stat.isSymbolicLink()) {
      fs.unlinkSync(targetPath);
    } else {
      fs.rmSync(targetPath, { recursive: true, force: true });
    }
    return true;
  } catch (err) {
    if ((err as NodeJS.ErrnoException).code === "ENOENT") {
      return false;
    }
    throw err;
  }
}

function copySkillDirSafe(srcDir: string, destDir: string): void {
  const realSrcDir = fs.realpathSync(srcDir);
  fs.mkdirSync(destDir, { recursive: true });

  function copyRecursive(currentSrc: string, currentDest: string): void {
    const entries = fs.readdirSync(currentSrc, { withFileTypes: true });
    for (const entry of entries) {
      if (IGNORED_COPY_DIRS.has(entry.name)) {
        continue;
      }
      const srcPath = path.join(currentSrc, entry.name);
      const destPath = path.join(currentDest, entry.name);

      let realPath: string;
      let stat: fs.Stats;
      try {
        realPath = fs.realpathSync(srcPath);
        if (!isPathInsideRoot(realPath, realSrcDir)) {
          continue;
        }
        stat = fs.statSync(realPath);
      } catch {
        continue;
      }

      if (stat.isDirectory()) {
        fs.mkdirSync(destPath, { recursive: true });
        copyRecursive(srcPath, destPath);
      } else if (stat.isFile()) {
        fs.copyFileSync(realPath, destPath);
        try {
          fs.chmodSync(destPath, stat.mode);
        } catch {
          // Ignore chmod errors on platforms/filesystems without POSIX modes
        }
      }
    }
  }

  copyRecursive(srcDir, destDir);
}

export class SkillsManager {
  constructor(
    private readonly paths: AnycliPaths,
    private readonly configStore: ConfigStore,
  ) {}

  private getConfiguredRoots(): string[] {
    const config = this.configStore.load();
    if (config.skillRoots.length > 0) {
      return config.skillRoots;
    }
    return [
      this.paths.skillsDir,
      ...this.paths.globalAgentTargets.map((t) => t.skillsDir),
    ];
  }

  list(opts?: { cwd?: string; tag?: string; source?: string }): SkillRecord[] {
    const skills = scanSkillRoots(this.getConfiguredRoots(), opts?.cwd);
    return skills.filter((skill) => {
      if (opts?.tag && opts.tag.trim().length > 0) {
        const needle = opts.tag.trim().toLowerCase();
        if (!skill.tags.some((t) => t.toLowerCase() === needle)) {
          return false;
        }
      }
      if (opts?.source && opts.source.trim().length > 0) {
        if (!matchesSourceFilter(skill, opts.source)) {
          return false;
        }
      }
      return true;
    });
  }

  search(
    query: string,
    opts?: { cwd?: string; tag?: string; source?: string; limit?: number },
  ): SkillSearchHit[] {
    return searchSkills(this.paths, this.getConfiguredRoots(), query, opts);
  }

  read(name: string, opts?: { cwd?: string }): SkillRecord {
    const trimmed = name.trim();
    const skills = scanSkillRoots(this.getConfiguredRoots(), opts?.cwd);
    const match = skills.find((s) => s.name === trimmed);
    if (!match) {
      throw new AnycliError("NOT_FOUND", `Skill "${name}" not found`);
    }
    return match;
  }

  readResource(
    name: string,
    relativePath: string,
    opts?: { cwd?: string },
  ): { name: string; relativePath: string; content: string; sizeBytes: number } {
    const skill = this.read(name, opts);
    const trimmedPath = relativePath.trim();

    if (
      trimmedPath.length === 0 ||
      trimmedPath.includes("\0") ||
      path.isAbsolute(trimmedPath)
    ) {
      throw new AnycliError(
        "VALIDATION_ERROR",
        `Invalid resource path "${relativePath}": must be a relative path inside skill "${skill.name}"`,
      );
    }

    const resolved = path.resolve(skill.realSkillDir, trimmedPath);
    if (
      resolved === skill.realSkillDir ||
      !resolved.startsWith(skill.realSkillDir + path.sep)
    ) {
      throw new AnycliError(
        "VALIDATION_ERROR",
        `Path traversal blocked for resource "${relativePath}" in skill "${skill.name}"`,
      );
    }

    try {
      fs.lstatSync(resolved);
    } catch (err) {
      if ((err as NodeJS.ErrnoException).code === "ENOENT") {
        throw new AnycliError(
          "NOT_FOUND",
          `Resource "${relativePath}" not found in skill "${skill.name}"`,
        );
      }
      throw new AnycliError(
        "IO_ERROR",
        `Failed to inspect resource "${relativePath}": ${(err as Error).message}`,
        { cause: err },
      );
    }

    let realTarget: string;
    let stat: fs.Stats;
    try {
      realTarget = fs.realpathSync(resolved);
      if (
        realTarget === skill.realSkillDir ||
        !realTarget.startsWith(skill.realSkillDir + path.sep)
      ) {
        throw new AnycliError(
          "VALIDATION_ERROR",
          `Symlink path traversal blocked for resource "${relativePath}" in skill "${skill.name}"`,
        );
      }
      stat = fs.statSync(realTarget);
    } catch (err) {
      if (err instanceof AnycliError) {
        throw err;
      }
      throw new AnycliError(
        "NOT_FOUND",
        `Resource "${relativePath}" not found in skill "${skill.name}"`,
        { cause: err },
      );
    }

    if (!stat.isFile()) {
      throw new AnycliError(
        "VALIDATION_ERROR",
        `Resource "${relativePath}" in skill "${skill.name}" is not a file`,
      );
    }

    const content = fs.readFileSync(realTarget, "utf8");
    return {
      name: skill.name,
      relativePath: trimmedPath.replace(/\\/g, "/"),
      content,
      sizeBytes: stat.size,
    };
  }

  add(
    source: string,
    opts?: { name?: string; copy?: boolean; sync?: boolean },
  ): { skill: SkillRecord; syncedTo: string[] } {
    const trimmedSource = source.trim();
    if (trimmedSource.length === 0) {
      throw new AnycliError("VALIDATION_ERROR", "Skill source path or URL cannot be empty");
    }

    let tmpRoot: string | undefined;
    try {
      let sourceDir: string;
      const fromGit = isGitSource(trimmedSource);

      if (fromGit) {
        tmpRoot = fs.mkdtempSync(path.join(os.tmpdir(), "anycli-skill-"));
        const cloneDir = path.join(tmpRoot, "cloned");
        try {
          execFileSync("git", ["clone", "--depth", "1", trimmedSource, cloneDir], {
            stdio: "pipe",
          });
        } catch (err) {
          throw new AnycliError(
            "CONNECTION_ERROR",
            `Failed to clone skill repository from ${trimmedSource}: ${(err as Error).message}`,
            { cause: err },
          );
        }
        sourceDir = cloneDir;
      } else {
        sourceDir = path.resolve(expandTilde(trimmedSource));
        if (!fs.existsSync(sourceDir)) {
          throw new AnycliError("NOT_FOUND", `Skill source directory not found: ${sourceDir}`);
        }
        if (!fs.statSync(sourceDir).isDirectory()) {
          throw new AnycliError("VALIDATION_ERROR", `Skill source is not a directory: ${sourceDir}`);
        }
      }

      let validation: SkillValidationResult;
      let targetSkillName: string;

      if (fromGit || opts?.name) {
        const skillMdPath = path.join(sourceDir, "SKILL.md");
        let parsedName: string | undefined;
        if (fs.existsSync(skillMdPath)) {
          const parsed = parseSkillMarkdown(fs.readFileSync(skillMdPath, "utf8"));
          parsedName = parsed?.frontmatter.name;
        }
        const candidateName = opts?.name?.trim() || parsedName || path.basename(sourceDir);
        if (!tmpRoot) {
          tmpRoot = fs.mkdtempSync(path.join(os.tmpdir(), "anycli-skill-"));
        }
        const stagedDir = path.join(tmpRoot, "staged", candidateName);
        copySkillDirSafe(sourceDir, stagedDir);
        validation = validateSkillDir(stagedDir);
        targetSkillName = candidateName;
      } else {
        validation = validateSkillDir(sourceDir);
        targetSkillName = validation.name ?? path.basename(sourceDir);
      }

      if (validation.errors.length > 0) {
        const summary = validation.errors.map((e) => e.message).join("; ");
        throw new AnycliError("VALIDATION_ERROR", `Skill validation failed: ${summary}`, {
          details: validation,
        });
      }

      ensureDirSecure(this.paths.skillsDir);
      const destDir = path.join(this.paths.skillsDir, targetSkillName);

      const realSource = fs.realpathSync(sourceDir);
      const alreadyInPlace =
        fs.existsSync(destDir) && fs.realpathSync(destDir) === realSource;

      if (!alreadyInPlace) {
        removeEntryIfExists(destDir);
        copySkillDirSafe(sourceDir, destDir);
      }

      const skill = parseSkillDir(destDir, this.paths.skillsDir);
      if (!skill) {
        throw new AnycliError(
          "IO_ERROR",
          `Installed skill at ${destDir} could not be parsed`,
        );
      }

      let syncedTo: string[] = [];
      if (opts?.sync !== false) {
        const syncResult = this.syncGlobal({ copy: opts?.copy });
        syncedTo = syncResult.synced
          .filter((entry) => entry.skill === skill.name)
          .map((entry) => entry.target);
      }

      return { skill, syncedTo };
    } finally {
      if (tmpRoot) {
        fs.rmSync(tmpRoot, { recursive: true, force: true });
      }
    }
  }

  remove(name: string): { removed: string; unlinkedFrom: string[] } {
    const trimmed = name.trim();
    if (
      trimmed.length === 0 ||
      trimmed.includes("/") ||
      trimmed.includes("\\") ||
      trimmed.includes("..")
    ) {
      throw new AnycliError("VALIDATION_ERROR", `Invalid skill name "${name}"`);
    }

    const canonicalDir = path.join(this.paths.skillsDir, trimmed);
    const removedCanonical = removeEntryIfExists(canonicalDir);

    const unlinkedFrom: string[] = [];
    for (const target of this.paths.globalAgentTargets) {
      const targetPath = path.join(target.skillsDir, trimmed);
      if (removeEntryIfExists(targetPath)) {
        unlinkedFrom.push(targetPath);
      }
    }

    if (!removedCanonical && unlinkedFrom.length === 0) {
      throw new AnycliError("NOT_FOUND", `Skill "${name}" not found`);
    }

    return {
      removed: trimmed,
      unlinkedFrom,
    };
  }

  validate(targetPathOrName: string, opts?: { cwd?: string }): SkillValidationResult {
    const trimmed = targetPathOrName.trim();
    const expanded = expandTilde(trimmed);
    const resolvedCandidate = path.resolve(expanded);

    if (
      fs.existsSync(resolvedCandidate) ||
      trimmed.includes("/") ||
      trimmed.includes("\\") ||
      trimmed.startsWith(".")
    ) {
      return validateSkillDir(resolvedCandidate);
    }

    const skill = this.read(trimmed, opts);
    return validateSkillDir(skill.skillDir);
  }

  syncGlobal(opts?: {
    copy?: boolean;
    targets?: GlobalSyncAgent[];
  }): { synced: SyncedSkillEntry[] } {
    const config = this.configStore.load();

    const activeTargets = this.paths.globalAgentTargets.filter((target) => {
      if (opts?.targets && opts.targets.length > 0) {
        return opts.targets.includes(target.agent);
      }
      if (
        target.agent === "agents" ||
        target.agent === "claude" ||
        config.globalSyncTargets.includes(target.agent)
      ) {
        return true;
      }
      return fs.existsSync(target.rootDir);
    });

    const canonicalSkills = scanSkillRoots([this.paths.skillsDir]);
    const synced: SyncedSkillEntry[] = [];

    for (const target of activeTargets) {
      fs.mkdirSync(target.skillsDir, { recursive: true });
      const mode: "symlink" | "copy" = opts?.copy || target.preferCopy ? "copy" : "symlink";

      for (const skill of canonicalSkills) {
        const dest = path.join(target.skillsDir, skill.name);
        removeEntryIfExists(dest);

        if (mode === "symlink") {
          fs.symlinkSync(skill.realSkillDir, dest, "dir");
        } else {
          copySkillDirSafe(skill.realSkillDir, dest);
        }

        synced.push({
          skill: skill.name,
          target: dest,
          mode,
        });
      }
    }

    return { synced };
  }

  rebuildIndex(opts?: { cwd?: string }): { skillsIndexed: number; cacheFile: string } {
    const index = loadOrBuildSkillIndex(this.paths, this.getConfiguredRoots(), {
      cwd: opts?.cwd,
      forceRebuild: true,
    });
    return {
      skillsIndexed: index.documents.length,
      cacheFile: this.paths.skillsCacheFile,
    };
  }
}
