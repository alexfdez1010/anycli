import crypto from "node:crypto";
import fs from "node:fs";
import path from "node:path";
import { ensureDirSecure, expandTilde, type AnycliPaths } from "../core/paths.js";
import type {
  SkillIndexCache,
  SkillIndexDocument,
  SkillRecord,
  SkillSearchHit,
} from "../types/skills.js";
import { resolveEffectiveSkillRoots, scanSkillRoots } from "./scanner.js";

const INDEX_CACHE_VERSION = 1;
const BM25_K1 = 1.2;
const BM25_B = 0.75;

const FIELD_WEIGHTS = {
  name: 8.0,
  tagsTriggers: 5.0,
  description: 4.0,
  headings: 2.5,
  resources: 1.5,
  body: 1.0,
} as const;

export interface SearchSkillsOptions {
  cwd?: string;
  tag?: string;
  source?: string;
  limit?: number;
  forceRebuild?: boolean;
}

/**
 * Tokenizes text into lowercase words, splitting camelCase, snake_case, and
 * kebab-case while also retaining original compound terms.
 */
export function tokenize(text: string): string[] {
  if (!text) {
    return [];
  }

  const tokens: string[] = [];
  const matches = text.match(/[a-zA-Z0-9_-]+/g);
  if (!matches) {
    return tokens;
  }

  for (const raw of matches) {
    const lowerCompound = raw.toLowerCase();
    const camelSplit = raw
      .replace(/([a-z0-9])([A-Z])/g, "$1 $2")
      .replace(/([A-Z]+)([A-Z][a-z])/g, "$1 $2");
    const subTokens = camelSplit
      .toLowerCase()
      .split(/[-_\s]+/)
      .filter((part) => part.length > 0);

    for (const sub of subTokens) {
      tokens.push(sub);
    }

    if (
      lowerCompound.length > 0 &&
      (subTokens.length > 1 || (subTokens.length === 1 && subTokens[0] !== lowerCompound))
    ) {
      tokens.push(lowerCompound);
    }
  }

  return tokens;
}

/**
 * Computes a deterministic SHA-256 fingerprint from the ordered root list and
 * discovered skill directory / SKILL.md mtimes.
 */
export function computeSkillRootsFingerprint(effectiveRoots: string[]): string {
  const hash = crypto.createHash("sha256");
  hash.update(`v${INDEX_CACHE_VERSION}\n`);

  for (const root of effectiveRoots) {
    hash.update(`root:${root}\n`);
    let entries: fs.Dirent[];
    try {
      const rootStat = fs.statSync(root);
      if (!rootStat.isDirectory()) {
        hash.update("not-dir\n");
        continue;
      }
      entries = fs.readdirSync(root, { withFileTypes: true });
    } catch {
      hash.update("missing\n");
      continue;
    }

    entries.sort((a, b) => a.name.localeCompare(b.name));
    for (const entry of entries) {
      if (entry.name.startsWith(".")) {
        continue;
      }
      const candidateDir = path.join(root, entry.name);
      try {
        const realDir = fs.realpathSync(candidateDir);
        const dirStat = fs.statSync(realDir);
        if (!dirStat.isDirectory()) {
          continue;
        }
        const skillFile = path.join(candidateDir, "SKILL.md");
        let skillFileMeta = "no-skill-md";
        try {
          const fileStat = fs.statSync(skillFile);
          if (fileStat.isFile()) {
            skillFileMeta = `${fileStat.mtimeMs}:${fileStat.size}`;
          }
        } catch {
          // Leave as no-skill-md
        }
        hash.update(`entry:${candidateDir}|${realDir}|${dirStat.mtimeMs}|${skillFileMeta}\n`);
      } catch {
        continue;
      }
    }
  }

  return hash.digest("hex");
}

