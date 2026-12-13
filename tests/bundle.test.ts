import crypto from "node:crypto";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import zlib from "node:zlib";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import {
  BUNDLE_AAD,
  exportBundle,
  importBundle,
  resolvePassword,
  type BundleSources,
  type BundleTargets,
} from "../src/bundle/index.js";
import { AnycliError } from "../src/core/errors.js";
import { DEFAULT_SCRYPT_PARAMS, deriveKeyScrypt, encryptAesGcm } from "../src/crypto/index.js";
import type {
  BundlePayload,
  BundleSkillFile,
  EncryptedBundleEnvelope,
} from "../src/types/bundle.js";
import type { McpServerConfig, StoredOAuthCredential } from "../src/types/mcp.js";

function makeTempDir(prefix = "anycli-bundle-test-"): string {
  return fs.mkdtempSync(path.join(os.tmpdir(), prefix));
}

function sampleServer(name: string, extraTag = "v1"): McpServerConfig {
  return {
    name,
    transport: "http",
    enabled: true,
    description: `${name} server (${extraTag})`,
    tags: [extraTag],
    url: `https://mcp.example.com/${name}`,
    auth: { type: "oauth", scopes: ["read", "write"] },
    createdAt: "2026-01-01T00:00:00.000Z",
    updatedAt: "2026-01-01T00:00:00.000Z",
  };
}

function sampleCredential(serverName: string, token = "access-tok"): StoredOAuthCredential {
  return {
    serverName,
    serverUrl: `https://mcp.example.com/${serverName}`,
    accessToken: token,
    refreshToken: "refresh-tok",
    tokenType: "Bearer",
    expiresAt: "2027-01-01T00:00:00.000Z",
    updatedAt: "2026-01-01T00:00:00.000Z",
  };
}

async function writeRawBundle(
  outPath: string,
  payload: unknown,
  password: string,
): Promise<void> {
  const compressed = zlib.gzipSync(Buffer.from(JSON.stringify(payload), "utf8"));
  const salt = crypto.randomBytes(16);
  const kdfParams = { ...DEFAULT_SCRYPT_PARAMS, N: 1024 };
  const key = await deriveKeyScrypt(password, salt, kdfParams);
  const encrypted = encryptAesGcm(compressed, key, BUNDLE_AAD);
  const envelope: EncryptedBundleEnvelope = {
    format: "anycli-bundle",
    version: 1,
    createdAt: new Date().toISOString(),
    kdf: "scrypt",
    kdfParams,
    cipher: "aes-256-gcm",
    salt: salt.toString("base64"),
    iv: encrypted.iv,
    authTag: encrypted.authTag,
    ciphertext: encrypted.ciphertext,
  };
  fs.writeFileSync(outPath, JSON.stringify(envelope), "utf8");
}

function createInMemoryTargets(initial?: {
  servers?: McpServerConfig[];
  credentials?: StoredOAuthCredential[];
  skills?: Record<string, BundleSkillFile[]>;
}): {
  targets: BundleTargets;
  servers: Map<string, McpServerConfig>;
  credentials: Map<string, StoredOAuthCredential>;
  skills: Map<string, BundleSkillFile[]>;
  syncSpy: ReturnType<typeof vi.fn>;
} {
  const servers = new Map<string, McpServerConfig>(
    (initial?.servers ?? []).map((s) => [s.name, s]),
  );
  const credentials = new Map<string, StoredOAuthCredential>(
    (initial?.credentials ?? []).map((c) => [c.serverName, c]),
  );
  const skills = new Map<string, BundleSkillFile[]>(
    Object.entries(initial?.skills ?? {}),
  );
  const syncSpy = vi.fn();

  const targets: BundleTargets = {
    getExistingServerNames: () => new Set(servers.keys()),
    saveServer: (server) => {
      servers.set(server.name, server);
    },
    getExistingCredentialServerNames: () => new Set(credentials.keys()),
    saveCredential: (cred) => {
      credentials.set(cred.serverName, cred);
    },
    getExistingSkillNames: () => new Set(skills.keys()),
    installSkillFiles: (name, files, _overwrite) => {
      skills.set(name, files);
    },
    syncGlobalSkills: syncSpy,
  };

  return { targets, servers, credentials, skills, syncSpy };
}

