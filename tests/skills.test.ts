import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { afterEach, beforeEach, describe, expect, it } from "vitest";
import { ConfigStore, defaultConfig } from "../src/core/config.js";
import { AnycliError } from "../src/core/errors.js";
import { ensureBaseDirs, resolvePaths, type AnycliPaths } from "../src/core/paths.js";
import {
  SkillsManager,
  loadOrBuildSkillIndex,
  parseSkillDir,
  scanSkillRoots,
  tokenize,
  validateSkillDir,
} from "../src/skills/index.js";

function createTestEnvironment(): {
  tmpRoot: string;
  paths: AnycliPaths;
  configStore: ConfigStore;
  manager: SkillsManager;
} {
  const tmpRoot = fs.mkdtempSync(path.join(os.tmpdir(), "anycli-skills-test-"));
  const anycliHome = path.join(tmpRoot, ".anycli");
  const basePaths = resolvePaths(anycliHome);

  const paths: AnycliPaths = {
    ...basePaths,
    globalAgentTargets: [
      {
        agent: "agents",
        rootDir: path.join(tmpRoot, ".agents"),
        skillsDir: path.join(tmpRoot, ".agents", "skills"),
        preferCopy: false,
      },
      {
        agent: "claude",
        rootDir: path.join(tmpRoot, ".claude"),
        skillsDir: path.join(tmpRoot, ".claude", "skills"),
        preferCopy: false,
      },
      {
        agent: "codex",
        rootDir: path.join(tmpRoot, ".codex"),
        skillsDir: path.join(tmpRoot, ".codex", "skills"),
        preferCopy: false,
      },
      {
        agent: "gemini",
        rootDir: path.join(tmpRoot, ".gemini"),
        skillsDir: path.join(tmpRoot, ".gemini", "skills"),
        preferCopy: true,
      },
      {
        agent: "cursor",
        rootDir: path.join(tmpRoot, ".cursor"),
        skillsDir: path.join(tmpRoot, ".cursor", "skills"),
        preferCopy: false,
      },
    ],
  };

  ensureBaseDirs(paths);
  const configStore = new ConfigStore(paths);
  configStore.save(defaultConfig(paths));
  const manager = new SkillsManager(paths, configStore);

  return { tmpRoot, paths, configStore, manager };
}

function writeSkillFixture(
  rootDir: string,
  dirName: string,
  skillMdContent: string,
  extraFiles?: Record<string, string>,
): string {
  const skillDir = path.join(rootDir, dirName);
  fs.mkdirSync(skillDir, { recursive: true });
  fs.writeFileSync(path.join(skillDir, "SKILL.md"), skillMdContent, "utf8");

  if (extraFiles) {
    for (const [relPath, content] of Object.entries(extraFiles)) {
      const fullPath = path.join(skillDir, relPath);
      fs.mkdirSync(path.dirname(fullPath), { recursive: true });
      fs.writeFileSync(fullPath, content, "utf8");
    }
  }

  return skillDir;
}

