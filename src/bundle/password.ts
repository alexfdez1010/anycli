import fs from "node:fs";
import { AnycliError } from "../core/errors.js";

export interface PasswordOptions {
  password?: string;
  passwordEnv?: string;
  passwordFile?: string;
}

function promptHiddenInput(promptText: string): Promise<string> {
  return new Promise((resolve, reject) => {
    const stdin = process.stdin;
    const stderr = process.stderr;
    const wasRaw = Boolean(stdin.isRaw);
    let value = "";

    const cleanup = () => {
      stdin.removeListener("data", onData);
      if (typeof stdin.setRawMode === "function") {
        try {
          stdin.setRawMode(wasRaw);
        } catch {
          // Ignore raw mode restore errors
        }
      }
      stdin.pause();
    };

    const onData = (chunk: Buffer | string) => {
      const text = typeof chunk === "string" ? chunk : chunk.toString("utf8");
      for (const ch of text) {
        if (ch === "\r" || ch === "\n") {
          stderr.write("\n");
          cleanup();
          resolve(value);
          return;
        }
        if (ch === "\u0003") {
          stderr.write("\n");
          cleanup();
          reject(new AnycliError("VALIDATION_ERROR", "Password prompt aborted by user"));
          return;
        }
        if (ch === "\u0004") {
          stderr.write("\n");
          cleanup();
          resolve(value);
          return;
        }
        if (ch === "\u007f" || ch === "\b") {
          if (value.length > 0) {
            value = value.slice(0, -1);
          }
          continue;
        }
        value += ch;
      }
    };

    stderr.write(promptText);
    if (typeof stdin.setRawMode === "function") {
      stdin.setRawMode(true);
    }
    stdin.resume();
    stdin.on("data", onData);
  });
}

export async function resolvePassword(opts: PasswordOptions, mode: "export" | "import"): Promise<string> {
  if (opts.password !== undefined) {
    if (opts.password.length === 0) {
      throw new AnycliError("VALIDATION_ERROR", "Encryption password cannot be empty");
    }
    return opts.password;
  }

  if (opts.passwordEnv !== undefined) {
    if (!opts.passwordEnv) {
      throw new AnycliError("VALIDATION_ERROR", "Environment variable name for password cannot be empty");
    }
    const envValue = process.env[opts.passwordEnv];
    if (envValue === undefined || envValue.length === 0) {
      throw new AnycliError(
        "VALIDATION_ERROR",
        `Password environment variable ${opts.passwordEnv} is not set or empty`,
      );
    }
    return envValue;
  }

  if (opts.passwordFile !== undefined) {
    if (!opts.passwordFile) {
      throw new AnycliError("VALIDATION_ERROR", "Password file path cannot be empty");
    }
    let raw: string;
    try {
      raw = fs.readFileSync(opts.passwordFile, "utf8");
    } catch (err) {
      throw new AnycliError(
        "IO_ERROR",
        `Failed to read password file ${opts.passwordFile}: ${(err as Error).message}`,
        { cause: err },
      );
    }
    const trimmed = raw.replace(/\r?\n$/, "");
    if (trimmed.length === 0) {
      throw new AnycliError("VALIDATION_ERROR", `Password file ${opts.passwordFile} is empty`);
    }
    return trimmed;
  }

  if (process.stdin.isTTY && process.stderr.isTTY) {
    const prompt = mode === "export" ? "Enter bundle encryption password: " : "Enter bundle decryption password: ";
    const entered = await promptHiddenInput(prompt);
    if (entered.length === 0) {
      throw new AnycliError("VALIDATION_ERROR", "Encryption password cannot be empty");
    }
    return entered;
  }

  throw new AnycliError("VALIDATION_ERROR", "Encryption password is required in non-interactive mode", {
    hint: "Pass --password-env <VAR> or --password-file <PATH>",
  });
}
