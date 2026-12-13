import type { CachedTool, ToolCatalogIndex, ToolSearchHit } from "../types/mcp.js";

export interface SearchToolsOptions {
  server?: string;
  limit?: number;
}

interface ExtractedFields {
  server: string;
  toolName: string;
  description: string;
  propNames: string;
  propDescriptions: string;
}

interface IndexedDocument {
  ref: string;
  server: string;
  tool: CachedTool;
  requiredParams: string[];
  tf: Map<string, number>;
  length: number;
  allTokens: string[];
  rawNameLower: string;
  rawRefLower: string;
}

const WEIGHTS = {
  toolName: 4.0,
  serverName: 2.5,
  propName: 2.0,
  description: 1.5,
  propDescription: 1.0,
} as const;

const BM25_K1 = 1.2;
const BM25_B = 0.75;
const FUZZY_THRESHOLD = 0.62;

/**
 * Splits identifiers and prose into normalized lowercase search tokens,
 * decomposing camelCase, PascalCase, snake_case, kebab-case, and dot/slash paths.
 */
export function tokenizeSearchText(text: string): string[] {
  if (!text) return [];
  const camelSplit = text
    .replace(/([a-z0-9])([A-Z])/g, "$1 $2")
    .replace(/([A-Z]+)([A-Z][a-z])/g, "$1 $2");
  const rawParts = camelSplit.toLowerCase().split(/[^a-z0-9]+/);
  const tokens: string[] = [];
  for (const part of rawParts) {
    if (part.length > 0) {
      tokens.push(part);
    }
  }
  return tokens;
}

function collectSchemaProperties(
  schema: Record<string, unknown> | undefined,
  names: string[],
  descriptions: string[],
  depth = 0,
): void {
  if (!schema || typeof schema !== "object" || depth > 4) {
    return;
  }

  const properties = schema.properties;
  if (properties && typeof properties === "object" && !Array.isArray(properties)) {
    for (const [propName, propVal] of Object.entries(properties as Record<string, unknown>)) {
      names.push(propName);
      if (propVal && typeof propVal === "object" && !Array.isArray(propVal)) {
        const propObj = propVal as Record<string, unknown>;
        if (typeof propObj.description === "string") {
          descriptions.push(propObj.description);
        }
        if (typeof propObj.title === "string") {
          names.push(propObj.title);
        }
        collectSchemaProperties(propObj, names, descriptions, depth + 1);
      }
    }
  }

  const items = schema.items;
  if (items && typeof items === "object" && !Array.isArray(items)) {
    collectSchemaProperties(items as Record<string, unknown>, names, descriptions, depth + 1);
  }
}

function extractFields(server: string, tool: CachedTool): ExtractedFields {
  const propNames: string[] = [];
  const propDescriptions: string[] = [];
  collectSchemaProperties(tool.inputSchema, propNames, propDescriptions);

  return {
    server,
    toolName: tool.name,
    description: tool.description ?? "",
    propNames: propNames.join(" "),
    propDescriptions: propDescriptions.join(" "),
  };
}

function addWeightedTokens(
  tf: Map<string, number>,
  allTokens: Set<string>,
  text: string,
  weight: number,
): number {
  const tokens = tokenizeSearchText(text);
  for (const token of tokens) {
    tf.set(token, (tf.get(token) ?? 0) + weight);
    allTokens.add(token);
  }
  return tokens.length * weight;
}

function buildDocument(server: string, tool: CachedTool): IndexedDocument {
  const fields = extractFields(server, tool);
  const tf = new Map<string, number>();
  const uniqueTokens = new Set<string>();

  let length = 0;
  length += addWeightedTokens(tf, uniqueTokens, fields.toolName, WEIGHTS.toolName);
  length += addWeightedTokens(tf, uniqueTokens, fields.server, WEIGHTS.serverName);
  length += addWeightedTokens(tf, uniqueTokens, fields.propNames, WEIGHTS.propName);
  length += addWeightedTokens(tf, uniqueTokens, fields.description, WEIGHTS.description);
  length += addWeightedTokens(tf, uniqueTokens, fields.propDescriptions, WEIGHTS.propDescription);

  const requiredRaw = tool.inputSchema?.required;
  const requiredParams = Array.isArray(requiredRaw)
    ? requiredRaw.filter((item): item is string => typeof item === "string")
    : [];

  return {
    ref: `${server}/${tool.name}`,
    server,
    tool,
    requiredParams,
    tf,
    length: Math.max(length, 1),
    allTokens: Array.from(uniqueTokens),
    rawNameLower: tool.name.toLowerCase(),
    rawRefLower: `${server}/${tool.name}`.toLowerCase(),
  };
}

function levenshteinDistance(a: string, b: string): number {
  if (a === b) return 0;
  if (a.length === 0) return b.length;
  if (b.length === 0) return a.length;

  const prev = new Array<number>(b.length + 1);
  const curr = new Array<number>(b.length + 1);

  for (let j = 0; j <= b.length; j += 1) {
    prev[j] = j;
  }

  for (let i = 1; i <= a.length; i += 1) {
    curr[0] = i;
    const charA = a[i - 1];
    for (let j = 1; j <= b.length; j += 1) {
      const charB = b[j - 1];
      const cost = charA === charB ? 0 : 1;
      const deletion = (prev[j] ?? 0) + 1;
      const insertion = (curr[j - 1] ?? 0) + 1;
      const substitution = (prev[j - 1] ?? 0) + cost;
      curr[j] = Math.min(deletion, insertion, substitution);
    }
    for (let j = 0; j <= b.length; j += 1) {
      prev[j] = curr[j] ?? 0;
    }
  }

  return prev[b.length] ?? 0;
}

