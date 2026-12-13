import fs from "node:fs";
import path from "node:path";
import type { SkillValidationIssue, SkillValidationResult } from "../types/skills.js";
import {
  extractFrontmatterBlock,
  isPathInsideRoot,
  parseYamlObject,
} from "./parser.js";

const SKILL_NAME_REGEX = /^[a-z0-9]+(-[a-z0-9]+)*$/;
const MAX_NAME_LENGTH = 64;
const MAX_DESCRIPTION_LENGTH = 1024;
const MAX_SKILL_MD_LINES = 500;
const IGNORED_DIRS = new Set(["node_modules", ".git"]);

const NON_THIRD_PERSON_REGEX =
  /\b(i can|i will|i help|i am|i'm|you can|you will|you should|use this when you)\b/i;

interface SuspiciousScriptRule {
  code: string;
  pattern: RegExp;
  message: string;
}

const SUSPICIOUS_SCRIPT_RULES: SuspiciousScriptRule[] = [
  {
    code: "RISKY_PIPE_TO_SHELL",
    pattern: /\bcurl\b[^\n|]*\|\s*(?:\/\S*\/)?(?:ba)?sh\b/i,
    message: "Script pipes curl output directly into a shell interpreter",
  },
  {
    code: "RISKY_PIPE_TO_SHELL",
    pattern: /\bwget\b[^\n|]*\|\s*(?:\/\S*\/)?(?:ba)?sh\b/i,
    message: "Script pipes wget output directly into a shell interpreter",
  },
  {
    code: "RISKY_EVAL",
    pattern: /\beval\s*\(/,
    message: "Script contains dynamic eval() invocation",
  },
  {
    code: "HARDCODED_SECRET",
    pattern: /\b(?:AKIA|ASIA)[0-9A-Z]{16}\b/,
    message: "Script appears to contain a hardcoded AWS access key",
  },
  {
    code: "HARDCODED_SECRET",
    pattern: /\bsk-(?:proj-|live-|test-)?[A-Za-z0-9_-]{20,}\b/,
    message: "Script appears to contain a hardcoded OpenAI API key",
  },
  {
    code: "HARDCODED_SECRET",
    pattern: /\b(?:(?:ghp|gho|ghu|ghs|ghr)_[A-Za-z0-9]{20,}|github_pat_[A-Za-z0-9_]{20,})\b/,
    message: "Script appears to contain a hardcoded GitHub token",
  },
];

function checkNestedReferences(
  refsDir: string,
  realSkillDir: string,
  warnings: SkillValidationIssue[],
): void {
  if (!fs.existsSync(refsDir)) {
    return;
  }

  let refsReal: string;
  try {
    refsReal = fs.realpathSync(refsDir);
    if (!isPathInsideRoot(refsReal, realSkillDir) || !fs.statSync(refsReal).isDirectory()) {
      return;
    }
  } catch {
    return;
  }

  const visited = new Set<string>([refsReal]);

  function walk(dir: string, dirDepth: number): void {
    let entries: fs.Dirent[];
    try {
      entries = fs.readdirSync(dir, { withFileTypes: true });
    } catch {
      return;
    }

    for (const entry of entries) {
      if (IGNORED_DIRS.has(entry.name)) {
        continue;
      }
      const fullPath = path.join(dir, entry.name);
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
        const nextDepth = dirDepth + 1;
        if (nextDepth > 1) {
          const relPath = path.relative(realSkillDir, fullPath).split(path.sep).join("/");
          warnings.push({
            level: "warning",
            code: "NESTED_REFERENCES",
            message: `references/ subdirectory "${relPath}" is nested deeper than 1 level`,
            file: relPath,
          });
        }
        if (!visited.has(realPath)) {
          visited.add(realPath);
          walk(fullPath, nextDepth);
        }
      }
    }
  }

  walk(refsDir, 0);
}

function checkSuspiciousScripts(
  scriptsDir: string,
  realSkillDir: string,
  warnings: SkillValidationIssue[],
): void {
  if (!fs.existsSync(scriptsDir)) {
    return;
  }

  let scriptsReal: string;
  try {
    scriptsReal = fs.realpathSync(scriptsDir);
    if (!isPathInsideRoot(scriptsReal, realSkillDir) || !fs.statSync(scriptsReal).isDirectory()) {
      return;
    }
  } catch {
    return;
  }

  const visited = new Set<string>([scriptsReal]);

  function walk(dir: string): void {
    let entries: fs.Dirent[];
    try {
      entries = fs.readdirSync(dir, { withFileTypes: true });
    } catch {
      return;
    }

    for (const entry of entries) {
      if (IGNORED_DIRS.has(entry.name)) {
        continue;
      }
      const fullPath = path.join(dir, entry.name);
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
        if (!visited.has(realPath)) {
          visited.add(realPath);
          walk(fullPath);
        }
      } else if (stat.isFile()) {
        let content: string;
        try {
          content = fs.readFileSync(realPath, "utf8");
        } catch {
          continue;
        }
        const relPath = path.relative(realSkillDir, fullPath).split(path.sep).join("/");
        for (const rule of SUSPICIOUS_SCRIPT_RULES) {
          if (rule.pattern.test(content)) {
            warnings.push({
              level: "warning",
              code: rule.code,
              message: `${rule.message} (${relPath})`,
              file: relPath,
            });
          }
        }
      }
    }
  }

  walk(scriptsDir);
}

/**
 * Validates a skill directory against the Agent Skills open standard.
 */