function toIndexDocument(record: SkillRecord): SkillIndexDocument {
  return {
    name: record.name,
    description: record.description,
    tags: record.tags,
    triggers: record.triggers,
    headings: record.headings,
    body: record.body,
    resourceFilenames: record.resources.map((r) => r.relativePath),
    skillDir: record.skillDir,
    realSkillDir: record.realSkillDir,
    sourceRoot: record.sourceRoot,
    linkedIn: record.linkedIn,
    mtimeMs: record.mtimeMs,
  };
}

function sameStringArray(a: string[], b: string[]): boolean {
  if (a.length !== b.length) {
    return false;
  }
  for (let i = 0; i < a.length; i++) {
    if (a[i] !== b[i]) {
      return false;
    }
  }
  return true;
}

function writeCacheAtomic(cacheFile: string, cache: SkillIndexCache): void {
  ensureDirSecure(path.dirname(cacheFile));
  const tmpFile = `${cacheFile}.tmp.${process.pid}.${Math.random().toString(36).slice(2, 8)}`;
  fs.writeFileSync(tmpFile, JSON.stringify(cache, null, 2) + "\n", { mode: 0o600 });
  fs.renameSync(tmpFile, cacheFile);
}

/**
 * Loads the cached skill index if its roots and mtime fingerprint still match,
 * otherwise scans roots and persists a fresh `SkillIndexCache`.
 */
export function loadOrBuildSkillIndex(
  paths: AnycliPaths,
  roots: string[],
  opts?: { cwd?: string; forceRebuild?: boolean },
): SkillIndexCache {
  const effectiveRoots = resolveEffectiveSkillRoots(roots, opts?.cwd);
  const fingerprint = computeSkillRootsFingerprint(effectiveRoots);

  if (!opts?.forceRebuild && fs.existsSync(paths.skillsCacheFile)) {
    try {
      const parsed = JSON.parse(fs.readFileSync(paths.skillsCacheFile, "utf8")) as unknown;
      if (parsed !== null && typeof parsed === "object") {
        const candidate = parsed as Partial<SkillIndexCache>;
        if (
          candidate.version === INDEX_CACHE_VERSION &&
          candidate.fingerprint === fingerprint &&
          Array.isArray(candidate.roots) &&
          sameStringArray(candidate.roots, effectiveRoots) &&
          Array.isArray(candidate.documents) &&
          typeof candidate.updatedAt === "string"
        ) {
          return candidate as SkillIndexCache;
        }
      }
    } catch {
      // Corrupt cache; fall through to rebuild
    }
  }

  const records = scanSkillRoots(roots, opts?.cwd);
  const documents = records.map(toIndexDocument);
  const cache: SkillIndexCache = {
    version: INDEX_CACHE_VERSION,
    updatedAt: new Date().toISOString(),
    roots: effectiveRoots,
    fingerprint,
    documents,
  };

  writeCacheAtomic(paths.skillsCacheFile, cache);
  return cache;
}

export function matchesSourceFilter(
  doc: Pick<SkillIndexDocument, "sourceRoot" | "linkedIn">,
  sourceFilter: string,
): boolean {
  const trimmed = sourceFilter.trim();
  if (trimmed.length === 0) {
    return true;
  }

  const looksLikePath =
    path.isAbsolute(trimmed) ||
    trimmed.startsWith("~") ||
    trimmed.includes("/") ||
    trimmed.includes("\\");

  if (looksLikePath) {
    const resolvedFilter = path.resolve(expandTilde(trimmed));
    if (path.resolve(doc.sourceRoot) === resolvedFilter) {
      return true;
    }
    return doc.linkedIn.some((linkedPath) => path.dirname(path.resolve(linkedPath)) === resolvedFilter);
  }

  const lower = trimmed.toLowerCase();
  const checkRoot = (rootPath: string): boolean => {
    const base = path.basename(rootPath).toLowerCase();
    const parentBase = path.basename(path.dirname(rootPath)).toLowerCase();
    return (
      base === lower ||
      parentBase === lower ||
      parentBase === `.${lower}` ||
      rootPath.toLowerCase().includes(lower)
    );
  };

  if (checkRoot(doc.sourceRoot)) {
    return true;
  }
  return doc.linkedIn.some((linkedPath) => checkRoot(path.dirname(linkedPath)));
}