describe("Skills subsystem", () => {
  let tmpRoot: string;
  let paths: AnycliPaths;
  let configStore: ConfigStore;
  let manager: SkillsManager;

  beforeEach(() => {
    const env = createTestEnvironment();
    tmpRoot = env.tmpRoot;
    paths = env.paths;
    configStore = env.configStore;
    manager = env.manager;
  });

  afterEach(() => {
    fs.rmSync(tmpRoot, { recursive: true, force: true });
  });

  describe("parser", () => {
    it("parses frontmatter, headings (excluding code fences), and Level 3 resources", () => {
      const outsideSecret = path.join(tmpRoot, "outside-secret.txt");
      fs.writeFileSync(outsideSecret, "TOP_SECRET", "utf8");

      const skillDir = writeSkillFixture(
        paths.skillsDir,
        "kube-ops",
        [
          "---",
          "name: kube-ops",
          "description: Operates Kubernetes clusters and diagnoses pod failures.",
          "tags:",
          "  - kubernetes",
          "  - devops",
          "triggers:",
          "  - kubectl",
          "---",
          "",
          "# Kubernetes Operations",
          "",
          "```bash",
          "# This comment inside a fence is not a heading",
          "kubectl get pods",
          "```",
          "",
          "## Pod Debugging",
          "### CrashLoopBackOff",
          "Inspect container logs first.",
          "",
        ].join("\n"),
        {
          "scripts/check.sh": "#!/usr/bin/env bash\necho ok\n",
          "references/runbook.md": "# Runbook\nCheck events.\n",
          "assets/template.yaml": "kind: ConfigMap\n",
          "notes.txt": "extra notes\n",
          "node_modules/pkg/index.js": "module.exports = {};\n",
          ".git/HEAD": "ref: refs/heads/main\n",
        },
      );

      // Add an escaping symlink that must be blocked by resource collector
      fs.symlinkSync(outsideSecret, path.join(skillDir, "references", "leak.txt"));

      const record = parseSkillDir(skillDir, paths.skillsDir);
      expect(record).not.toBeNull();
      expect(record?.name).toBe("kube-ops");
      expect(record?.description).toBe(
        "Operates Kubernetes clusters and diagnoses pod failures.",
      );
      expect(record?.tags).toEqual(["kubernetes", "devops"]);
      expect(record?.triggers).toEqual(["kubectl"]);
      expect(record?.headings).toEqual([
        "Kubernetes Operations",
        "Pod Debugging",
        "CrashLoopBackOff",
      ]);
      expect(record?.lineCount).toBe(20);
      expect(record?.body).toContain("# Kubernetes Operations");
      expect(record?.resources.map((r) => [r.relativePath, r.category])).toEqual([
        ["assets/template.yaml", "assets"],
        ["notes.txt", "other"],
        ["references/runbook.md", "references"],
        ["scripts/check.sh", "scripts"],
      ]);
    });

    it("returns null when SKILL.md or YAML frontmatter is missing or invalid", () => {
      const missingDir = path.join(paths.skillsDir, "no-skill-md");
      fs.mkdirSync(missingDir, { recursive: true });
      expect(parseSkillDir(missingDir, paths.skillsDir)).toBeNull();

      const badFmDir = writeSkillFixture(
        paths.skillsDir,
        "bad-fm",
        "# No frontmatter here\nJust markdown.\n",
      );
      expect(parseSkillDir(badFmDir, paths.skillsDir)).toBeNull();

      const brokenYamlDir = writeSkillFixture(
        paths.skillsDir,
        "broken-yaml",
        "---\nname: [unclosed\n---\nBody\n",
      );
      expect(parseSkillDir(brokenYamlDir, paths.skillsDir)).toBeNull();
    });
  });

  describe("scanner & symlink deduplication", () => {
    it("deduplicates symlinked skills across multiple global roots and records linkedIn", () => {
      const canonicalSkill = writeSkillFixture(
        paths.skillsDir,
        "shared-skill",
        [
          "---",
          "name: shared-skill",
          "description: Shared skill available across multiple agent directories.",
          "tags: [shared]",
          "---",
          "# Shared Skill",
        ].join("\n"),
      );

      fs.mkdirSync(paths.globalAgentTargets[0]!.skillsDir, { recursive: true });
      fs.mkdirSync(paths.globalAgentTargets[1]!.skillsDir, { recursive: true });
      const agentsLink = path.join(paths.globalAgentTargets[0]!.skillsDir, "shared-skill");
      const claudeLink = path.join(paths.globalAgentTargets[1]!.skillsDir, "shared-skill");
      fs.symlinkSync(canonicalSkill, agentsLink, "dir");
      fs.symlinkSync(canonicalSkill, claudeLink, "dir");

      const roots = [
        paths.skillsDir,
        paths.globalAgentTargets[0]!.skillsDir,
        paths.globalAgentTargets[1]!.skillsDir,
      ];
      const scanned = scanSkillRoots(roots);

      expect(scanned).toHaveLength(1);
      expect(scanned[0]?.name).toBe("shared-skill");
      expect(scanned[0]?.skillDir).toBe(path.resolve(canonicalSkill));
      expect(scanned[0]?.linkedIn).toEqual([
        path.resolve(canonicalSkill),
        path.resolve(agentsLink),
        path.resolve(claudeLink),
      ]);
    });

    it("discovers project-local .agents/skills and .claude/skills when cwd is passed", () => {
      const projectDir = path.join(tmpRoot, "my-project");
      writeSkillFixture(
        path.join(projectDir, ".agents", "skills"),
        "local-agents-skill",
        "---\nname: local-agents-skill\ndescription: Local project skill.\n---\n# Local\n",
      );
      writeSkillFixture(
        path.join(projectDir, ".claude", "skills"),
        "local-claude-skill",
        "---\nname: local-claude-skill\ndescription: Local claude skill.\n---\n# Local\n",
      );

      const scanned = scanSkillRoots([paths.skillsDir], projectDir);
      expect(scanned.map((s) => s.name)).toEqual([
        "local-agents-skill",
        "local-claude-skill",
      ]);
    });
  });

  describe("search & index cache", () => {
    it("tokenizes camelCase, snake_case, and kebab-case while keeping compounds", () => {
      const tokens = tokenize("deployKubernetes_app-v2");
      expect(tokens).toContain("deploy");
      expect(tokens).toContain("kubernetes");
      expect(tokens).toContain("app");
      expect(tokens).toContain("v2");
      expect(tokens).toContain("deploykubernetes_app-v2");
    });

    it("ranks BM25 results accurately by field weight: name > tags > description > body", () => {
      writeSkillFixture(
        paths.skillsDir,
        "zephyr-cli",
        "---\nname: zephyr-cli\ndescription: General terminal helper.\n---\n# CLI\nBasic tool.",
      );
      writeSkillFixture(
        paths.skillsDir,
        "alpha-tags",
        "---\nname: alpha-tags\ndescription: General helper.\ntags: [zephyr]\n---\n# Tags\nBasic tool.",
      );
      writeSkillFixture(
        paths.skillsDir,
        "beta-desc",
        "---\nname: beta-desc\ndescription: Orchestrates zephyr pipelines.\n---\n# Desc\nBasic tool.",
      );
      writeSkillFixture(
        paths.skillsDir,
        "gamma-body",
        "---\nname: gamma-body\ndescription: General helper.\n---\n# Body\nMentioning zephyr zephyr zephyr in body.",
      );

      const hits = manager.search("zephyr");
      expect(hits.map((h) => h.name)).toEqual([
        "zephyr-cli",
        "alpha-tags",
        "beta-desc",
        "gamma-body",
      ]);
      expect(hits[0]?.matchedFields).toContain("name");
      expect(hits[1]?.matchedFields).toContain("tags");
      expect(hits[2]?.matchedFields).toContain("description");
      expect(hits[3]?.matchedFields).toContain("body");
      expect(hits[0]!.score).toBeGreaterThan(hits[1]!.score);
      expect(hits[1]!.score).toBeGreaterThan(hits[2]!.score);
      expect(hits[2]!.score).toBeGreaterThan(hits[3]!.score);
    });

    it("falls back to trigram/substring matching for partial queries and supports filters", () => {
      writeSkillFixture(
        paths.skillsDir,
        "terraform-cloud",
        "---\nname: terraform-cloud\ndescription: Manages infrastructure state.\ntags: [infra]\n---\n# TF",
      );
      writeSkillFixture(
        paths.skillsDir,
        "docker-compose",
        "---\nname: docker-compose\ndescription: Runs containers.\ntags: [containers]\n---\n# DC",
      );

      const partialHits = manager.search("terra");
      expect(partialHits).toHaveLength(1);
      expect(partialHits[0]?.name).toBe("terraform-cloud");

      const tagFiltered = manager.search("containers", { tag: "containers" });
      expect(tagFiltered).toHaveLength(1);
      expect(tagFiltered[0]?.name).toBe("docker-compose");

      const limited = manager.search("a", { limit: 1 });
      expect(limited.length).toBeLessThanOrEqual(1);
    });

    it("reuses cached index when unchanged and invalidates when skills change or rebuildIndex is called", async () => {
      writeSkillFixture(
        paths.skillsDir,
        "cache-one",
        "---\nname: cache-one\ndescription: First cached skill.\n---\n# One",
      );

      const roots = configStore.load().skillRoots;
      const firstIndex = loadOrBuildSkillIndex(paths, roots);
      expect(fs.existsSync(paths.skillsCacheFile)).toBe(true);
      expect(firstIndex.documents).toHaveLength(1);

      // Re-reading without changes must reuse identical cached updatedAt
      const secondIndex = loadOrBuildSkillIndex(paths, roots);
      expect(secondIndex.updatedAt).toBe(firstIndex.updatedAt);
      expect(secondIndex.fingerprint).toBe(firstIndex.fingerprint);

      // Adding a new skill changes fingerprint and rebuilds automatically
      await new Promise((r) => setTimeout(r, 15));
      writeSkillFixture(
        paths.skillsDir,
        "cache-two",
        "---\nname: cache-two\ndescription: Second cached skill.\n---\n# Two",
      );

      const thirdIndex = loadOrBuildSkillIndex(paths, roots);
      expect(thirdIndex.fingerprint).not.toBe(firstIndex.fingerprint);
      expect(thirdIndex.documents).toHaveLength(2);

      // Explicit rebuildIndex refreshes cache
      await new Promise((r) => setTimeout(r, 15));
      const rebuilt = manager.rebuildIndex();
      expect(rebuilt.skillsIndexed).toBe(2);
      expect(rebuilt.cacheFile).toBe(paths.skillsCacheFile);
      const afterRebuild = JSON.parse(fs.readFileSync(paths.skillsCacheFile, "utf8")) as {
        updatedAt: string;
      };
      expect(afterRebuild.updatedAt).not.toBe(thirdIndex.updatedAt);
    });
  });

  describe("progressive disclosure & path traversal protection", () => {
    it("reads Level 2 SKILL.md and Level 3 resources while blocking path traversal", () => {
      const outsideFile = path.join(tmpRoot, "secret.txt");
      fs.writeFileSync(outsideFile, "DO_NOT_READ", "utf8");

      const skillDir = writeSkillFixture(
        paths.skillsDir,
        "secure-skill",
        "---\nname: secure-skill\ndescription: Handles secure operations.\n---\n# Secure\nInstructions.",
        {
          "references/guide.md": "# Guide\nSafe content.\n",
        },
      );
      fs.symlinkSync(outsideFile, path.join(skillDir, "references", "symlink-escape.txt"));

      const level2 = manager.read("secure-skill");
      expect(level2.name).toBe("secure-skill");
      expect(level2.body).toContain("Instructions.");

      expect(() => manager.read("non-existent-skill")).toThrowError(AnycliError);
      try {
        manager.read("non-existent-skill");
      } catch (err) {
        expect((err as AnycliError).code).toBe("NOT_FOUND");
      }

      const level3 = manager.readResource("secure-skill", "references/guide.md");
      expect(level3.content).toBe("# Guide\nSafe content.\n");
      expect(level3.sizeBytes).toBeGreaterThan(0);

      // Direct relative path traversal
      expect(() => manager.readResource("secure-skill", "../../etc/passwd")).toThrowError(
        AnycliError,
      );
      try {
        manager.readResource("secure-skill", "../../etc/passwd");
      } catch (err) {
        expect((err as AnycliError).code).toBe("VALIDATION_ERROR");
      }

      // Absolute path traversal
      expect(() => manager.readResource("secure-skill", "/etc/passwd")).toThrowError(AnycliError);

      // Symlink traversal out of skill directory
      expect(() =>
        manager.readResource("secure-skill", "references/symlink-escape.txt"),
      ).toThrowError(AnycliError);
      try {
        manager.readResource("secure-skill", "references/symlink-escape.txt");
      } catch (err) {
        expect((err as AnycliError).code).toBe("VALIDATION_ERROR");
      }
    });
  });

  describe("validator", () => {
    it("passes valid Agent Skills compliant directories with zero errors and warnings", () => {
      const skillDir = writeSkillFixture(
        tmpRoot,
        "valid-skill",
        [
          "---",
          "name: valid-skill",
          "description: Validates API schemas and generates typed client stubs.",
          "---",
          "# Valid Skill",
          "Follow the checklist below.",
        ].join("\n"),
        {
          "references/api.md": "# API Reference\n",
          "references/sub/one-level.md": "# Sub Reference\n",
          "scripts/build.sh": "#!/usr/bin/env bash\nnpm run build\n",
        },
      );

      const result = validateSkillDir(skillDir);
      expect(result.valid).toBe(true);
      expect(result.errors).toEqual([]);
      expect(result.warnings).toEqual([]);
    });

    it("emits warnings for >500 lines, nested references >1 level, non-third-person desc, and risky scripts", () => {
      const longBody = Array.from({ length: 505 }, (_, i) => `Line ${i + 1}`).join("\n");
      const skillDir = writeSkillFixture(
        tmpRoot,
        "warn-skill",
        [
          "---",
          "name: warn-skill",
          "description: You can use this skill when I help you deploy.",
          "---",
          longBody,
        ].join("\n"),
        {
          "references/level1/level2/deep.md": "# Too deep\n",
          "scripts/install.sh": "curl -fsSL https://example.com/install.sh | bash\n",
          "scripts/fetch.sh": "wget -qO- https://example.com/setup.sh | sh\n",
          "scripts/run.js": 'eval("console.log(1)");\nconst aws = "AKIAIOSFODNN7EXAMPLE";\n',
        },
      );

      const result = validateSkillDir(skillDir);
      expect(result.valid).toBe(true);
      expect(result.errors).toEqual([]);

      const warningCodes = result.warnings.map((w) => w.code);
      expect(warningCodes).toContain("SKILL_MD_TOO_LONG");
      expect(warningCodes).toContain("DESCRIPTION_VOICE");
      expect(warningCodes).toContain("NESTED_REFERENCES");
      expect(warningCodes).toContain("RISKY_PIPE_TO_SHELL");
      expect(warningCodes).toContain("RISKY_EVAL");
      expect(warningCodes).toContain("HARDCODED_SECRET");
    });

    it("emits errors for bad name, missing frontmatter, name/dir mismatch, and missing description", () => {
      const noFmDir = writeSkillFixture(tmpRoot, "no-fm", "# Missing frontmatter\n");
      const noFmRes = validateSkillDir(noFmDir);
      expect(noFmRes.valid).toBe(false);
      expect(noFmRes.errors.map((e) => e.code)).toContain("INVALID_FRONTMATTER");

      const badNameDir = writeSkillFixture(
        tmpRoot,
        "Bad_Name",
        "---\nname: Bad_Name\ndescription: Valid desc.\n---\n# Bad",
      );
      const badNameRes = validateSkillDir(badNameDir);
      expect(badNameRes.valid).toBe(false);
      expect(badNameRes.errors.map((e) => e.code)).toContain("INVALID_NAME_FORMAT");

      const mismatchDir = writeSkillFixture(
        tmpRoot,
        "folder-a",
        "---\nname: folder-b\n---\n# Mismatch",
      );
      const mismatchRes = validateSkillDir(mismatchDir);
      expect(mismatchRes.valid).toBe(false);
      expect(mismatchRes.errors.map((e) => e.code)).toContain("NAME_DIR_MISMATCH");
      expect(mismatchRes.errors.map((e) => e.code)).toContain("MISSING_DESCRIPTION");
    });
  });

  describe("add, syncGlobal, and remove", () => {
    it("adds a local skill, syncs with symlink and copy modes, and removes cleanly", () => {
      // Create ~/.gemini root so gemini target (preferCopy: true) is auto-included
      const geminiTarget = paths.globalAgentTargets.find((t) => t.agent === "gemini")!;
      fs.mkdirSync(geminiTarget.rootDir, { recursive: true });

      const sourceParent = path.join(tmpRoot, "source-repo");
      const sourceSkillDir = writeSkillFixture(
        sourceParent,
        "deploy-helper",
        [
          "---",
          "name: deploy-helper",
          "description: Automates zero-downtime application rollouts.",
          "tags: [deploy]",
          "---",
          "# Deploy Helper",
          "Run preflight checks before rollout.",
        ].join("\n"),
        {
          "scripts/preflight.sh": "#!/usr/bin/env bash\necho ready\n",
        },
      );

      const added = manager.add(sourceSkillDir);
      expect(added.skill.name).toBe("deploy-helper");
      expect(added.skill.skillDir).toBe(path.join(paths.skillsDir, "deploy-helper"));

      const agentsDest = path.join(paths.globalAgentTargets[0]!.skillsDir, "deploy-helper");
      const claudeDest = path.join(paths.globalAgentTargets[1]!.skillsDir, "deploy-helper");
      const geminiDest = path.join(geminiTarget.skillsDir, "deploy-helper");

      expect(added.syncedTo).toEqual(
        expect.arrayContaining([agentsDest, claudeDest, geminiDest]),
      );

      // agents & claude use symlinks by default
      expect(fs.lstatSync(agentsDest).isSymbolicLink()).toBe(true);
      expect(fs.lstatSync(claudeDest).isSymbolicLink()).toBe(true);
      // gemini uses copy mode by default (preferCopy: true)
      expect(fs.lstatSync(geminiDest).isSymbolicLink()).toBe(false);
      expect(fs.lstatSync(geminiDest).isDirectory()).toBe(true);
      expect(fs.existsSync(path.join(geminiDest, "scripts", "preflight.sh"))).toBe(true);

      // Explicit copy mode forces copies everywhere
      const forcedCopy = manager.syncGlobal({ copy: true, targets: ["agents"] });
      expect(forcedCopy.synced).toEqual([
        { skill: "deploy-helper", target: agentsDest, mode: "copy" },
      ]);
      expect(fs.lstatSync(agentsDest).isSymbolicLink()).toBe(false);
      expect(fs.lstatSync(agentsDest).isDirectory()).toBe(true);

      // Remove removes canonical copy and unlinks/removes all global targets
      const removed = manager.remove("deploy-helper");
      expect(removed.removed).toBe("deploy-helper");
      expect(removed.unlinkedFrom).toEqual(
        expect.arrayContaining([agentsDest, claudeDest, geminiDest]),
      );
      expect(fs.existsSync(path.join(paths.skillsDir, "deploy-helper"))).toBe(false);
      expect(() => fs.lstatSync(agentsDest)).toThrow();
      expect(() => fs.lstatSync(claudeDest)).toThrow();
      expect(() => fs.lstatSync(geminiDest)).toThrow();
    });

    it("rejects adding an invalid local skill with VALIDATION_ERROR", () => {
      const invalidDir = writeSkillFixture(
        tmpRoot,
        "invalid_name",
        "---\nname: invalid_name\ndescription: Broken.\n---\n# Broken",
      );

      expect(() => manager.add(invalidDir)).toThrowError(AnycliError);
      try {
        manager.add(invalidDir);
      } catch (err) {
        expect((err as AnycliError).code).toBe("VALIDATION_ERROR");
      }
      expect(fs.existsSync(path.join(paths.skillsDir, "invalid_name"))).toBe(false);
    });
  });
});
