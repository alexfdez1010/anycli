import crypto from "node:crypto";
import fs from "node:fs";
import path from "node:path";
import { AnycliError } from "../core/errors.js";
import type { ScryptParams } from "../types/bundle.js";

const AES_256_KEY_BYTES = 32;
const GCM_IV_BYTES = 12;
const GCM_AUTH_TAG_BYTES = 16;
const SCRYPT_MAXMEM = 64 * 1024 * 1024;

export interface EncryptedPayload {
  iv: string;
  authTag: string;
  ciphertext: string;
}

export const DEFAULT_SCRYPT_PARAMS: ScryptParams = {
  N: 32768,
  r: 8,
  p: 1,
  keyLen: 32,
};

function assertValidAesKey(key: Buffer): void {
  if (!Buffer.isBuffer(key) || key.length !== AES_256_KEY_BYTES) {
    throw new AnycliError(
      "CRYPTO_ERROR",
      `Invalid AES-256 key length: expected ${AES_256_KEY_BYTES} bytes, got ${Buffer.isBuffer(key) ? key.length : typeof key}`,
    );
  }
}

export function encryptAesGcm(plaintext: Buffer, key: Buffer, aad?: Buffer): EncryptedPayload {
  assertValidAesKey(key);
  const iv = crypto.randomBytes(GCM_IV_BYTES);
  const cipher = crypto.createCipheriv("aes-256-gcm", key, iv);
  if (aad !== undefined) {
    cipher.setAAD(aad);
  }
  const encrypted = Buffer.concat([cipher.update(plaintext), cipher.final()]);
  const authTag = cipher.getAuthTag();
  if (authTag.length !== GCM_AUTH_TAG_BYTES) {
    throw new AnycliError("CRYPTO_ERROR", `Unexpected GCM auth tag length: ${authTag.length}`);
  }
  return {
    iv: iv.toString("base64"),
    authTag: authTag.toString("base64"),
    ciphertext: encrypted.toString("base64"),
  };
}

export function decryptAesGcm(payload: EncryptedPayload, key: Buffer, aad?: Buffer): Buffer {
  assertValidAesKey(key);
  const iv = Buffer.from(payload.iv, "base64");
  const authTag = Buffer.from(payload.authTag, "base64");
  const ciphertext = Buffer.from(payload.ciphertext, "base64");

  if (iv.length !== GCM_IV_BYTES) {
    throw new AnycliError("CRYPTO_ERROR", `Invalid GCM IV length: expected ${GCM_IV_BYTES} bytes, got ${iv.length}`);
  }
  if (authTag.length !== GCM_AUTH_TAG_BYTES) {
    throw new AnycliError(
      "CRYPTO_ERROR",
      `Invalid GCM auth tag length: expected ${GCM_AUTH_TAG_BYTES} bytes, got ${authTag.length}`,
    );
  }

  try {
    const decipher = crypto.createDecipheriv("aes-256-gcm", key, iv);
    decipher.setAuthTag(authTag);
    if (aad !== undefined) {
      decipher.setAAD(aad);
    }
    return Buffer.concat([decipher.update(ciphertext), decipher.final()]);
  } catch (err) {
    throw new AnycliError("CRYPTO_ERROR", "Failed to decrypt AES-256-GCM payload", { cause: err });
  }
}

export function deriveKeyScrypt(
  password: string,
  salt: Buffer,
  params: ScryptParams = DEFAULT_SCRYPT_PARAMS,
): Promise<Buffer> {
  if (!Buffer.isBuffer(salt) || salt.length === 0) {
    return Promise.reject(new AnycliError("CRYPTO_ERROR", "Scrypt salt must be a non-empty Buffer"));
  }
  if (params.N <= 0 || params.r <= 0 || params.p <= 0 || params.keyLen <= 0) {
    return Promise.reject(new AnycliError("CRYPTO_ERROR", "Invalid scrypt parameters"));
  }

  return new Promise((resolve, reject) => {
    crypto.scrypt(
      password,
      salt,
      params.keyLen,
      {
        N: params.N,
        r: params.r,
        p: params.p,
        maxmem: SCRYPT_MAXMEM,
      },
      (err, derivedKey) => {
        if (err) {
          reject(new AnycliError("CRYPTO_ERROR", `Key derivation failed: ${err.message}`, { cause: err }));
          return;
        }
        resolve(derivedKey);
      },
    );
  });
}

/**
 * Writes content to a new exclusive temp path, fsyncs, and applies POSIX permissions.
 */
export function writeTempFileSecure(tmpPath: string, data: string | Buffer, mode = 0o600): void {
  const content = typeof data === "string" ? Buffer.from(data, "utf8") : data;
  let fd: number | undefined;
  try {
    fd = fs.openSync(tmpPath, fs.constants.O_WRONLY | fs.constants.O_CREAT | fs.constants.O_EXCL, mode);
    let offset = 0;
    while (offset < content.length) {
      offset += fs.writeSync(fd, content, offset, content.length - offset);
    }
    fs.fsyncSync(fd);
    fs.closeSync(fd);
    fd = undefined;
    try {
      fs.chmodSync(tmpPath, mode);
    } catch {
      // Ignore chmod failures on filesystems without POSIX permissions
    }
  } catch (err) {
    if (fd !== undefined) {
      try {
        fs.closeSync(fd);
      } catch {
        // Best-effort cleanup
      }
    }
    try {
      if (fs.existsSync(tmpPath)) {
        fs.unlinkSync(tmpPath);
      }
    } catch {
      // Best-effort cleanup
    }
    if (err instanceof AnycliError) {
      throw err;
    }
    throw new AnycliError("IO_ERROR", `Failed to write temp file ${tmpPath}: ${(err as Error).message}`, {
      cause: err,
    });
  }
}

/**
 * Writes a file atomically via a sibling temp file, fsync, chmod 0o600, and rename.
 */
export function writeFileAtomicSecure(filePath: string, data: string | Buffer, mode = 0o600): void {
  const dir = path.dirname(filePath);
  if (!fs.existsSync(dir)) {
    fs.mkdirSync(dir, { recursive: true });
  }
  const tmpPath = path.join(
    dir,
    `.${path.basename(filePath)}.tmp.${process.pid}.${crypto.randomBytes(6).toString("hex")}`,
  );
  try {
    writeTempFileSecure(tmpPath, data, mode);
    fs.renameSync(tmpPath, filePath);
  } catch (err) {
    try {
      if (fs.existsSync(tmpPath)) {
        fs.unlinkSync(tmpPath);
      }
    } catch {
      // Best-effort cleanup
    }
    if (err instanceof AnycliError) {
      throw err;
    }
    throw new AnycliError("IO_ERROR", `Failed to write file ${filePath}: ${(err as Error).message}`, {
      cause: err,
    });
  }
}