function filterDocuments(
  documents: SkillIndexDocument[],
  tag?: string,
  source?: string,
): SkillIndexDocument[] {
  return documents.filter((doc) => {
    if (tag && tag.trim().length > 0) {
      const normalizedTag = tag.trim().toLowerCase();
      if (!doc.tags.some((t) => t.toLowerCase() === normalizedTag)) {
        return false;
      }
    }
    if (source && source.trim().length > 0) {
      if (!matchesSourceFilter(doc, source)) {
        return false;
      }
    }
    return true;
  });
}

interface TokenizedDoc {
  doc: SkillIndexDocument;
  nameTokens: string[];
  tagsTokens: string[];
  triggersTokens: string[];
  tagsTriggersTokens: string[];
  descriptionTokens: string[];
  headingsTokens: string[];
  resourcesTokens: string[];
  bodyTokens: string[];
  allTerms: Set<string>;
}

function buildTermCounts(tokens: string[]): Map<string, number> {
  const counts = new Map<string, number>();
  for (const token of tokens) {
    counts.set(token, (counts.get(token) ?? 0) + 1);
  }
  return counts;
}

function scoreFieldBm25(
  queryTokens: string[],
  fieldTokens: string[],
  avgFieldLen: number,
  idfMap: Map<string, number>,
): number {
  if (fieldTokens.length === 0 || avgFieldLen <= 0) {
    return 0;
  }

  const tfMap = buildTermCounts(fieldTokens);
  const dl = fieldTokens.length;
  let score = 0;

  for (const qToken of queryTokens) {
    const tf = tfMap.get(qToken) ?? 0;
    if (tf === 0) {
      continue;
    }
    const idf = idfMap.get(qToken) ?? 0;
    const norm = tf + BM25_K1 * (1 - BM25_B + BM25_B * (dl / avgFieldLen));
    score += idf * ((tf * (BM25_K1 + 1)) / norm);
  }

  return score;
}

function buildTrigrams(text: string): Set<string> {
  const normalized = text.toLowerCase().replace(/\s+/g, " ").trim();
  const trigrams = new Set<string>();
  if (normalized.length < 3) {
    return trigrams;
  }
  for (let i = 0; i <= normalized.length - 3; i++) {
    trigrams.add(normalized.slice(i, i + 3));
  }
  return trigrams;
}

function trigramOrSubstringScore(query: string, queryTrigrams: Set<string>, fieldText: string): number {
  const lowerQuery = query.toLowerCase().trim();
  const lowerField = fieldText.toLowerCase();
  if (lowerQuery.length === 0 || lowerField.length === 0) {
    return 0;
  }

  if (lowerField.includes(lowerQuery)) {
    return 0.6;
  }

  if (queryTrigrams.size === 0) {
    return 0;
  }

  const fieldTrigrams = buildTrigrams(lowerField);
  if (fieldTrigrams.size === 0) {
    return 0;
  }

  let shared = 0;
  for (const tri of queryTrigrams) {
    if (fieldTrigrams.has(tri)) {
      shared++;
    }
  }

  if (shared === 0) {
    return 0;
  }

  const containment = shared / queryTrigrams.size;
  return containment >= 0.3 ? containment * 0.4 : 0;
}

/**
 * Searches indexed skills using field-weighted BM25 with exact/prefix boosts and
 * a trigram/substring fallback when BM25 yields zero hits.
 */
