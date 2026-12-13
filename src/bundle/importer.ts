import fs from "node:fs";
import path from "node:path";
import zlib from "node:zlib";
import { z } from "zod";
import { AnycliError } from "../core/errors.js";
import { decryptAesGcm, deriveKeyScrypt } from "../crypto/cipher.js";
import type {
  BundlePayload,
  BundleScope,
  BundleSkillFile,
  ImportOptions,
  ImportReport,
  ImportStrategy,
} from "../types/bundle.js";
import type { McpServerConfig, StoredOAuthCredential } from "../types/mcp.js";
import { BUNDLE_AAD } from "./exporter.js";

const SKILL_NAME_REGEX = /^[a-z0-9]+(-[a-z0-9]+)*$/;

const EncryptedBundleEnvelopeSchema = z.object({
  format: z.literal("anycli-bundle"),
  version: z.literal(1),
  createdAt: z.string(),
  kdf: z.literal("scrypt"),
  kdfParams: z.object({
    N: z.number().int().positive(),
    r: z.number().int().positive(),
    p: z.number().int().positive(),
    keyLen: z.literal(32),
  }),
  cipher: z.literal("aes-256-gcm"),
  salt: z.string().min(1),
  iv: z.string().min(1),
  authTag: z.string().min(1),
  ciphertext: z.string().min(1),
});

const McpAuthConfigSchema = z.discriminatedUnion("type", [
  z.object({ type: z.literal("none") }),
  z.object({
    type: z.literal("bearer"),
    token: z.string().optional(),
    tokenEnv: z.string().optional(),
  }),
  z.object({
    type: z.literal("oauth"),
    clientId: z.string().optional(),
    clientSecret: z.string().optional(),
    scopes: z.array(z.string()).optional(),
    callbackPort: z.number().int().positive().optional(),
  }),
]);

const McpServerConfigSchema: z.ZodType<McpServerConfig> = z.object({
  name: z.string().min(1),
  transport: z.enum(["stdio", "http", "sse"]),
  enabled: z.boolean(),
  description: z.string().optional(),
  tags: z.array(z.string()).optional(),
  command: z.string().optional(),
  args: z.array(z.string()).optional(),
  env: z.record(z.string()).optional(),
  cwd: z.string().optional(),
  url: z.string().optional(),
  headers: z.record(z.string()).optional(),
  headerEnv: z.record(z.string()).optional(),
  auth: McpAuthConfigSchema,
  timeoutMs: z.number().int().positive().optional(),
  createdAt: z.string(),
  updatedAt: z.string(),
});

const StoredOAuthCredentialSchema: z.ZodType<StoredOAuthCredential> = z.object({
  serverName: z.string().min(1),
  serverUrl: z.string().min(1),
  accessToken: z.string(),
  refreshToken: z.string().optional(),
  tokenType: z.string().optional(),
  expiresAt: z.string().optional(),
  scope: z.string().optional(),
  clientId: z.string().optional(),
  clientSecret: z.string().optional(),
  codeVerifier: z.string().optional(),
  updatedAt: z.string(),
});

const BundleSkillFileSchema: z.ZodType<BundleSkillFile> = z.object({
  relativePath: z.string().min(1),
  contentBase64: z.string(),
  mode: z.number().int().min(0).max(0o7777),
});

const BundlePayloadSchema: z.ZodType<BundlePayload> = z.object({
  version: z.literal(1),
  exportedAt: z.string(),
  anycliVersion: z.string(),
  servers: z.array(McpServerConfigSchema),
  credentials: z.array(StoredOAuthCredentialSchema),
  skills: z.array(
    z.object({
      name: z.string().min(1),
      files: z.array(BundleSkillFileSchema),
    }),
  ),
});

