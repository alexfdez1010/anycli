import fs from "node:fs";
import os from "node:os";
import path from "node:path";

export interface GlobalAgentSkillTarget {
  agent: "agents" | "claude" | "codex" | "gemini" | "cursor";
  rootDir: string;
  skillsDir: string;
  preferCopy: boolean;
}

export interface AnycliPaths {
  homeDir: string;
  masterKeyFile: string;
  configFile: string;
  vaultDir: string;
  serversVaultFile: string;
  credentialsVaultFile: string;
  cacheDir: string;
  toolsCacheFile: string;
  skillsCacheFile: string;
  locksDir: string;
  skillsDir: string;
  globalAgentTargets: GlobalAgentSkillTarget[];
}

export function resolveHomeRoot(overrideHome?: string): string {
  const raw = overrideHome?.trim() || process.env.ANYCLI_HOME?.trim();
  if (raw) {
    return path.resolve(expandTilde(raw));
  }
  return path.join(os.homedir(), ".anycli");
}

export function expandTilde(inputPath: string): string {
  if (inputPath === "~") {
    return os.homedir();
  }
  if (inputPath.startsWith("~/") || inputPath.startsWith("~\\")) {
    return path.join(os.homedir(), inputPath.slice(2));
  }
  return inputPath;
}

export function resolvePaths(overrideHome?: string): AnycliPaths {
  const homeDir = resolveHomeRoot(overrideHome);
  const userHome = os.homedir();
  const vaultDir = path.join(homeDir, "vault");
  const cacheDir = path.join(homeDir, "cache");

  return {
    homeDir,
    masterKeyFile: path.join(homeDir, "master.key"),
    configFile: path.join(homeDir, "config.json"),
    vaultDir,
    serversVaultFile: path.join(vaultDir, "servers.enc"),
    credentialsVaultFile: path.join(vaultDir, "credentials.enc"),
    cacheDir,
    toolsCacheFile: path.join(cacheDir, "tools.json"),
    skillsCacheFile: path.join(cacheDir, "skills.json"),
    locksDir: path.join(homeDir, "locks"),
    skillsDir: path.join(homeDir, "skills"),
    globalAgentTargets: [
      {
        agent: "agents",
        rootDir: path.join(userHome, ".agents"),
        skillsDir: path.join(userHome, ".agents", "skills"),
        preferCopy: false,
      },
      {
        agent: "claude",
        rootDir: path.join(userHome, ".claude"),
        skillsDir: path.join(userHome, ".claude", "skills"),
        preferCopy: false,
      },
      {
        agent: "codex",
        rootDir: path.join(userHome, ".codex"),
        skillsDir: path.join(userHome, ".codex", "skills"),
        preferCopy: false,
      },
      {
        agent: "gemini",
        rootDir: path.join(userHome, ".gemini"),
        skillsDir: path.join(userHome, ".gemini", "skills"),
        // Antigravity / Gemini directory walkers can skip global symlinks
        preferCopy: true,
      },
      {
        agent: "cursor",
        rootDir: path.join(userHome, ".cursor"),
        skillsDir: path.join(userHome, ".cursor", "skills"),
        preferCopy: false,
      },
    ],
  };
}

export function ensureDirSecure(dirPath: string): void {
  if (!fs.existsSync(dirPath)) {
    fs.mkdirSync(dirPath, { recursive: true, mode: 0o700 });
  }
  try {
    fs.chmodSync(dirPath, 0o700);
  } catch {
    // Ignore chmod failures on filesystems that don't support POSIX modes
  }
}

export function ensureBaseDirs(paths: AnycliPaths): void {
  ensureDirSecure(paths.homeDir);
  ensureDirSecure(paths.vaultDir);
  ensureDirSecure(paths.cacheDir);
  ensureDirSecure(paths.locksDir);
  ensureDirSecure(paths.skillsDir);
}
