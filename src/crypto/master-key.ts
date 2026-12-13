import crypto from "node:crypto";
import fs from "node:fs";
import path from "node:path";
import { AnycliError } from "../core/errors.js";
import { ensureDirSecure, type AnycliPaths } from "../core/paths.js";
import { writeFileAtomicSecure, writeTempFileSecure } from "./cipher.js";

const MASTER_KEY_BYTES = 32;
const HEX_KEY_REGEX = /^[0-9a-fA-F]{64}$/;
const BASE64_KEY_REGEX = /^[A-Za-z0-9+/]+={0,2}$/;

export function parseMasterKey(raw: string): Buffer {
  const trimmed = raw.trim();
  if (HEX_KEY_REGEX.test(trimmed)) {
    return Buffer.from(trimmed, "hex");
  }

  if (BASE64_KEY_REGEX.test(trimmed) && (!trimmed.includes("=") || trimmed.length % 4 === 0)) {
    const decoded = Buffer.from(trimmed, "base64");
    const canonicalUnpadded = decoded.toString("base64").replace(/=+$/, "");
    const inputUnpadded = trimmed.replace(/=+$/, "");
    if (decoded.length === MASTER_KEY_BYTES && canonicalUnpadded === inputUnpadded) {
      return decoded;
    }
  }

  throw new AnycliError(
    "CRYPTO_ERROR",
    "Invalid master key format: expected a 64-character hex string or base64 encoding of 32 bytes",
  );
}

export function hasMasterKey(paths: AnycliPaths): boolean {
  if (process.env.ANYCLI_MASTER_KEY?.trim()) {
    return true;
  }
  return fs.existsSync(paths.masterKeyFile);
}

export function ensureMasterKey(paths: AnycliPaths, opts?: { createIfMissing?: boolean }): Buffer {
  const envKey = process.env.ANYCLI_MASTER_KEY?.trim();
  if (envKey) {
    return parseMasterKey(envKey);
  }

  if (fs.existsSync(paths.masterKeyFile)) {
    let raw: string;
    try {
      raw = fs.readFileSync(paths.masterKeyFile, "utf8");
    } catch (err) {
      throw new AnycliError("IO_ERROR", `Failed to read master key file ${paths.masterKeyFile}: ${(err as Error).message}`, {
        cause: err,
      });
    }
    return parseMasterKey(raw);
  }

  if (opts?.createIfMissing === false) {
    throw new AnycliError("CRYPTO_ERROR", `Master key not found at ${paths.masterKeyFile}`, {
      hint: "Run an initialization command or set ANYCLI_MASTER_KEY.",
    });
  }

  ensureDirSecure(paths.homeDir);
  const key = crypto.randomBytes(MASTER_KEY_BYTES);
  writeFileAtomicSecure(paths.masterKeyFile, `${key.toString("hex")}\n`, 0o600);
  return key;
}

export function rotateMasterKey(
  paths: AnycliPaths,
  onRotate: (oldKey: Buffer, newKey: Buffer) => void,
): void {
  if (process.env.ANYCLI_MASTER_KEY?.trim()) {
    throw new AnycliError(
      "CRYPTO_ERROR",
      "Cannot rotate master key while ANYCLI_MASTER_KEY environment variable is set",
      { hint: "Unset ANYCLI_MASTER_KEY to manage and rotate the file-backed master key." },
    );
  }

  const oldKey = ensureMasterKey(paths, { createIfMissing: false });
  const newKey = crypto.randomBytes(MASTER_KEY_BYTES);

  ensureDirSecure(paths.homeDir);
  const tmpPath = path.join(
    path.dirname(paths.masterKeyFile),
    `.${path.basename(paths.masterKeyFile)}.rotate.${process.pid}.${crypto.randomBytes(6).toString("hex")}`,
  );

  // Stage and fsync the new key file before running onRotate so the final rename is atomic.
  try {
    writeTempFileSecure(tmpPath, `${newKey.toString("hex")}\n`, 0o600);
    onRotate(oldKey, newKey);
    fs.renameSync(tmpPath, paths.masterKeyFile);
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
    throw new AnycliError("CRYPTO_ERROR", `Master key rotation failed: ${(err as Error).message}`, {
      cause: err,
    });
  }
}