export function searchSkillDocuments(
  documents: SkillIndexDocument[],
  query: string,
  opts?: Pick<SearchSkillsOptions, "tag" | "source" | "limit">,
): SkillSearchHit[] {
  const trimmedQuery = query.trim();
  if (trimmedQuery.length === 0) {
    return [];
  }

  const filtered = filterDocuments(documents, opts?.tag, opts?.source);
  if (filtered.length === 0) {
    return [];
  }

  const limit = opts?.limit !== undefined && opts.limit > 0 ? opts.limit : 10;
  const queryTokens = Array.from(new Set(tokenize(trimmedQuery)));
  const lowerQuery = trimmedQuery.toLowerCase();

  const tokenizedDocs: TokenizedDoc[] = filtered.map((doc) => {
    const nameTokens = tokenize(doc.name);
    const tagsTokens = tokenize(doc.tags.join(" "));
    const triggersTokens = tokenize(doc.triggers.join(" "));
    const tagsTriggersTokens = [...tagsTokens, ...triggersTokens];
    const descriptionTokens = tokenize(doc.description);
    const headingsTokens = tokenize(doc.headings.join(" "));
    const resourcesTokens = tokenize(doc.resourceFilenames.join(" "));
    const bodyTokens = tokenize(doc.body);

    const allTerms = new Set<string>([
      ...nameTokens,
      ...tagsTriggersTokens,
      ...descriptionTokens,
      ...headingsTokens,
      ...resourcesTokens,
      ...bodyTokens,
    ]);

    return {
      doc,
      nameTokens,
      tagsTokens,
      triggersTokens,
      tagsTriggersTokens,
      descriptionTokens,
      headingsTokens,
      resourcesTokens,
      bodyTokens,
      allTerms,
    };
  });

  const n = tokenizedDocs.length;
  const avgLen = {
    name: tokenizedDocs.reduce((sum, d) => sum + d.nameTokens.length, 0) / n,
    tagsTriggers: tokenizedDocs.reduce((sum, d) => sum + d.tagsTriggersTokens.length, 0) / n,
    description: tokenizedDocs.reduce((sum, d) => sum + d.descriptionTokens.length, 0) / n,
    headings: tokenizedDocs.reduce((sum, d) => sum + d.headingsTokens.length, 0) / n,
    resources: tokenizedDocs.reduce((sum, d) => sum + d.resourcesTokens.length, 0) / n,
    body: tokenizedDocs.reduce((sum, d) => sum + d.bodyTokens.length, 0) / n,
  };

  const idfMap = new Map<string, number>();
  for (const qToken of queryTokens) {
    let df = 0;
    for (const d of tokenizedDocs) {
      if (d.allTerms.has(qToken)) {
        df++;
      }
    }
    const idf = Math.log(1 + (n - df + 0.5) / (df + 0.5));
    idfMap.set(qToken, idf);
  }

  const hits: SkillSearchHit[] = [];

  for (const item of tokenizedDocs) {
    const { doc } = item;
    let totalScore = 0;
    const matchedFields: string[] = [];

    const nameBm25 = scoreFieldBm25(queryTokens, item.nameTokens, avgLen.name, idfMap);
    let nameScore = nameBm25 * FIELD_WEIGHTS.name;

    const lowerName = doc.name.toLowerCase();
    if (lowerName === lowerQuery) {
      nameScore += 30;
    } else if (lowerQuery.length >= 2 && lowerName.startsWith(lowerQuery)) {
      nameScore += 12;
    } else if (queryTokens.some((t) => lowerName === t)) {
      nameScore += 15;
    }

    if (nameScore > 0) {
      totalScore += nameScore;
      matchedFields.push("name");
    }

    const tagsTriggersBm25 = scoreFieldBm25(
      queryTokens,
      item.tagsTriggersTokens,
      avgLen.tagsTriggers,
      idfMap,
    );
    let tagsTriggersScore = tagsTriggersBm25 * FIELD_WEIGHTS.tagsTriggers;

    const exactTagMatch = doc.tags.some((t) => t.toLowerCase() === lowerQuery);
    const exactTriggerMatch = doc.triggers.some((t) => t.toLowerCase() === lowerQuery);
    if (exactTagMatch || exactTriggerMatch) {
      tagsTriggersScore += 5;
    }

    if (tagsTriggersScore > 0) {
      totalScore += tagsTriggersScore;
      const tagsMatched =
        exactTagMatch || queryTokens.some((t) => item.tagsTokens.includes(t));
      const triggersMatched =
        exactTriggerMatch || queryTokens.some((t) => item.triggersTokens.includes(t));
      if (tagsMatched) {
        matchedFields.push("tags");
      }
      if (triggersMatched) {
        matchedFields.push("triggers");
      }
      if (!tagsMatched && !triggersMatched) {
        matchedFields.push("tags");
      }
    }

    const descScore =
      scoreFieldBm25(queryTokens, item.descriptionTokens, avgLen.description, idfMap) *
      FIELD_WEIGHTS.description;
    if (descScore > 0) {
      totalScore += descScore;
      matchedFields.push("description");
    }

    const headingsScore =
      scoreFieldBm25(queryTokens, item.headingsTokens, avgLen.headings, idfMap) *
      FIELD_WEIGHTS.headings;
    if (headingsScore > 0) {
      totalScore += headingsScore;
      matchedFields.push("headings");
    }

    const resourcesScore =
      scoreFieldBm25(queryTokens, item.resourcesTokens, avgLen.resources, idfMap) *
      FIELD_WEIGHTS.resources;
    if (resourcesScore > 0) {
      totalScore += resourcesScore;
      matchedFields.push("resources");
    }

    const bodyScore =
      scoreFieldBm25(queryTokens, item.bodyTokens, avgLen.body, idfMap) *
      FIELD_WEIGHTS.body;
    if (bodyScore > 0) {
      totalScore += bodyScore;
      matchedFields.push("body");
    }

    if (totalScore > 0) {
      hits.push({
        name: doc.name,
        description: doc.description,
        tags: doc.tags,
        skillDir: doc.skillDir,
        linkedIn: doc.linkedIn,
        resources: doc.resourceFilenames,
        score: Math.round(totalScore * 10000) / 10000,
        matchedFields,
      });
    }
  }

  // Fallback to trigram/substring matching if BM25 produced zero hits
  if (hits.length === 0) {
    const queryTrigrams = buildTrigrams(trimmedQuery);

    for (const doc of filtered) {
      let fallbackScore = 0;
      const matchedFields: string[] = [];

      const checks: Array<{ field: string; text: string; weight: number }> = [
        { field: "name", text: doc.name, weight: FIELD_WEIGHTS.name },
        { field: "tags", text: doc.tags.join(" "), weight: FIELD_WEIGHTS.tagsTriggers },
        { field: "triggers", text: doc.triggers.join(" "), weight: FIELD_WEIGHTS.tagsTriggers },
        { field: "description", text: doc.description, weight: FIELD_WEIGHTS.description },
        { field: "headings", text: doc.headings.join(" "), weight: FIELD_WEIGHTS.headings },
        { field: "resources", text: doc.resourceFilenames.join(" "), weight: FIELD_WEIGHTS.resources },
        { field: "body", text: doc.body, weight: FIELD_WEIGHTS.body },
      ];

      for (const check of checks) {
        const s = trigramOrSubstringScore(trimmedQuery, queryTrigrams, check.text) * check.weight;
        if (s > 0) {
          fallbackScore += s;
          matchedFields.push(check.field);
        }
      }

      if (fallbackScore > 0) {
        hits.push({
          name: doc.name,
          description: doc.description,
          tags: doc.tags,
          skillDir: doc.skillDir,
          linkedIn: doc.linkedIn,
          resources: doc.resourceFilenames,
          score: Math.round(fallbackScore * 10000) / 10000,
          matchedFields,
        });
      }
    }
  }

  hits.sort((a, b) => {
    if (b.score !== a.score) {
      return b.score - a.score;
    }
    return a.name.localeCompare(b.name);
  });

  return hits.slice(0, limit);
}

/**
 * Loads (or builds/reuses) the skill index cache and executes a search query.
 */
export function searchSkills(
  paths: AnycliPaths,
  roots: string[],
  query: string,
  opts?: SearchSkillsOptions,
): SkillSearchHit[] {
  const index = loadOrBuildSkillIndex(paths, roots, {
    cwd: opts?.cwd,
    forceRebuild: opts?.forceRebuild,
  });
  return searchSkillDocuments(index.documents, query, opts);
}