function tokenSimilarity(queryToken: string, docToken: string): number {
  if (queryToken === docToken) return 1;
  if (docToken.startsWith(queryToken) && queryToken.length >= 2) {
    return 0.85 + 0.1 * (queryToken.length / docToken.length);
  }
  if (docToken.includes(queryToken) && queryToken.length >= 3) {
    return 0.78;
  }
  const maxLen = Math.max(queryToken.length, docToken.length);
  if (maxLen < 3) return 0;
  const dist = levenshteinDistance(queryToken, docToken);
  return 1 - dist / maxLen;
}

/**
 * Searches cached tools using weighted BM25 scoring with a fuzzy similarity fallback.
 */
export function searchTools(
  catalog: ToolCatalogIndex,
  query: string,
  opts: SearchToolsOptions = {},
): ToolSearchHit[] {
  const limit = opts.limit !== undefined && opts.limit > 0 ? opts.limit : 20;
  const serverFilter = opts.server;

  const docs: IndexedDocument[] = [];
  const serverNames = serverFilter
    ? Object.prototype.hasOwnProperty.call(catalog.servers, serverFilter)
      ? [serverFilter]
      : []
    : Object.keys(catalog.servers).sort();

  for (const serverName of serverNames) {
    const snapshot = catalog.servers[serverName];
    if (!snapshot) continue;
    for (const tool of snapshot.tools) {
      docs.push(buildDocument(serverName, tool));
    }
  }

  if (docs.length === 0) {
    return [];
  }

  const trimmedQuery = query.trim();
  if (!trimmedQuery) {
    return docs.slice(0, limit).map((doc) => ({
      ref: doc.ref,
      server: doc.server,
      tool: doc.tool.name,
      description: doc.tool.description ?? "",
      requiredParams: doc.requiredParams,
      score: 1,
    }));
  }

  const queryTokens = tokenizeSearchText(trimmedQuery);
  if (queryTokens.length === 0) {
    return [];
  }

  const uniqueQueryTokens = Array.from(new Set(queryTokens));
  const numDocs = docs.length;
  const avgDocLength =
    docs.reduce((sum, doc) => sum + doc.length, 0) / numDocs;

  const docFreq = new Map<string, number>();
  for (const token of uniqueQueryTokens) {
    let count = 0;
    for (const doc of docs) {
      if ((doc.tf.get(token) ?? 0) > 0) {
        count += 1;
      }
    }
    docFreq.set(token, count);
  }

  const lowerQuery = trimmedQuery.toLowerCase();
  const scored: Array<{ doc: IndexedDocument; score: number }> = [];

  for (const doc of docs) {
    let score = 0;

    for (const token of uniqueQueryTokens) {
      const tf = doc.tf.get(token) ?? 0;
      if (tf <= 0) continue;

      const df = docFreq.get(token) ?? 0;
      const idf = Math.log(1 + (numDocs - df + 0.5) / (df + 0.5));
      const norm = tf * (BM25_K1 + 1) / (tf + BM25_K1 * (1 - BM25_B + BM25_B * (doc.length / avgDocLength)));
      score += idf * norm;
    }

    if (doc.rawRefLower === lowerQuery || doc.rawNameLower === lowerQuery) {
      score += 5;
    } else if (doc.rawNameLower.includes(lowerQuery)) {
      score += 2;
    }

    if (score > 0) {
      scored.push({ doc, score });
    }
  }

  // Fuzzy fallback when BM25 found no exact token matches
  if (scored.length === 0) {
    for (const doc of docs) {
      let fuzzySum = 0;
      let matchedTokens = 0;

      for (const qToken of uniqueQueryTokens) {
        let bestSim = 0;
        for (const docToken of doc.allTokens) {
          const sim = tokenSimilarity(qToken, docToken);
          if (sim > bestSim) {
            bestSim = sim;
          }
        }
        if (bestSim >= FUZZY_THRESHOLD) {
          matchedTokens += 1;
          fuzzySum += bestSim;
        }
      }

      if (matchedTokens > 0) {
        const coverage = matchedTokens / uniqueQueryTokens.length;
        const score = (fuzzySum / uniqueQueryTokens.length) * (0.5 + 0.5 * coverage);
        scored.push({ doc, score });
      }
    }
  }

  scored.sort((a, b) => {
    if (b.score !== a.score) {
      return b.score - a.score;
    }
    return a.doc.ref.localeCompare(b.doc.ref);
  });

  return scored.slice(0, limit).map(({ doc, score }) => ({
    ref: doc.ref,
    server: doc.server,
    tool: doc.tool.name,
    description: doc.tool.description ?? "",
    requiredParams: doc.requiredParams,
    score: Number(score.toFixed(4)),
  }));
}
