import fs from "node:fs";
import path from "node:path";
import YAML from "yaml";
import type {
  SkillFrontmatter,
  SkillRecord,
  SkillResourceEntry,
} from "../types/skills.js";

const IGNORED_DIRS = new Set(["node_modules", ".git"]);

export interface ParsedSkillMarkdown {
  frontmatter: SkillFrontmatter;
  headings: string[];
  lineCount: number;
  body: string;
}

export interface FrontmatterExtractResult {
  yamlText: string;
  body: string;
  lineCount: number;
}

/**
 * Counts lines in a file consistently with POSIX line editors.
 */
export function countLines(content: string): number {
  if (content.length === 0) {
    return 0;
  }
  const normalized = content.replace(/\r\n/g, "\n");
  const stripped = normalized.endsWith("\n") ? normalized.slice(0, -1) : normalized;
  return stripped.length === 0 ? 1 : stripped.split("\n").length;
}

/**
 * Splits a SKILL.md document into raw YAML frontmatter text and markdown body.
 * Returns null if valid `---` delimiters are absent.
 */
export function extractFrontmatterBlock(rawContent: string): FrontmatterExtractResult | null {
  const withoutBom = rawContent.startsWith("\uFEFF") ? rawContent.slice(1) : rawContent;
  const normalized = withoutBom.replace(/\r\n/g, "\n");
  const lineCount = countLines(normalized);

  if (!normalized.startsWith("---\n") && normalized !== "---") {
    return null;
  }

  const lines = normalized.split("\n");
  let closingIndex = -1;
  for (let i = 1; i < lines.length; i++) {
    const line = lines[i];
    if (line !== undefined && line.trim() === "---") {
      closingIndex = i;
      break;
    }
  }

  if (closingIndex === -1) {
    return null;
  }

  const yamlText = lines.slice(1, closingIndex).join("\n");
  const body = lines.slice(closingIndex + 1).join("\n").replace(/^\n+/, "");
  return { yamlText, body, lineCount };
}

/**
 * Parses YAML text into a plain key/value record, returning null if invalid.
 */
export function parseYamlObject(yamlText: string): Record<string, unknown> | null {
  try {
    const parsed: unknown = YAML.parse(yamlText);
    if (parsed === null || typeof parsed !== "object" || Array.isArray(parsed)) {
      return null;
    }
    return parsed as Record<string, unknown>;
  } catch {
    return null;
  }
}

/**
 * Normalizes a frontmatter string-list field (tags, triggers) into unique trimmed strings.
 */
function normalizeStringArray(value: unknown): string[] {
  if (Array.isArray(value)) {
    const seen = new Set<string>();
    const out: string[] = [];
    for (const item of value) {
      if (typeof item === "string") {
        const trimmed = item.trim();
        if (trimmed.length > 0 && !seen.has(trimmed)) {
          seen.add(trimmed);
          out.push(trimmed);
        }
      }
    }
    return out;
  }
  if (typeof value === "string") {
    const seen = new Set<string>();
    const out: string[] = [];
    for (const part of value.split(",")) {
      const trimmed = part.trim();
      if (trimmed.length > 0 && !seen.has(trimmed)) {
        seen.add(trimmed);
        out.push(trimmed);
      }
    }
    return out;
  }
  return [];
}

/**
 * Extracts `#`, `##`, and `###` heading text from markdown while skipping fenced code blocks.
 */
