import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { AnycliError } from "../core/errors.js";
import { expandTilde } from "../core/paths.js";
import type { McpAuthConfig, McpServerConfig } from "../types/mcp.js";

export type KnownImportSource =
  | "claude-desktop"
  | "claude-code"
  | "claude"
  | "codex"
  | "cursor"
  | "gemini";

export interface ImportResult {
  source: string;
  filePath: string;
  servers: McpServerConfig[];
}

function getClaudeDesktopConfigPath(): string {
  const home = os.homedir();
  if (process.platform === "darwin") {
    return path.join(home, "Library", "Application Support", "Claude", "claude_desktop_config.json");
  }
  if (process.platform === "win32") {
    const appData = process.env.APPDATA || path.join(home, "AppData", "Roaming");
    return path.join(appData, "Claude", "claude_desktop_config.json");
  }
  return path.join(home, ".config", "Claude", "claude_desktop_config.json");
}

export function resolveImportSourcePath(source: string): string {
  const home = os.homedir();
  switch (source) {
    case "claude-desktop":
      return getClaudeDesktopConfigPath();
    case "claude-code":
      return path.join(home, ".claude.json");
    case "claude": {
      const codePath = path.join(home, ".claude.json");
      if (fs.existsSync(codePath)) {
        return codePath;
      }
      return getClaudeDesktopConfigPath();
    }
    case "codex":
      return path.join(home, ".codex", "config.toml");
    case "cursor":
      return path.join(home, ".cursor", "mcp.json");
    case "gemini":
      return path.join(home, ".gemini", "settings.json");
    default:
      return path.resolve(expandTilde(source));
  }
}

function coerceStringRecord(val: unknown): Record<string, string> | undefined {
  if (!val || typeof val !== "object" || Array.isArray(val)) {
    return undefined;
  }
  const out: Record<string, string> = {};
  for (const [k, v] of Object.entries(val as Record<string, unknown>)) {
    if (v !== undefined && v !== null) {
      out[k] = String(v);
    }
  }
  return Object.keys(out).length > 0 ? out : undefined;
}

function extractBearerFromHeaders(headers: Record<string, string> | undefined): {
  remainingHeaders: Record<string, string> | undefined;
  bearerToken: string | undefined;
} {
  if (!headers) {
    return { remainingHeaders: undefined, bearerToken: undefined };
  }
  const remaining: Record<string, string> = {};
  let bearerToken: string | undefined;

  for (const [key, value] of Object.entries(headers)) {
    if (key.toLowerCase() === "authorization") {
      const match = /^Bearer\s+(.+)$/i.exec(value.trim());
      if (match && match[1]) {
        bearerToken = match[1].trim();
        continue;
      }
    }
    remaining[key] = value;
  }

  return {
    remainingHeaders: Object.keys(remaining).length > 0 ? remaining : undefined,
    bearerToken,
  };
}

function buildRemoteAuth(
  entry: Record<string, unknown>,
  extractedBearerToken?: string,
): McpAuthConfig {
  const rawAuth = entry.auth;
  if (rawAuth && typeof rawAuth === "object" && !Array.isArray(rawAuth)) {
    const authObj = rawAuth as Record<string, unknown>;
    if (authObj.type === "oauth") {
      return {
        type: "oauth",
        ...(typeof authObj.clientId === "string" ? { clientId: authObj.clientId } : {}),
        ...(typeof authObj.clientSecret === "string" ? { clientSecret: authObj.clientSecret } : {}),
        ...(Array.isArray(authObj.scopes)
          ? { scopes: authObj.scopes.filter((s): s is string => typeof s === "string") }
          : {}),
        ...(typeof authObj.callbackPort === "number" ? { callbackPort: authObj.callbackPort } : {}),
      };
    }
    if (authObj.type === "bearer") {
      return {
        type: "bearer",
        ...(typeof authObj.token === "string" ? { token: authObj.token } : {}),
        ...(typeof authObj.tokenEnv === "string" ? { tokenEnv: authObj.tokenEnv } : {}),
      };
    }
  }

  if (typeof entry.bearer_token_env_var === "string" && entry.bearer_token_env_var.trim()) {
    return {
      type: "bearer",
      tokenEnv: entry.bearer_token_env_var.trim(),
    };
  }

  if (extractedBearerToken) {
    return {
      type: "bearer",
      token: extractedBearerToken,
    };
  }

  return { type: "none" };
}

