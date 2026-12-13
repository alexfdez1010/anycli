import crypto from "node:crypto";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { afterEach, beforeEach, describe, expect, it } from "vitest";
import { z } from "zod";
import { AnycliError } from "../src/core/errors.js";
import { resolvePaths, type AnycliPaths } from "../src/core/paths.js";
import {
  DEFAULT_SCRYPT_PARAMS,
  EncryptedVault,
  decryptAesGcm,
  deriveKeyScrypt,
  encryptAesGcm,
  ensureMasterKey,
  hasMasterKey,
  parseMasterKey,
  rotateMasterKey,
} from "../src/crypto/index.js";

function makeTempHome(): string {
  return fs.mkdtempSync(path.join(os.tmpdir(), "anycli-crypto-test-"));
}

describe("crypto/cipher", () => {
  it("encrypts and decrypts payloads with AES-256-GCM and optional AAD", () => {
    const key = crypto.randomBytes(32);
    const plaintext = Buffer.from("hello secret vault", "utf8");
    const aad = Buffer.from("anycli-test-aad", "utf8");

    const encrypted = encryptAesGcm(plaintext, key, aad);
    expect(Buffer.from(encrypted.iv, "base64").length).toBe(12);
    expect(Buffer.from(encrypted.authTag, "base64").length).toBe(16);

    const decrypted = decryptAesGcm(encrypted, key, aad);
    expect(decrypted.equals(plaintext)).toBe(true);

    // Without AAD also works when both omit AAD
    const encryptedNoAad = encryptAesGcm(plaintext, key);
    expect(decryptAesGcm(encryptedNoAad, key).equals(plaintext)).toBe(true);
  });

  it("handles empty buffers and uses distinct IVs per encryption", () => {
    const key = crypto.randomBytes(32);
    const p1 = encryptAesGcm(Buffer.alloc(0), key);
    const p2 = encryptAesGcm(Buffer.alloc(0), key);
    expect(p1.iv).not.toBe(p2.iv);
    expect(decryptAesGcm(p1, key).length).toBe(0);
  });

  it("rejects invalid key lengths, tampered payloads, and wrong AAD", () => {
    const key = crypto.randomBytes(32);
    const shortKey = crypto.randomBytes(16);
    const plaintext = Buffer.from("sensitive", "utf8");
    const aad = Buffer.from("aad-1", "utf8");

    expect(() => encryptAesGcm(plaintext, shortKey)).toThrowError(AnycliError);
    try {
      encryptAesGcm(plaintext, shortKey);
    } catch (err) {
      expect((err as AnycliError).code).toBe("CRYPTO_ERROR");
    }

    const payload = encryptAesGcm(plaintext, key, aad);

    expect(() => decryptAesGcm(payload, shortKey, aad)).toThrowError(AnycliError);
    expect(() => decryptAesGcm(payload, crypto.randomBytes(32), aad)).toThrowError(AnycliError);
    expect(() => decryptAesGcm(payload, key, Buffer.from("aad-wrong", "utf8"))).toThrowError(AnycliError);
    expect(() => decryptAesGcm(payload, key)).toThrowError(AnycliError);

    // Tamper ciphertext
    const ctBuf = Buffer.from(payload.ciphertext, "base64");
    ctBuf[0] = (ctBuf[0] ?? 0) ^ 0xff;
    expect(() =>
      decryptAesGcm({ ...payload, ciphertext: ctBuf.toString("base64") }, key, aad),
    ).toThrowError(AnycliError);

    // Tamper authTag
    const tagBuf = Buffer.from(payload.authTag, "base64");
    tagBuf[0] = (tagBuf[0] ?? 0) ^ 0xff;
    expect(() =>
      decryptAesGcm({ ...payload, authTag: tagBuf.toString("base64") }, key, aad),
    ).toThrowError(AnycliError);

    // Invalid IV / authTag length
    expect(() =>
      decryptAesGcm({ ...payload, iv: Buffer.alloc(8).toString("base64") }, key, aad),
    ).toThrowError(AnycliError);
    expect(() =>
      decryptAesGcm({ ...payload, authTag: Buffer.alloc(8).toString("base64") }, key, aad),
    ).toThrowError(AnycliError);
  });

  it("derives deterministic keys with scrypt", async () => {
    const salt = crypto.randomBytes(16);
    const k1 = await deriveKeyScrypt("correct-horse-battery", salt, DEFAULT_SCRYPT_PARAMS);
    const k2 = await deriveKeyScrypt("correct-horse-battery", salt);
    const k3 = await deriveKeyScrypt("different-password", salt);
    const k4 = await deriveKeyScrypt("correct-horse-battery", crypto.randomBytes(16));

    expect(k1.length).toBe(32);
    expect(k1.equals(k2)).toBe(true);
    expect(k1.equals(k3)).toBe(false);
    expect(k1.equals(k4)).toBe(false);

    await expect(deriveKeyScrypt("pw", Buffer.alloc(0))).rejects.toThrowError(AnycliError);
  });
});