export function extractMarkdownHeadings(markdown: string): string[] {
  const headings: string[] = [];
  const lines = markdown.replace(/\r\n/g, "\n").split("\n");
  let activeFence: string | null = null;

  for (const line of lines) {
    const fenceMatch = line.match(/^\s*(```+|~~~+)/);
    if (fenceMatch?.[1]) {
      const marker = fenceMatch[1][0] ?? "`";
      if (activeFence === null) {
        activeFence = marker;
      } else if (activeFence === marker) {
        activeFence = null;
      }
      continue;
    }

    if (activeFence !== null) {
      continue;
    }

    const headingMatch = line.match(/^\s{0,3}(#{1,3})\s+(.+?)\s*#*$/);
    if (headingMatch?.[2]) {
      const text = headingMatch[2].trim();
      if (text.length > 0) {
        headings.push(text);
      }
    }
  }

  return headings;
}

/**
 * Parses SKILL.md content into structured frontmatter, headings, lineCount, and body.
 * Returns null if frontmatter is missing/invalid or `name` is absent.
 */
export function parseSkillMarkdown(rawContent: string): ParsedSkillMarkdown | null {
  const block = extractFrontmatterBlock(rawContent);
  if (!block) {
    return null;
  }

  const rawObj = parseYamlObject(block.yamlText);
  if (!rawObj) {
    return null;
  }

  const rawName = rawObj.name;
  if (typeof rawName !== "string" || rawName.trim().length === 0) {
    return null;
  }

  const rawDescription = rawObj.description;
  const description = typeof rawDescription === "string" ? rawDescription.trim() : "";
  const tags = normalizeStringArray(rawObj.tags);
  const triggers = normalizeStringArray(rawObj.triggers);

  const frontmatter: SkillFrontmatter = {
    ...rawObj,
    name: rawName.trim(),
    description,
    tags,
    triggers,
  };

  return {
    frontmatter,
    headings: extractMarkdownHeadings(block.body),
    lineCount: block.lineCount,
    body: block.body,
  };
}

function classifyResourceCategory(relativePath: string): SkillResourceEntry["category"] {
  const firstSegment = relativePath.split("/")[0];
  if (firstSegment === "scripts" || firstSegment === "references" || firstSegment === "assets") {
    return firstSegment;
  }
  return "other";
}

/**
 * Checks whether `candidateRealPath` is contained within `realRootDir`.
 */
export function isPathInsideRoot(candidateRealPath: string, realRootDir: string): boolean {
  return (
    candidateRealPath === realRootDir ||
    candidateRealPath.startsWith(realRootDir + path.sep)
  );
}

/**
 * Recursively collects Level 3 resources in a skill directory, ignoring `node_modules`
 * and `.git`, and blocking symlinks whose realpath escapes `realSkillDir`.
 */
export function collectSkillResources(
  skillDir: string,
  realSkillDir: string,
): SkillResourceEntry[] {
  const entries: SkillResourceEntry[] = [];
  const visitedRealDirs = new Set<string>([realSkillDir]);

  function walk(currentDir: string, isTopLevel: boolean): void {
    let dirItems: fs.Dirent[];
    try {
      dirItems = fs.readdirSync(currentDir, { withFileTypes: true });
    } catch {
      return;
    }

    for (const item of dirItems) {
      if (IGNORED_DIRS.has(item.name)) {
        continue;
      }
      if (isTopLevel && item.name === "SKILL.md") {
        continue;
      }

      const fullPath = path.join(currentDir, item.name);
      let realPath: string;
      let stat: fs.Stats;

      try {
        realPath = fs.realpathSync(fullPath);
        if (!isPathInsideRoot(realPath, realSkillDir)) {
          continue;
        }
        stat = fs.statSync(realPath);
      } catch {
        continue;
      }

      if (stat.isDirectory()) {
        if (visitedRealDirs.has(realPath)) {
          continue;
        }
        visitedRealDirs.add(realPath);
        walk(fullPath, false);
      } else if (stat.isFile()) {
        const relativePath = path
          .relative(skillDir, fullPath)
          .split(path.sep)
          .join("/");
        entries.push({
          relativePath,
          category: classifyResourceCategory(relativePath),
          sizeBytes: stat.size,
        });
      }
    }
  }

  walk(skillDir, true);
  entries.sort((a, b) => a.relativePath.localeCompare(b.relativePath));
  return entries;
}

/**
 * Parses a single skill directory into a SkillRecord, or returns null if SKILL.md
 * is missing or has invalid frontmatter.
 */
export function parseSkillDir(skillDir: string, sourceRoot: string): SkillRecord | null {
  const resolvedDir = path.resolve(skillDir);
  const resolvedRoot = path.resolve(sourceRoot);
  const skillFile = path.join(resolvedDir, "SKILL.md");

  let realSkillDir: string;
  let dirStat: fs.Stats;
  let fileStat: fs.Stats;
  let rawContent: string;

  try {
    realSkillDir = fs.realpathSync(resolvedDir);
    dirStat = fs.statSync(realSkillDir);
    if (!dirStat.isDirectory()) {
      return null;
    }
    fileStat = fs.statSync(skillFile);
    if (!fileStat.isFile()) {
      return null;
    }
    rawContent = fs.readFileSync(skillFile, "utf8");
  } catch {
    return null;
  }

  const parsed = parseSkillMarkdown(rawContent);
  if (!parsed) {
    return null;
  }

  const resources = collectSkillResources(resolvedDir, realSkillDir);
  const mtimeMs = Math.max(dirStat.mtimeMs, fileStat.mtimeMs);

  return {
    name: parsed.frontmatter.name,
    description: parsed.frontmatter.description,
    tags: parsed.frontmatter.tags ?? [],
    triggers: parsed.frontmatter.triggers ?? [],
    frontmatter: parsed.frontmatter,
    skillDir: resolvedDir,
    realSkillDir,
    skillFile,
    sourceRoot: resolvedRoot,
    linkedIn: [resolvedDir],
    headings: parsed.headings,
    lineCount: parsed.lineCount,
    body: parsed.body,
    resources,
    mtimeMs,
  };
}