export function validateSkillDir(skillDir: string): SkillValidationResult {
  const resolvedDir = path.resolve(skillDir);
  const errors: SkillValidationIssue[] = [];
  const warnings: SkillValidationIssue[] = [];

  if (!fs.existsSync(resolvedDir)) {
    errors.push({
      level: "error",
      code: "SKILL_DIR_MISSING",
      message: `Skill directory does not exist: ${resolvedDir}`,
    });
    return { valid: false, skillDir: resolvedDir, errors, warnings };
  }

  let realSkillDir: string;
  try {
    realSkillDir = fs.realpathSync(resolvedDir);
    if (!fs.statSync(realSkillDir).isDirectory()) {
      errors.push({
        level: "error",
        code: "SKILL_DIR_INVALID",
        message: `Path is not a directory: ${resolvedDir}`,
      });
      return { valid: false, skillDir: resolvedDir, errors, warnings };
    }
  } catch (err) {
    errors.push({
      level: "error",
      code: "SKILL_DIR_INVALID",
      message: `Cannot access skill directory: ${(err as Error).message}`,
    });
    return { valid: false, skillDir: resolvedDir, errors, warnings };
  }

  const skillFile = path.join(resolvedDir, "SKILL.md");
  if (!fs.existsSync(skillFile)) {
    errors.push({
      level: "error",
      code: "SKILL_MD_MISSING",
      message: "Missing required SKILL.md file",
      file: "SKILL.md",
    });
    return { valid: false, skillDir: resolvedDir, errors, warnings };
  }

  let rawContent: string;
  try {
    rawContent = fs.readFileSync(skillFile, "utf8");
  } catch (err) {
    errors.push({
      level: "error",
      code: "SKILL_MD_UNREADABLE",
      message: `Failed to read SKILL.md: ${(err as Error).message}`,
      file: "SKILL.md",
    });
    return { valid: false, skillDir: resolvedDir, errors, warnings };
  }

  const block = extractFrontmatterBlock(rawContent);
  if (!block) {
    errors.push({
      level: "error",
      code: "INVALID_FRONTMATTER",
      message: "SKILL.md must start with valid YAML frontmatter delimited by ---",
      file: "SKILL.md",
    });
    return { valid: false, skillDir: resolvedDir, errors, warnings };
  }

  const lineCount = block.lineCount;
  if (lineCount > MAX_SKILL_MD_LINES) {
    warnings.push({
      level: "warning",
      code: "SKILL_MD_TOO_LONG",
      message: `SKILL.md has ${lineCount} lines, exceeding the ${MAX_SKILL_MD_LINES}-line progressive disclosure guideline`,
      file: "SKILL.md",
    });
  }

  const fmObj = parseYamlObject(block.yamlText);
  if (!fmObj) {
    errors.push({
      level: "error",
      code: "INVALID_FRONTMATTER",
      message: "SKILL.md frontmatter is not a valid YAML mapping",
      file: "SKILL.md",
    });
    return { valid: false, skillDir: resolvedDir, lineCount, errors, warnings };
  }

  let skillName: string | undefined;
  const rawName = fmObj.name;
  if (typeof rawName !== "string" || rawName.trim().length === 0) {
    errors.push({
      level: "error",
      code: "MISSING_NAME",
      message: "Frontmatter field 'name' is required and must be a non-empty string",
      file: "SKILL.md",
    });
  } else {
    skillName = rawName.trim();
    if (skillName.length > MAX_NAME_LENGTH) {
      errors.push({
        level: "error",
        code: "NAME_TOO_LONG",
        message: `Skill name "${skillName}" exceeds ${MAX_NAME_LENGTH} characters`,
        file: "SKILL.md",
      });
    }
    if (!SKILL_NAME_REGEX.test(skillName)) {
      errors.push({
        level: "error",
        code: "INVALID_NAME_FORMAT",
        message: `Skill name "${skillName}" must match ^[a-z0-9]+(-[a-z0-9]+)*$`,
        file: "SKILL.md",
      });
    }
    const dirBasename = path.basename(resolvedDir);
    if (skillName !== dirBasename) {
      errors.push({
        level: "error",
        code: "NAME_DIR_MISMATCH",
        message: `Skill name "${skillName}" does not match directory name "${dirBasename}"`,
        file: "SKILL.md",
      });
    }
  }

  const rawDescription = fmObj.description;
  if (typeof rawDescription !== "string" || rawDescription.trim().length === 0) {
    errors.push({
      level: "error",
      code: "MISSING_DESCRIPTION",
      message: "Frontmatter field 'description' is required and must be a non-empty string",
      file: "SKILL.md",
    });
  } else {
    const desc = rawDescription.trim();
    if (desc.length > MAX_DESCRIPTION_LENGTH) {
      errors.push({
        level: "error",
        code: "DESCRIPTION_TOO_LONG",
        message: `Description exceeds ${MAX_DESCRIPTION_LENGTH} characters`,
        file: "SKILL.md",
      });
    }
    if (NON_THIRD_PERSON_REGEX.test(desc)) {
      warnings.push({
        level: "warning",
        code: "DESCRIPTION_VOICE",
        message:
          "Description should be written in third-person instead of first-person ('I can...') or second-person ('You can...')",
        file: "SKILL.md",
      });
    }
  }

  checkNestedReferences(path.join(resolvedDir, "references"), realSkillDir, warnings);
  checkSuspiciousScripts(path.join(resolvedDir, "scripts"), realSkillDir, warnings);

  return {
    valid: errors.length === 0,
    skillDir: resolvedDir,
    name: skillName,
    lineCount,
    errors,
    warnings,
  };
}
