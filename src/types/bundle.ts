import type { McpServerConfig, StoredOAuthCredential } from "./mcp.js";

export interface ScryptParams {
  N: number;
  r: number;
  p: number;
  keyLen: number;
}

export interface EncryptedBundleEnvelope {
  format: "anycli-bundle";
  version: 1;
  createdAt: string;
  kdf: "scrypt";
  kdfParams: ScryptParams;
  cipher: "aes-256-gcm";
  salt: string;
  iv: string;
  authTag: string;
  ciphertext: string;
}

export interface BundleSkillFile {
  relativePath: string;
  contentBase64: string;
  mode: number;
}

export interface BundleSkillEntry {
  name: string;
  files: BundleSkillFile[];
}

export interface BundlePayload {
  version: 1;
  exportedAt: string;
  anycliVersion: string;
  servers: McpServerConfig[];
  credentials: StoredOAuthCredential[];
  skills: BundleSkillEntry[];
}

export type BundleScope = "all" | "mcps" | "skills";
export type ImportStrategy = "merge" | "overwrite" | "skip";

export interface ExportOptions {
  outPath: string;
  password: string;
  includeCredentials?: boolean;
  only?: BundleScope;
  anycliVersion?: string;
}

export interface ExportResult {
  outPath: string;
  bytesWritten: number;
  serversCount: number;
  credentialsCount: number;
  skillsCount: number;
  only: BundleScope;
}

export interface ImportOptions {
  bundlePath: string;
  password: string;
  only?: BundleScope;
  strategy?: ImportStrategy;
  dryRun?: boolean;
  syncGlobalSkills?: boolean;
}

export interface ImportReport {
  dryRun: boolean;
  only: BundleScope;
  strategy: ImportStrategy;
  servers: {
    imported: string[];
    overwritten: string[];
    skipped: string[];
  };
  credentials: {
    imported: string[];
    overwritten: string[];
    skipped: string[];
  };
  skills: {
    imported: string[];
    overwritten: string[];
    skipped: string[];
  };
  warnings: string[];
}
