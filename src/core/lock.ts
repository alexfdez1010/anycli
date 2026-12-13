import fs from "node:fs";
import path from "node:path";
import { AnycliError } from "./errors.js";
import { ensureDirSecure } from "./paths.js";

export interface LockOptions {
  timeoutMs?: number;
  staleMs?: number;
  retryDelayMs?: number;
}

interface LockPayload {
  pid: number;
  createdAt: string;
}

function isPidAlive(pid: number): boolean {
  if (!Number.isInteger(pid) || pid <= 0) {
    return false;
  }
  try {
    process.kill(pid, 0);
    return true;
  } catch (err) {
    const code = (err as NodeJS.ErrnoException).code;
    return code === "EPERM";
  }
}

function sleep(ms: number): Promise<void> {
  return new Promise((resolve) => setTimeout(resolve, ms));
}

function tryBreakStaleLock(lockFile: string, staleMs: number): boolean {
  try {
    const stat = fs.statSync(lockFile);
    const ageMs = Date.now() - stat.mtimeMs;
    let payload: LockPayload | null = null;
    try {
      payload = JSON.parse(fs.readFileSync(lockFile, "utf8")) as LockPayload;
    } catch {
      payload = null;
    }

    const ownerDead = payload?.pid !== undefined && !isPidAlive(payload.pid);
    if (ownerDead || ageMs > staleMs) {
      fs.unlinkSync(lockFile);
      return true;
    }
  } catch {
    return false;
  }
  return false;
}

export async function withFileLock<T>(
  lockFile: string,
  fn: () => Promise<T>,
  options: LockOptions = {},
): Promise<T> {
  const timeoutMs = options.timeoutMs ?? 15_000;
  const staleMs = options.staleMs ?? 60_000;
  const baseDelayMs = options.retryDelayMs ?? 40;

  ensureDirSecure(path.dirname(lockFile));
  const deadline = Date.now() + timeoutMs;
  let attempt = 0;

  while (true) {
    try {
      const fd = fs.openSync(lockFile, fs.constants.O_CREAT | fs.constants.O_EXCL | fs.constants.O_RDWR, 0o600);
      try {
        const payload: LockPayload = {
          pid: process.pid,
          createdAt: new Date().toISOString(),
        };
        fs.writeFileSync(fd, JSON.stringify(payload), "utf8");
      } finally {
        fs.closeSync(fd);
      }
      break;
    } catch (err) {
      const code = (err as NodeJS.ErrnoException).code;
      if (code !== "EEXIST") {
        throw new AnycliError("IO_ERROR", `Failed to acquire lock ${lockFile}: ${(err as Error).message}`, {
          cause: err,
        });
      }

      if (tryBreakStaleLock(lockFile, staleMs)) {
        continue;
      }

      if (Date.now() >= deadline) {
        throw new AnycliError("CONFLICT", `Timed out waiting for lock ${path.basename(lockFile)}`, {
          hint: "Another anycli process may be refreshing credentials. Retry in a few seconds.",
        });
      }

      const backoff = Math.min(baseDelayMs * Math.pow(1.5, attempt), 500);
      attempt += 1;
      await sleep(backoff);
    }
  }

  try {
    return await fn();
  } finally {
    try {
      fs.unlinkSync(lockFile);
    } catch {
      // Best-effort cleanup
    }
  }
}
