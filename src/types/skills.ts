export interface SkillFrontmatter {
  name: string;
  description: string;
  tags?: string[];
  triggers?: string[];
  version?: string;
  author?: string;
  [key: string]: unknown;
}

export interface SkillResourceEntry {
  relativePath: string;
  category: "scripts" | "references" | "assets" | "other";
  sizeBytes: number;
}

export interface SkillRecord {
  name: string;
  description: string;
  tags: string[];
  triggers: string[];
  frontmatter: SkillFrontmatter;
  skillDir: string;
  realSkillDir: string;
  skillFile: string;
  sourceRoot: string;
  linkedIn: string[];
  headings: string[];
  lineCount: number;
  body: string;
  resources: SkillResourceEntry[];
  mtimeMs: number;
}

export interface SkillSearchHit {
  name: string;
  description: string;
  tags: string[];
  skillDir: string;
  linkedIn: string[];
  resources: string[];
  score: number;
  matchedFields: string[];
}

export interface SkillValidationIssue {
  level: "error" | "warning";
  code: string;
  message: string;
  file?: string;
}

export interface SkillValidationResult {
  valid: boolean;
  skillDir: string;
  name?: string;
  lineCount?: number;
  errors: SkillValidationIssue[];
  warnings: SkillValidationIssue[];
}

export interface SkillIndexDocument {
  name: string;
  description: string;
  tags: string[];
  triggers: string[];
  headings: string[];
  body: string;
  resourceFilenames: string[];
  skillDir: string;
  realSkillDir: string;
  sourceRoot: string;
  linkedIn: string[];
  mtimeMs: number;
}

export interface SkillIndexCache {
  version: number;
  updatedAt: string;
  roots: string[];
  fingerprint: string;
  documents: SkillIndexDocument[];
}
