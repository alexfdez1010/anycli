import fs from "node:fs";
import path from "node:path";
import { z } from "zod";
import { AnycliError } from "./errors.js";
import { ensureDirSecure, type AnycliPaths } from "./paths.js";

export const AnycliConfigSchema = z.object({
  version: z.literal(1).default(1),
  skillRoots: z.array(z.string()).default([]),
  globalSyncTargets: z
    .array(z.enum(["agents", "claude", "codex", "gemini", "cursor"]))
    .default(["agents", "claude"]),
  defaultTimeoutMs: z.number().int().positive().default(30_000),
  keyStoreMode: z.enum(["auto", "file", "env"]).default("auto"),
});

export type AnycliConfig = z.infer<typeof AnycliConfigSchema>;

export function defaultConfig(paths?: AnycliPaths): AnycliConfig {
  const defaultRoots = paths
    ? [
        paths.skillsDir,
        ...paths.globalAgentTargets.map((t) => t.skillsDir),
      ]
    : [];
  return {
    version: 1,
    skillRoots: defaultRoots,
    globalSyncTargets: ["agents", "claude"],
    defaultTimeoutMs: 30_000,
    keyStoreMode: "auto",
  };
}

export class ConfigStore {
  constructor(private readonly paths: AnycliPaths) {}

  load(): AnycliConfig {
    if (!fs.existsSync(this.paths.configFile)) {
      return defaultConfig(this.paths);
    }
    try {
      const raw = JSON.parse(fs.readFileSync(this.paths.configFile, "utf8")) as unknown;
      const parsed = AnycliConfigSchema.safeParse(raw);
      if (!parsed.success) {
        throw new AnycliError("VALIDATION_ERROR", `Invalid config file at ${this.paths.configFile}`, {
          details: parsed.error.flatten(),
        });
      }
      return parsed.data;
    } catch (err) {
      if (err instanceof AnycliError) throw err;
      throw new AnycliError("IO_ERROR", `Failed to read config at ${this.paths.configFile}: ${(err as Error).message}`, {
        cause: err,
      });
    }
  }

  save(config: AnycliConfig): void {
    const validated = AnycliConfigSchema.parse(config);
    ensureDirSecure(path.dirname(this.paths.configFile));
    const tmp = `${this.paths.configFile}.tmp.${process.pid}.${Math.random().toString(36).slice(2, 8)}`;
    fs.writeFileSync(tmp, JSON.stringify(validated, null, 2) + "\n", { mode: 0o600 });
    fs.renameSync(tmp, this.paths.configFile);
  }

  ensureInitialized(): AnycliConfig {
    const existing = this.load();
    if (!fs.existsSync(this.paths.configFile)) {
      this.save(existing);
    }
    return existing;
  }
}