function parseServerEntry(
  name: string,
  rawEntry: unknown,
  now: string,
): McpServerConfig | undefined {
  if (!rawEntry || typeof rawEntry !== "object" || Array.isArray(rawEntry)) {
    return undefined;
  }
  const entry = rawEntry as Record<string, unknown>;
  const enabled =
    typeof entry.enabled === "boolean"
      ? entry.enabled
      : typeof entry.disabled === "boolean"
        ? !entry.disabled
        : true;
  const description = typeof entry.description === "string" ? entry.description : undefined;
  const tags = Array.isArray(entry.tags)
    ? entry.tags.filter((t): t is string => typeof t === "string")
    : undefined;
  const timeoutMs =
    typeof entry.timeoutMs === "number" && entry.timeoutMs > 0
      ? Math.round(entry.timeoutMs)
      : typeof entry.tool_timeout_sec === "number" && entry.tool_timeout_sec > 0
        ? Math.round(entry.tool_timeout_sec * 1000)
        : undefined;

  if (typeof entry.command === "string" && entry.command.trim()) {
    const args = Array.isArray(entry.args)
      ? entry.args.map((a) => String(a))
      : undefined;
    const env = coerceStringRecord(entry.env);
    const cwd = typeof entry.cwd === "string" && entry.cwd.trim() ? entry.cwd : undefined;

    return {
      name,
      transport: "stdio",
      enabled,
      ...(description ? { description } : {}),
      ...(tags && tags.length > 0 ? { tags } : {}),
      command: entry.command.trim(),
      ...(args && args.length > 0 ? { args } : {}),
      ...(env ? { env } : {}),
      ...(cwd ? { cwd } : {}),
      auth: { type: "none" },
      ...(timeoutMs ? { timeoutMs } : {}),
      createdAt: now,
      updatedAt: now,
    };
  }

  if (typeof entry.url === "string" && entry.url.trim()) {
    const rawType =
      typeof entry.type === "string"
        ? entry.type.toLowerCase()
        : typeof entry.transport === "string"
          ? entry.transport.toLowerCase()
          : "";
    const transport: "http" | "sse" = rawType === "sse" ? "sse" : "http";

    const rawHeaders =
      coerceStringRecord(entry.headers) ?? coerceStringRecord(entry.http_headers);
    const { remainingHeaders, bearerToken } = extractBearerFromHeaders(rawHeaders);
    const headerEnv =
      coerceStringRecord(entry.headerEnv) ?? coerceStringRecord(entry.env_http_headers);
    const auth = buildRemoteAuth(entry, bearerToken);

    return {
      name,
      transport,
      enabled,
      ...(description ? { description } : {}),
      ...(tags && tags.length > 0 ? { tags } : {}),
      url: entry.url.trim(),
      ...(remainingHeaders ? { headers: remainingHeaders } : {}),
      ...(headerEnv ? { headerEnv } : {}),
      auth,
      ...(timeoutMs ? { timeoutMs } : {}),
      createdAt: now,
      updatedAt: now,
    };
  }

  return undefined;
}

/**
 * Parses MCP server definitions from Claude Desktop, Claude Code, Cursor, Gemini, or generic JSON configs.
 */
export function parseJsonMcpServers(raw: unknown): McpServerConfig[] {
  if (!raw || typeof raw !== "object" || Array.isArray(raw)) {
    throw new AnycliError("VALIDATION_ERROR", "Expected a JSON object for MCP configuration import");
  }

  const root = raw as Record<string, unknown>;
  let serverMap: Record<string, unknown> | undefined;

  if (root.mcpServers && typeof root.mcpServers === "object" && !Array.isArray(root.mcpServers)) {
    serverMap = root.mcpServers as Record<string, unknown>;
  } else if (root.servers && typeof root.servers === "object" && !Array.isArray(root.servers)) {
    serverMap = root.servers as Record<string, unknown>;
  } else {
    // Allow direct { "<name>": { command | url } } JSON map
    const candidateEntries = Object.entries(root).filter(
      ([, v]) =>
        v &&
        typeof v === "object" &&
        !Array.isArray(v) &&
        ("command" in v || "url" in v),
    );
    if (candidateEntries.length > 0) {
      serverMap = Object.fromEntries(candidateEntries);
    }
  }

  if (!serverMap) {
    return [];
  }

  const now = new Date().toISOString();
  const parsed: McpServerConfig[] = [];

  for (const [name, entry] of Object.entries(serverMap)) {
    if (!name.trim()) continue;
    const config = parseServerEntry(name.trim(), entry, now);
    if (config) {
      parsed.push(config);
    }
  }

  return parsed.sort((a, b) => a.name.localeCompare(b.name));
}

function stripTomlComment(line: string): string {
  let inDouble = false;
  let inSingle = false;
  let escaped = false;

  for (let i = 0; i < line.length; i += 1) {
    const ch = line[i];
    if (escaped) {
      escaped = false;
      continue;
    }
    if (inDouble) {
      if (ch === "\\") {
        escaped = true;
      } else if (ch === "\"") {
        inDouble = false;
      }
      continue;
    }
    if (inSingle) {
      if (ch === "'") {
        inSingle = false;
      }
      continue;
    }
    if (ch === "\"") {
      inDouble = true;
    } else if (ch === "'") {
      inSingle = true;
    } else if (ch === "#") {
      return line.slice(0, i);
    }
  }

  return line;
}