describe("bundle/password", () => {
  let tmpDir: string;
  const envVarName = "ANYCLI_TEST_BUNDLE_PW";

  beforeEach(() => {
    tmpDir = makeTempDir();
    delete process.env[envVarName];
  });

  afterEach(() => {
    delete process.env[envVarName];
    fs.rmSync(tmpDir, { recursive: true, force: true });
  });

  it("resolves password in priority order: explicit > env > file", async () => {
    const pwFile = path.join(tmpDir, "pw.txt");
    fs.writeFileSync(pwFile, "from-file\r\n", "utf8");
    process.env[envVarName] = "from-env";

    expect(
      await resolvePassword({ password: "explicit", passwordEnv: envVarName, passwordFile: pwFile }, "export"),
    ).toBe("explicit");

    expect(
      await resolvePassword({ passwordEnv: envVarName, passwordFile: pwFile }, "export"),
    ).toBe("from-env");

    expect(await resolvePassword({ passwordFile: pwFile }, "import")).toBe("from-file");
  });

  it("throws validation error in non-interactive mode when no password source is provided", async () => {
    await expect(resolvePassword({}, "export")).rejects.toMatchObject({
      code: "VALIDATION_ERROR",
      message: "Encryption password is required in non-interactive mode",
      hint: "Pass --password-env <VAR> or --password-file <PATH>",
    });

    await expect(resolvePassword({ password: "" }, "export")).rejects.toThrowError(AnycliError);
    await expect(resolvePassword({ passwordEnv: envVarName }, "export")).rejects.toThrowError(AnycliError);

    const emptyFile = path.join(tmpDir, "empty.txt");
    fs.writeFileSync(emptyFile, "\n", "utf8");
    await expect(resolvePassword({ passwordFile: emptyFile }, "import")).rejects.toThrowError(AnycliError);
  });
});