describe("crypto/master-key", () => {
  let tmpDir: string;
  let paths: AnycliPaths;
  const prevEnv = process.env.ANYCLI_MASTER_KEY;

  beforeEach(() => {
    delete process.env.ANYCLI_MASTER_KEY;
    tmpDir = makeTempHome();
    paths = resolvePaths(tmpDir);
  });

  afterEach(() => {
    if (prevEnv === undefined) {
      delete process.env.ANYCLI_MASTER_KEY;
    } else {
      process.env.ANYCLI_MASTER_KEY = prevEnv;
    }
    fs.rmSync(tmpDir, { recursive: true, force: true });
  });

  it("parses valid hex and base64 master keys and rejects invalid inputs", () => {
    const raw = crypto.randomBytes(32);
    const hexParsed = parseMasterKey(`  ${raw.toString("hex").toUpperCase()} \n`);
    expect(hexParsed.equals(raw)).toBe(true);

    const b64Parsed = parseMasterKey(raw.toString("base64"));
    expect(b64Parsed.equals(raw)).toBe(true);

    expect(() => parseMasterKey("not-a-key")).toThrowError(AnycliError);
    expect(() => parseMasterKey(crypto.randomBytes(16).toString("hex"))).toThrowError(AnycliError);
    expect(() => parseMasterKey(crypto.randomBytes(16).toString("base64"))).toThrowError(AnycliError);
    expect(() => parseMasterKey("!!!!".repeat(11))).toThrowError(AnycliError);
  });

  it("creates master key with secure permissions and prefers ANYCLI_MASTER_KEY", () => {
    expect(hasMasterKey(paths)).toBe(false);
    expect(() => ensureMasterKey(paths, { createIfMissing: false })).toThrowError(AnycliError);

    const created = ensureMasterKey(paths);
    expect(created.length).toBe(32);
    expect(hasMasterKey(paths)).toBe(true);
    expect(fs.existsSync(paths.masterKeyFile)).toBe(true);

    const dirMode = fs.statSync(paths.homeDir).mode & 0o777;
    const fileMode = fs.statSync(paths.masterKeyFile).mode & 0o777;
    expect(dirMode).toBe(0o700);
    expect(fileMode).toBe(0o600);

    // Subsequent calls return the same key
    expect(ensureMasterKey(paths).equals(created)).toBe(true);

    // Env var overrides file key
    const envKey = crypto.randomBytes(32);
    process.env.ANYCLI_MASTER_KEY = envKey.toString("base64");
    expect(ensureMasterKey(paths).equals(envKey)).toBe(true);
  });

  it("rotates master key atomically and aborts cleanly if onRotate throws", () => {
    const initial = ensureMasterKey(paths);
    let capturedOld: Buffer | undefined;
    let capturedNew: Buffer | undefined;

    rotateMasterKey(paths, (oldKey, newKey) => {
      capturedOld = oldKey;
      capturedNew = newKey;
    });

    expect(capturedOld?.equals(initial)).toBe(true);
    expect(capturedNew).toBeDefined();
    expect(capturedNew?.equals(initial)).toBe(false);
    expect(ensureMasterKey(paths).equals(capturedNew!)).toBe(true);

    // If callback throws, key file remains unchanged
    expect(() =>
      rotateMasterKey(paths, () => {
        throw new Error("boom");
      }),
    ).toThrow("boom");
    expect(ensureMasterKey(paths).equals(capturedNew!)).toBe(true);

    // Refuses rotation if ANYCLI_MASTER_KEY is set
    process.env.ANYCLI_MASTER_KEY = crypto.randomBytes(32).toString("hex");
    expect(() => rotateMasterKey(paths, () => {})).toThrowError(AnycliError);
  });
});