function parseTomlKeyParts(headerContent: string): string[] {
  const parts: string[] = [];
  let i = 0;
  const len = headerContent.length;

  while (i < len) {
    while (i < len && (headerContent[i] === " " || headerContent[i] === "\t" || headerContent[i] === ".")) {
      i += 1;
    }
    if (i >= len) break;

    const ch = headerContent[i];
    if (ch === "\"" || ch === "'") {
      const quote = ch;
      i += 1;
      let val = "";
      while (i < len && headerContent[i] !== quote) {
        if (quote === "\"" && headerContent[i] === "\\" && i + 1 < len) {
          i += 1;
          val += headerContent[i];
        } else {
          val += headerContent[i];
        }
        i += 1;
      }
      i += 1;
      parts.push(val);
    } else {
      let val = "";
      while (i < len && headerContent[i] !== "." && headerContent[i] !== " " && headerContent[i] !== "\t") {
        val += headerContent[i];
        i += 1;
      }
      if (val) {
        parts.push(val);
      }
    }
  }

  return parts;
}

function hasBalancedDelimiters(expr: string): boolean {
  let depthSquare = 0;
  let depthCurly = 0;
  let inDouble = false;
  let inSingle = false;
  let escaped = false;

  for (let i = 0; i < expr.length; i += 1) {
    const ch = expr[i];
    if (escaped) {
      escaped = false;
      continue;
    }
    if (inDouble) {
      if (ch === "\\") escaped = true;
      else if (ch === "\"") inDouble = false;
      continue;
    }
    if (inSingle) {
      if (ch === "'") inSingle = false;
      continue;
    }
    if (ch === "\"") inDouble = true;
    else if (ch === "'") inSingle = true;
    else if (ch === "[") depthSquare += 1;
    else if (ch === "]") depthSquare -= 1;
    else if (ch === "{") depthCurly += 1;
    else if (ch === "}") depthCurly -= 1;
  }

  return !inDouble && !inSingle && depthSquare <= 0 && depthCurly <= 0;
}

function splitTopLevelCommas(content: string): string[] {
  const parts: string[] = [];
  let current = "";
  let depthSquare = 0;
  let depthCurly = 0;
  let inDouble = false;
  let inSingle = false;
  let escaped = false;

  for (let i = 0; i < content.length; i += 1) {
    const ch = content[i];
    if (escaped) {
      current += ch;
      escaped = false;
      continue;
    }
    if (inDouble) {
      current += ch;
      if (ch === "\\") escaped = true;
      else if (ch === "\"") inDouble = false;
      continue;
    }
    if (inSingle) {
      current += ch;
      if (ch === "'") inSingle = false;
      continue;
    }
    if (ch === "\"") {
      inDouble = true;
      current += ch;
    } else if (ch === "'") {
      inSingle = true;
      current += ch;
    } else if (ch === "[") {
      depthSquare += 1;
      current += ch;
    } else if (ch === "]") {
      depthSquare -= 1;
      current += ch;
    } else if (ch === "{") {
      depthCurly += 1;
      current += ch;
    } else if (ch === "}") {
      depthCurly -= 1;
      current += ch;
    } else if (ch === "," && depthSquare === 0 && depthCurly === 0) {
      if (current.trim()) parts.push(current.trim());
      current = "";
    } else {
      current += ch;
    }
  }

  if (current.trim()) {
    parts.push(current.trim());
  }

  return parts;
}

function parseTomlValue(rawValue: string): unknown {
  const val = rawValue.trim();
  if (!val) return "";

  if (val === "true") return true;
  if (val === "false") return false;

  if (/^-?\d+(?:\.\d+)?$/.test(val)) {
    return Number(val);
  }

  if (val.startsWith("\"") && val.endsWith("\"") && val.length >= 2) {
    try {
      return JSON.parse(val) as string;
    } catch {
      return val.slice(1, -1);
    }
  }

  if (val.startsWith("'") && val.endsWith("'") && val.length >= 2) {
    return val.slice(1, -1);
  }

  if (val.startsWith("[") && val.endsWith("]")) {
    const inner = val.slice(1, -1).trim();
    if (!inner) return [];
    return splitTopLevelCommas(inner).map((item) => parseTomlValue(item));
  }

  if (val.startsWith("{") && val.endsWith("}")) {
    const inner = val.slice(1, -1).trim();
    const obj: Record<string, unknown> = {};
    if (!inner) return obj;
    for (const pair of splitTopLevelCommas(inner)) {
      const eqIdx = pair.indexOf("=");
      if (eqIdx === -1) continue;
      const keyParts = parseTomlKeyParts(pair.slice(0, eqIdx).trim());
      const key = keyParts[0];
      if (key) {
        obj[key] = parseTomlValue(pair.slice(eqIdx + 1));
      }
    }
    return obj;
  }

  return val;
}