export interface BundleTargets {
  getExistingServerNames(): Set<string>;
  saveServer(server: McpServerConfig): void;
  getExistingCredentialServerNames(): Set<string>;
  saveCredential(cred: StoredOAuthCredential): void;
  getExistingSkillNames(): Set<string>;
  installSkillFiles(name: string, files: BundleSkillFile[], overwrite: boolean): void;
  syncGlobalSkills?(): Promise<void> | void;
}

function sanitizeBundleRelativePath(rawPath: string, skillName: string): string {
  if (rawPath.includes("\0")) {
    throw new AnycliError("BUNDLE_ERROR", `Null byte in skill file path for "${skillName}"`);
  }

  const normalized = rawPath.replace(/\\/g, "/");

  if (
    normalized.length === 0 ||
    path.isAbsolute(rawPath) ||
    path.posix.isAbsolute(normalized) ||
    path.win32.isAbsolute(rawPath) ||
    /^[a-zA-Z]:/.test(normalized)
  ) {
    throw new AnycliError(
      "BUNDLE_ERROR",
      `Absolute path not allowed in skill "${skillName}": ${rawPath}`,
    );
  }

  const segments = normalized.split("/");
  if (segments.some((seg) => seg === "" || seg === "." || seg === "..")) {
    throw new AnycliError(
      "BUNDLE_ERROR",
      `Path traversal or invalid segment detected in skill "${skillName}": ${rawPath}`,
    );
  }

  const posixNormalized = path.posix.normalize(normalized);
  if (posixNormalized.startsWith("..") || posixNormalized.startsWith("/")) {
    throw new AnycliError(
      "BUNDLE_ERROR",
      `Unsafe relative path in skill "${skillName}": ${rawPath}`,
    );
  }

  return posixNormalized;
}

function applyWithStrategy(
  name: string,
  existingSet: Set<string>,
  strategy: ImportStrategy,
  dryRun: boolean,
  bucket: { imported: string[]; overwritten: string[]; skipped: string[] },
  warnings: string[],
  kindLabel: string,
  onApply: (overwrite: boolean) => void,
): void {
  const exists = existingSet.has(name);
  if (!exists) {
    if (!dryRun) {
      onApply(false);
    }
    existingSet.add(name);
    bucket.imported.push(name);
    return;
  }

  if (strategy === "overwrite") {
    if (!dryRun) {
      onApply(true);
    }
    bucket.overwritten.push(name);
    return;
  }

  // Both "merge" (keep existing + add missing) and "skip" preserve existing entries.
  bucket.skipped.push(name);
  warnings.push(`Skipped existing ${kindLabel} "${name}" (strategy: ${strategy})`);
}

/**
 * Imports servers, credentials, and skills from an encrypted `.anycli` bundle.
 *
 * Strategy semantics:
 * - `merge` (default): adds missing items and preserves existing ones without failing.
 * - `skip`: adds missing items and skips existing ones.
 * - `overwrite`: adds missing items and replaces existing ones.
 */
