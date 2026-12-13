import crypto from "node:crypto";
import fs from "node:fs";
import path from "node:path";
import zlib from "node:zlib";
import { AnycliError } from "../core/errors.js";
import {
  DEFAULT_SCRYPT_PARAMS,
  deriveKeyScrypt,
  encryptAesGcm,
  writeFileAtomicSecure,
} from "../crypto/cipher.js";
import type {
  BundlePayload,
  BundleScope,
  BundleSkillEntry,
  BundleSkillFile,
  EncryptedBundleEnvelope,
  ExportOptions,
  ExportResult,
} from "../types/bundle.js";
import type { McpServerConfig, StoredOAuthCredential } from "../types/mcp.js";

export const BUNDLE_AAD = Buffer.from("anycli-bundle-v1", "utf8");

export interface BundleSources {
  listServers(): McpServerConfig[];
  listCredentials(): StoredOAuthCredential[];
  listSkillDirs(): Array<{ name: string; dir: string }>;
}

function isInsideRoot(rootRealPath: string, targetRealPath: string): boolean {
  const rel = path.relative(rootRealPath, targetRealPath);
  return rel !== ".." && !rel.startsWith(`..${path.sep}`) && !path.isAbsolute(rel);
}

function collectSkillFiles(skillName: string, skillDir: string): BundleSkillFile[] {
  if (!fs.existsSync(skillDir)) {
    throw new AnycliError("BUNDLE_ERROR", `Skill directory does not exist for "${skillName}": ${skillDir}`);
  }

  let rootRealPath: string;
  try {
    rootRealPath = fs.realpathSync(skillDir);
    const rootStat = fs.statSync(rootRealPath);
    if (!rootStat.isDirectory()) {
      throw new AnycliError("BUNDLE_ERROR", `Skill path is not a directory for "${skillName}": ${skillDir}`);
    }
  } catch (err) {
    if (err instanceof AnycliError) {
      throw err;
    }
    throw new AnycliError("BUNDLE_ERROR", `Failed to inspect skill directory "${skillDir}": ${(err as Error).message}`, {
      cause: err,
    });
  }

  const files: BundleSkillFile[] = [];
  const visitedDirs = new Set<string>([rootRealPath]);

  const walk = (currentDir: string): void => {
    const entries = fs.readdirSync(currentDir, { withFileTypes: true });
    entries.sort((a, b) => a.name.localeCompare(b.name));

    for (const entry of entries) {
      const fullPath = path.join(currentDir, entry.name);
      const lstat = fs.lstatSync(fullPath);

      if (lstat.isSymbolicLink()) {
        let targetRealPath: string;
        try {
          targetRealPath = fs.realpathSync(fullPath);
        } catch (err) {
          throw new AnycliError(
            "BUNDLE_ERROR",
            `Broken symlink in skill "${skillName}": ${fullPath}`,
            { cause: err },
          );
        }

        if (!isInsideRoot(rootRealPath, targetRealPath)) {
          throw new AnycliError(
            "BUNDLE_ERROR",
            `Symlink in skill "${skillName}" escapes skill root: ${fullPath}`,
          );
        }

        const targetStat = fs.statSync(targetRealPath);
        if (targetStat.isDirectory()) {
          if (!visitedDirs.has(targetRealPath)) {
            visitedDirs.add(targetRealPath);
            walk(fullPath);
          }
          continue;
        }
        if (targetStat.isFile()) {
          const content = fs.readFileSync(targetRealPath);
          const relativePath = path.relative(skillDir, fullPath).split(path.sep).join("/");
          files.push({
            relativePath,
            contentBase64: content.toString("base64"),
            mode: targetStat.mode & 0o777,
          });
        }
        continue;
      }

      if (lstat.isDirectory()) {
        const dirRealPath = fs.realpathSync(fullPath);
        if (!visitedDirs.has(dirRealPath)) {
          visitedDirs.add(dirRealPath);
          walk(fullPath);
        }
        continue;
      }

      if (lstat.isFile()) {
        const content = fs.readFileSync(fullPath);
        const relativePath = path.relative(skillDir, fullPath).split(path.sep).join("/");
        files.push({
          relativePath,
          contentBase64: content.toString("base64"),
          mode: lstat.mode & 0o777,
        });
      }
    }
  };

  walk(skillDir);
  files.sort((a, b) => a.relativePath.localeCompare(b.relativePath));
  return files;
}

export async function exportBundle(sources: BundleSources, options: ExportOptions): Promise<ExportResult> {
  if (!options.password) {
    throw new AnycliError("VALIDATION_ERROR", "Encryption password cannot be empty");
  }

  const only: BundleScope = options.only ?? "all";
  const includeCredentials = options.includeCredentials ?? true;

  const servers = only === "skills" ? [] : sources.listServers();
  const credentials = only === "skills" || !includeCredentials ? [] : sources.listCredentials();

  const skills: BundleSkillEntry[] =
    only === "mcps"
      ? []
      : sources.listSkillDirs().map(({ name, dir }) => ({
          name,
          files: collectSkillFiles(name, dir),
        }));

  const payload: BundlePayload = {
    version: 1,
    exportedAt: new Date().toISOString(),
    anycliVersion: options.anycliVersion ?? "0.1.0",
    servers,
    credentials,
    skills,
  };

  const jsonBytes = Buffer.from(JSON.stringify(payload), "utf8");
  const compressed = zlib.gzipSync(jsonBytes);

  const salt = crypto.randomBytes(16);
  const kdfParams = { ...DEFAULT_SCRYPT_PARAMS };
  const key = await deriveKeyScrypt(options.password, salt, kdfParams);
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

  const serializedEnvelope = `${JSON.stringify(envelope, null, 2)}\n`;
  writeFileAtomicSecure(options.outPath, serializedEnvelope, 0o600);

  return {
    outPath: path.resolve(options.outPath),
    bytesWritten: Buffer.byteLength(serializedEnvelope, "utf8"),
    serversCount: servers.length,
    credentialsCount: credentials.length,
    skillsCount: skills.length,
    only,
  };
}