describe("crypto/vault", () => {
  let tmpDir: string;
  let paths: AnycliPaths;

  beforeEach(() => {
    tmpDir = makeTempHome();
    paths = resolvePaths(tmpDir);
  });

  afterEach(() => {
    fs.rmSync(tmpDir, { recursive: true, force: true });
  });

  it("returns default value when missing and round-trips encrypted data", () => {
    const Schema = z.object({
      version: z.literal(1),
      items: z.array(z.string()),
    });
    const key = crypto.randomBytes(32);
    const vault = new EncryptedVault(
      paths.serversVaultFile,
      "anycli-servers-v1",
      Schema,
      () => ({ version: 1 as const, items: [] }),
      () => key,
    );

    expect(vault.read()).toEqual({ version: 1, items: [] });

    const next = vault.update((cur) => ({ ...cur, items: [...cur.items, "alpha"] }));
    expect(next).toEqual({ version: 1, items: ["alpha"] });
    expect(vault.read()).toEqual({ version: 1, items: ["alpha"] });

    // File on disk is encrypted JSON envelope with 0o600 permissions
    const rawOnDisk = JSON.parse(fs.readFileSync(paths.serversVaultFile, "utf8")) as Record<string, unknown>;
    expect(rawOnDisk.version).toBe(1);
    expect(rawOnDisk.cipher).toBe("aes-256-gcm");
    expect(typeof rawOnDisk.iv).toBe("string");
    expect(typeof rawOnDisk.authTag).toBe("string");
    expect(typeof rawOnDisk.ciphertext).toBe("string");
    expect(JSON.stringify(rawOnDisk)).not.toContain("alpha");
    expect(fs.statSync(paths.serversVaultFile).mode & 0o777).toBe(0o600);
  });

  it("fails on wrong AAD, wrong key, corrupted envelope, or schema mismatch", () => {
    const Schema = z.object({ count: z.number().int().nonnegative() });
    const key = crypto.randomBytes(32);

    const vaultA = new EncryptedVault(
      paths.credentialsVaultFile,
      "label-a",
      Schema,
      () => ({ count: 0 }),
      () => key,
    );
    vaultA.write({ count: 42 });

    // Wrong AAD label
    const vaultWrongAad = new EncryptedVault(
      paths.credentialsVaultFile,
      "label-b",
      Schema,
      () => ({ count: 0 }),
      () => key,
    );
    expect(() => vaultWrongAad.read()).toThrowError(AnycliError);

    // Wrong key
    const vaultWrongKey = new EncryptedVault(
      paths.credentialsVaultFile,
      "label-a",
      Schema,
      () => ({ count: 0 }),
      () => crypto.randomBytes(32),
    );
    expect(() => vaultWrongKey.read()).toThrowError(AnycliError);

    // Invalid schema on write
    expect(() => vaultA.write({ count: -1 })).toThrowError(AnycliError);

    // Different schema on read
    const StrSchema = z.object({ count: z.string() });
    const vaultWrongSchema = new EncryptedVault(
      paths.credentialsVaultFile,
      "label-a",
      StrSchema,
      () => ({ count: "0" }),
      () => key,
    );
    expect(() => vaultWrongSchema.read()).toThrowError(AnycliError);

    // Corrupted JSON file
    fs.writeFileSync(paths.credentialsVaultFile, "{not-valid-json", "utf8");
    expect(() => vaultA.read()).toThrowError(AnycliError);
  });

  it("supports re-encryption during master key rotation", () => {
    const Schema = z.object({ secret: z.string() });
    let activeKey = ensureMasterKey(paths);

    const vault = new EncryptedVault(
      paths.credentialsVaultFile,
      "rotate-test",
      Schema,
      () => ({ secret: "" }),
      () => activeKey,
    );
    vault.write({ secret: "top-secret" });

    rotateMasterKey(paths, (oldKey, newKey) => {
      activeKey = oldKey;
      const data = vault.read();
      activeKey = newKey;
      vault.write(data);
    });

    // Fresh key provider reading from masterKeyFile works
    const reloadedVault = new EncryptedVault(
      paths.credentialsVaultFile,
      "rotate-test",
      Schema,
      () => ({ secret: "" }),
      () => ensureMasterKey(paths, { createIfMissing: false }),
    );
    expect(reloadedVault.read()).toEqual({ secret: "top-secret" });
  });
});