export async function importBundle(
  targets: BundleTargets,
  options: ImportOptions,
): Promise<ImportReport> {
  if (!options.password) {
    throw new AnycliError("VALIDATION_ERROR", "Decryption password cannot be empty");
  }

  if (!fs.existsSync(options.bundlePath)) {
    throw new AnycliError("NOT_FOUND", `Bundle file not found: ${options.bundlePath}`);
  }

  let rawText: string;
  try {
    rawText = fs.readFileSync(options.bundlePath, "utf8");
  } catch (err) {
    throw new AnycliError(
      "IO_ERROR",
      `Failed to read bundle file ${options.bundlePath}: ${(err as Error).message}`,
      { cause: err },
    );
  }

  let rawJson: unknown;
  try {
    rawJson = JSON.parse(rawText) as unknown;
  } catch (err) {
    throw new AnycliError("BUNDLE_ERROR", `Invalid JSON in bundle file ${options.bundlePath}`, {
      cause: err,
    });
  }

  const envelopeResult = EncryptedBundleEnvelopeSchema.safeParse(rawJson);
  if (!envelopeResult.success) {
    throw new AnycliError("BUNDLE_ERROR", "Invalid encrypted bundle envelope", {
      details: envelopeResult.error.flatten(),
    });
  }

  const envelope = envelopeResult.data;
  let decrypted: Buffer;
  try {
    const salt = Buffer.from(envelope.salt, "base64");
    const key = await deriveKeyScrypt(options.password, salt, envelope.kdfParams);
    decrypted = decryptAesGcm(
      {
        iv: envelope.iv,
        authTag: envelope.authTag,
        ciphertext: envelope.ciphertext,
      },
      key,
      BUNDLE_AAD,
    );
  } catch (err) {
    throw new AnycliError(
      "BUNDLE_ERROR",
      "Failed to decrypt bundle: invalid password or corrupted bundle",
      { cause: err },
    );
  }

  let payloadJson: unknown;
  try {
    const gunzipped = zlib.gunzipSync(decrypted);
    payloadJson = JSON.parse(gunzipped.toString("utf8")) as unknown;
  } catch (err) {
    throw new AnycliError("BUNDLE_ERROR", "Corrupted bundle payload after decryption", {
      cause: err,
    });
  }

  const payloadResult = BundlePayloadSchema.safeParse(payloadJson);
  if (!payloadResult.success) {
    throw new AnycliError("BUNDLE_ERROR", "Invalid bundle payload schema", {
      details: payloadResult.error.flatten(),
    });
  }

  const payload = payloadResult.data;

  // Validate all skill names and file paths before mutating any targets.
  const sanitizedSkills = payload.skills.map((skill) => {
    if (!SKILL_NAME_REGEX.test(skill.name)) {
      throw new AnycliError(
        "BUNDLE_ERROR",
        `Invalid skill name "${skill.name}": must match ${SKILL_NAME_REGEX.source}`,
      );
    }
    const sanitizedFiles = skill.files.map((file) => ({
      relativePath: sanitizeBundleRelativePath(file.relativePath, skill.name),
      contentBase64: file.contentBase64,
      mode: file.mode,
    }));
    return { name: skill.name, files: sanitizedFiles };
  });

  const only: BundleScope = options.only ?? "all";
  const strategy: ImportStrategy = options.strategy ?? "merge";
  const dryRun = options.dryRun ?? false;

  const report: ImportReport = {
    dryRun,
    only,
    strategy,
    servers: { imported: [], overwritten: [], skipped: [] },
    credentials: { imported: [], overwritten: [], skipped: [] },
    skills: { imported: [], overwritten: [], skipped: [] },
    warnings: [],
  };

  if (only === "all" || only === "mcps") {
    const existingServers = new Set(targets.getExistingServerNames());
    for (const server of payload.servers) {
      applyWithStrategy(
        server.name,
        existingServers,
        strategy,
        dryRun,
        report.servers,
        report.warnings,
        "server",
        () => targets.saveServer(server),
      );
    }

    const existingCredentials = new Set(targets.getExistingCredentialServerNames());
    for (const cred of payload.credentials) {
      applyWithStrategy(
        cred.serverName,
        existingCredentials,
        strategy,
        dryRun,
        report.credentials,
        report.warnings,
        "credential",
        () => targets.saveCredential(cred),
      );
    }
  }

  if (only === "all" || only === "skills") {
    const existingSkills = new Set(targets.getExistingSkillNames());
    for (const skill of sanitizedSkills) {
      applyWithStrategy(
        skill.name,
        existingSkills,
        strategy,
        dryRun,
        report.skills,
        report.warnings,
        "skill",
        (overwrite) => targets.installSkillFiles(skill.name, skill.files, overwrite),
      );
    }

    if (
      !dryRun &&
      options.syncGlobalSkills &&
      targets.syncGlobalSkills &&
      (report.skills.imported.length > 0 || report.skills.overwritten.length > 0)
    ) {
      await targets.syncGlobalSkills();
    }
  }

  return report;
}