describe("bundle/exporter & bundle/importer", () => {
  let tmpDir: string;

  beforeEach(() => {
    tmpDir = makeTempDir();
  });

  afterEach(() => {
    fs.rmSync(tmpDir, { recursive: true, force: true });
  });

  it("exports and imports servers, credentials, and nested skill files with POSIX paths & modes", async () => {
    const skillDir = path.join(tmpDir, "skills", "my-skill");
    const scriptsDir = path.join(skillDir, "scripts");
    fs.mkdirSync(scriptsDir, { recursive: true });
    fs.writeFileSync(path.join(skillDir, "SKILL.md"), "# My Skill\n", { mode: 0o644 });
    fs.writeFileSync(path.join(scriptsDir, "run.sh"), "#!/bin/sh\necho ok\n", { mode: 0o755 });

    const outPath = path.join(tmpDir, "out", "backup.anycli");
    const sources: BundleSources = {
      listServers: () => [sampleServer("github")],
      listCredentials: () => [sampleCredential("github", "super-secret-token")],
      listSkillDirs: () => [{ name: "my-skill", dir: skillDir }],
    };

    const exportRes = await exportBundle(sources, {
      outPath,
      password: "strong-password",
      anycliVersion: "0.1.0",
    });

    expect(exportRes.serversCount).toBe(1);
    expect(exportRes.credentialsCount).toBe(1);
    expect(exportRes.skillsCount).toBe(1);
    expect(exportRes.only).toBe("all");
    expect(exportRes.bytesWritten).toBeGreaterThan(0);
    expect(fs.statSync(outPath).mode & 0o777).toBe(0o600);

    const rawFile = fs.readFileSync(outPath, "utf8");
    expect(rawFile).not.toContain("super-secret-token");
    expect(rawFile).not.toContain("My Skill");

    const store = createInMemoryTargets();
    const report = await importBundle(store.targets, {
      bundlePath: outPath,
      password: "strong-password",
      syncGlobalSkills: true,
    });

    expect(report.dryRun).toBe(false);
    expect(report.servers.imported).toEqual(["github"]);
    expect(report.credentials.imported).toEqual(["github"]);
    expect(report.skills.imported).toEqual(["my-skill"]);
    expect(report.warnings).toEqual([]);
    expect(store.syncSpy).toHaveBeenCalledTimes(1);

    expect(store.servers.get("github")?.url).toBe("https://mcp.example.com/github");
    expect(store.credentials.get("github")?.accessToken).toBe("super-secret-token");

    const installedFiles = store.skills.get("my-skill");
    expect(installedFiles).toHaveLength(2);
    const mdFile = installedFiles?.find((f) => f.relativePath === "SKILL.md");
    const shFile = installedFiles?.find((f) => f.relativePath === "scripts/run.sh");
    expect(Buffer.from(mdFile!.contentBase64, "base64").toString("utf8")).toBe("# My Skill\n");
    expect((shFile?.mode ?? 0) & 0o111).toBe(0o111);
  });

  it("supports includeCredentials=false and scope filtering on export and import", async () => {
    const skillDir = path.join(tmpDir, "skill-alpha");
    fs.mkdirSync(skillDir, { recursive: true });
    fs.writeFileSync(path.join(skillDir, "SKILL.md"), "alpha", "utf8");

    const sources: BundleSources = {
      listServers: () => [sampleServer("github")],
      listCredentials: () => [sampleCredential("github")],
      listSkillDirs: () => [{ name: "alpha", dir: skillDir }],
    };

    const noCredPath = path.join(tmpDir, "no-creds.anycli");
    const resNoCred = await exportBundle(sources, {
      outPath: noCredPath,
      password: "pw",
      includeCredentials: false,
    });
    expect(resNoCred.credentialsCount).toBe(0);
    expect(resNoCred.serversCount).toBe(1);
    expect(resNoCred.skillsCount).toBe(1);

    const mcpsOnlyStore = createInMemoryTargets();
    const mcpsReport = await importBundle(mcpsOnlyStore.targets, {
      bundlePath: noCredPath,
      password: "pw",
      only: "mcps",
      syncGlobalSkills: true,
    });
    expect(mcpsReport.servers.imported).toEqual(["github"]);
    expect(mcpsReport.credentials.imported).toEqual([]);
    expect(mcpsReport.skills.imported).toEqual([]);
    expect(mcpsOnlyStore.syncSpy).not.toHaveBeenCalled();

    const skillsOnlyExport = path.join(tmpDir, "skills-only.anycli");
    const resSkills = await exportBundle(sources, {
      outPath: skillsOnlyExport,
      password: "pw",
      only: "skills",
    });
    expect(resSkills.serversCount).toBe(0);
    expect(resSkills.credentialsCount).toBe(0);
    expect(resSkills.skillsCount).toBe(1);
  });

  it("rejects symlinks whose realpath escapes the skill root during export", async () => {
    const outsideFile = path.join(tmpDir, "secret.txt");
    fs.writeFileSync(outsideFile, "outside-secret", "utf8");

    const skillDir = path.join(tmpDir, "bad-skill");
    fs.mkdirSync(skillDir, { recursive: true });
    fs.writeFileSync(path.join(skillDir, "SKILL.md"), "ok", "utf8");
    fs.symlinkSync(outsideFile, path.join(skillDir, "leak.txt"));

    const sources: BundleSources = {
      listServers: () => [],
      listCredentials: () => [],
      listSkillDirs: () => [{ name: "bad-skill", dir: skillDir }],
    };

    await expect(
      exportBundle(sources, { outPath: path.join(tmpDir, "bad.anycli"), password: "pw" }),
    ).rejects.toMatchObject({ code: "BUNDLE_ERROR" });
  });

  it("allows internal symlinks that remain inside the skill root", async () => {
    const skillDir = path.join(tmpDir, "good-skill");
    fs.mkdirSync(path.join(skillDir, "docs"), { recursive: true });
    const targetFile = path.join(skillDir, "docs", "guide.md");
    fs.writeFileSync(targetFile, "guide content", "utf8");
    fs.symlinkSync(targetFile, path.join(skillDir, "GUIDE.md"));

    const bundlePath = path.join(tmpDir, "good.anycli");
    await exportBundle(
      {
        listServers: () => [],
        listCredentials: () => [],
        listSkillDirs: () => [{ name: "good-skill", dir: skillDir }],
      },
      { outPath: bundlePath, password: "pw" },
    );

    const store = createInMemoryTargets();
    await importBundle(store.targets, { bundlePath, password: "pw" });
    const files = store.skills.get("good-skill") ?? [];
    expect(files.map((f) => f.relativePath)).toEqual(["docs/guide.md", "GUIDE.md"]);
  });

  it("handles merge, skip, overwrite strategies and dryRun accurately", async () => {
    const skillNewDir = path.join(tmpDir, "skills", "new-skill");
    const skillExistingDir = path.join(tmpDir, "skills", "existing-skill");
    fs.mkdirSync(skillNewDir, { recursive: true });
    fs.mkdirSync(skillExistingDir, { recursive: true });
    fs.writeFileSync(path.join(skillNewDir, "SKILL.md"), "new skill", "utf8");
    fs.writeFileSync(path.join(skillExistingDir, "SKILL.md"), "updated existing skill", "utf8");

    const bundlePath = path.join(tmpDir, "bundle.anycli");
    await exportBundle(
      {
        listServers: () => [sampleServer("existing-srv", "new"), sampleServer("new-srv")],
        listCredentials: () => [
          sampleCredential("existing-srv", "new-tok"),
          sampleCredential("new-srv", "tok-2"),
        ],
        listSkillDirs: () => [
          { name: "existing-skill", dir: skillExistingDir },
          { name: "new-skill", dir: skillNewDir },
        ],
      },
      { outPath: bundlePath, password: "pw" },
    );

    const initial = {
      servers: [sampleServer("existing-srv", "old")],
      credentials: [sampleCredential("existing-srv", "old-tok")],
      skills: {
        "existing-skill": [
          {
            relativePath: "SKILL.md",
            contentBase64: Buffer.from("original", "utf8").toString("base64"),
            mode: 0o644,
          },
        ],
      },
    };

    // dryRun=true should not mutate targets
    const dryStore = createInMemoryTargets(initial);
    const dryReport = await importBundle(dryStore.targets, {
      bundlePath,
      password: "pw",
      strategy: "overwrite",
      dryRun: true,
      syncGlobalSkills: true,
    });
    expect(dryReport.dryRun).toBe(true);
    expect(dryReport.servers.imported).toEqual(["new-srv"]);
    expect(dryReport.servers.overwritten).toEqual(["existing-srv"]);
    expect(dryStore.servers.size).toBe(1);
    expect(dryStore.servers.get("existing-srv")?.description).toContain("(old)");
    expect(dryStore.syncSpy).not.toHaveBeenCalled();

    // strategy="merge": adds new, preserves existing with warnings
    const mergeStore = createInMemoryTargets(initial);
    const mergeReport = await importBundle(mergeStore.targets, {
      bundlePath,
      password: "pw",
      strategy: "merge",
    });
    expect(mergeReport.servers).toEqual({
      imported: ["new-srv"],
      overwritten: [],
      skipped: ["existing-srv"],
    });
    expect(mergeReport.credentials).toEqual({
      imported: ["new-srv"],
      overwritten: [],
      skipped: ["existing-srv"],
    });
    expect(mergeReport.skills).toEqual({
      imported: ["new-skill"],
      overwritten: [],
      skipped: ["existing-skill"],
    });
    expect(mergeReport.warnings.length).toBe(3);
    expect(mergeStore.servers.get("existing-srv")?.description).toContain("(old)");
    expect(mergeStore.servers.has("new-srv")).toBe(true);

    // strategy="skip": adds new, skips existing
    const skipStore = createInMemoryTargets(initial);
    const skipReport = await importBundle(skipStore.targets, {
      bundlePath,
      password: "pw",
      strategy: "skip",
    });
    expect(skipReport.servers.skipped).toEqual(["existing-srv"]);
    expect(skipReport.servers.imported).toEqual(["new-srv"]);
    expect(skipStore.credentials.get("existing-srv")?.accessToken).toBe("old-tok");

    // strategy="overwrite": replaces existing and adds new
    const overwriteStore = createInMemoryTargets(initial);
    const overwriteReport = await importBundle(overwriteStore.targets, {
      bundlePath,
      password: "pw",
      strategy: "overwrite",
    });
    expect(overwriteReport.servers.overwritten).toEqual(["existing-srv"]);
    expect(overwriteReport.servers.imported).toEqual(["new-srv"]);
    expect(overwriteReport.warnings).toEqual([]);
    expect(overwriteStore.servers.get("existing-srv")?.description).toContain("(new)");
    expect(overwriteStore.credentials.get("existing-srv")?.accessToken).toBe("new-tok");
  });

  it("rejects wrong passwords, missing files, invalid skill names, and path traversal payloads", async () => {
    const missingStore = createInMemoryTargets();
    await expect(
      importBundle(missingStore.targets, {
        bundlePath: path.join(tmpDir, "missing.anycli"),
        password: "pw",
      }),
    ).rejects.toMatchObject({ code: "NOT_FOUND" });

    const validPath = path.join(tmpDir, "valid.anycli");
    await exportBundle(
      { listServers: () => [sampleServer("s1")], listCredentials: () => [], listSkillDirs: () => [] },
      { outPath: validPath, password: "right-password" },
    );

    await expect(
      importBundle(missingStore.targets, { bundlePath: validPath, password: "wrong-password" }),
    ).rejects.toMatchObject({ code: "BUNDLE_ERROR" });

    // Path traversal test cases
    const badPaths = [
      "../../etc/passwd",
      "/etc/passwd",
      "..\\..\\windows\\win.ini",
      "subdir/../../escape.txt",
      "bad\0file.txt",
      "C:\\evil.txt",
      "./SKILL.md",
    ];

    for (const [idx, badPath] of badPaths.entries()) {
      const bundlePath = path.join(tmpDir, `traversal-${idx}.anycli`);
      const payload: BundlePayload = {
        version: 1,
        exportedAt: new Date().toISOString(),
        anycliVersion: "0.1.0",
        servers: [sampleServer("should-not-save")],
        credentials: [],
        skills: [
          {
            name: "valid-skill",
            files: [{ relativePath: badPath, contentBase64: "", mode: 0o644 }],
          },
        ],
      };
      await writeRawBundle(bundlePath, payload, "pw");
      const store = createInMemoryTargets();
      await expect(importBundle(store.targets, { bundlePath, password: "pw" })).rejects.toMatchObject({
        code: "BUNDLE_ERROR",
      });
      // Must fail before mutating servers
      expect(store.servers.size).toBe(0);
    }

    // Invalid skill name test
    const badNameBundle = path.join(tmpDir, "bad-name.anycli");
    const badNamePayload: BundlePayload = {
      version: 1,
      exportedAt: new Date().toISOString(),
      anycliVersion: "0.1.0",
      servers: [],
      credentials: [],
      skills: [
        {
          name: "../Evil_Skill",
          files: [{ relativePath: "SKILL.md", contentBase64: "", mode: 0o644 }],
        },
      ],
    };
    await writeRawBundle(badNameBundle, badNamePayload, "pw");
    await expect(
      importBundle(missingStore.targets, { bundlePath: badNameBundle, password: "pw" }),
    ).rejects.toMatchObject({ code: "BUNDLE_ERROR" });
  });
});