/**
 * Parses `[mcp_servers.<name>]` sections from an OpenAI Codex `config.toml` string.
 */
export function parseCodexTomlMcpServers(tomlContent: string): McpServerConfig[] {
  const servers: Record<string, Record<string, unknown>> = {};
  const lines = tomlContent.split(/\r?\n/);

  let currentServer: string | undefined;
  let currentSubtable: string | undefined;

  for (let i = 0; i < lines.length; i += 1) {
    const cleaned = stripTomlComment(lines[i] ?? "").trim();
    if (!cleaned) continue;

    // Table header
    if (cleaned.startsWith("[") && cleaned.endsWith("]") && !cleaned.startsWith("[[")) {
      const parts = parseTomlKeyParts(cleaned.slice(1, -1));
      if (parts[0] === "mcp_servers" && parts[1]) {
        currentServer = parts[1];
        currentSubtable = parts[2];
        const serverObj = (servers[currentServer] ??= {});
        if (currentSubtable && !serverObj[currentSubtable]) {
          serverObj[currentSubtable] = {};
        }
      } else {
        currentServer = undefined;
        currentSubtable = undefined;
      }
      continue;
    }

    if (!currentServer) continue;

    const eqIdx = cleaned.indexOf("=");
    if (eqIdx === -1) continue;

    const keyParts = parseTomlKeyParts(cleaned.slice(0, eqIdx).trim());
    const key = keyParts[0];
    if (!key) continue;

    let rawExpr = cleaned.slice(eqIdx + 1).trim();
    while (!hasBalancedDelimiters(rawExpr) && i + 1 < lines.length) {
      i += 1;
      const nextLine = stripTomlComment(lines[i] ?? "").trim();
      if (nextLine) {
        rawExpr += ` ${nextLine}`;
      }
    }

    const parsedVal = parseTomlValue(rawExpr);
    const serverObj = servers[currentServer]!;

    if (currentSubtable) {
      const subObj = (serverObj[currentSubtable] ?? {}) as Record<string, unknown>;
      subObj[key] = parsedVal;
      serverObj[currentSubtable] = subObj;
    } else if (keyParts.length > 1) {
      // Handle dotted keys like `env.FOO = "bar"`
      let target = serverObj;
      for (let p = 0; p < keyParts.length - 1; p += 1) {
        const segment = keyParts[p]!;
        if (!target[segment] || typeof target[segment] !== "object") {
          target[segment] = {};
        }
        target = target[segment] as Record<string, unknown>;
      }
      const leaf = keyParts[keyParts.length - 1]!;
      target[leaf] = parsedVal;
    } else {
      serverObj[key] = parsedVal;
    }
  }

  const now = new Date().toISOString();
  const result: McpServerConfig[] = [];

  for (const [name, entry] of Object.entries(servers)) {
    const config = parseServerEntry(name, entry, now);
    if (config) {
      result.push(config);
    }
  }

  return result.sort((a, b) => a.name.localeCompare(b.name));
}

/**
 * Imports MCP server definitions from a supported agent config name or a file path.
 */
export function importMcpServersFromSource(
  source: string,
  opts?: { filePath?: string },
): ImportResult {
  const filePath = opts?.filePath ? path.resolve(expandTilde(opts.filePath)) : resolveImportSourcePath(source);

  if (!fs.existsSync(filePath)) {
    throw new AnycliError("NOT_FOUND", `Configuration file for "${source}" not found at ${filePath}`, {
      hint: "Verify the application config exists or pass a file path directly.",
      details: { source, filePath },
    });
  }

  let content: string;
  try {
    content = fs.readFileSync(filePath, "utf8");
  } catch (err) {
    throw new AnycliError("IO_ERROR", `Failed to read ${filePath}: ${(err as Error).message}`, {
      cause: err,
    });
  }

  const isToml = source === "codex" || filePath.toLowerCase().endsWith(".toml");
  if (isToml) {
    return {
      source,
      filePath,
      servers: parseCodexTomlMcpServers(content),
    };
  }

  let parsedJson: unknown;
  try {
    parsedJson = JSON.parse(content) as unknown;
  } catch (err) {
    throw new AnycliError("VALIDATION_ERROR", `Invalid JSON in ${filePath}: ${(err as Error).message}`, {
      cause: err,
    });
  }

  const servers = parseJsonMcpServers(parsedJson);

  return {
    source,
    filePath,
    servers,
  };
}
