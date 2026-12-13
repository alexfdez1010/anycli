import crypto from "node:crypto";
import fs from "node:fs";
import path from "node:path";
import type { Client } from "@modelcontextprotocol/sdk/client/index.js";
import { McpError, ErrorCode as McpErrorCode } from "@modelcontextprotocol/sdk/types.js";
import { AnycliError, toAnycliError } from "../core/errors.js";
import { ensureDirSecure, type AnycliPaths } from "../core/paths.js";
import type {
  CachedPrompt,
  CachedResource,
  CachedTool,
  McpServerConfig,
  ServerCatalogSnapshot,
  ToolCatalogIndex,
} from "../types/mcp.js";
import { withMcpClient, type McpClientDeps } from "./client.js";

const CATALOG_VERSION = 1;
const MAX_PAGINATION_PAGES = 100;

export interface SyncAllServerError {
  server: string;
  code: string;
  message: string;
  hint?: string;
}

export interface SyncAllResult {
  updatedAt: string;
  synced: ServerCatalogSnapshot[];
  errors: SyncAllServerError[];
}

function emptyCatalog(): ToolCatalogIndex {
  return {
    version: CATALOG_VERSION,
    updatedAt: new Date(0).toISOString(),
    servers: {},
  };
}

function isUnsupportedCapabilityError(err: unknown): boolean {
  if (err instanceof McpError) {
    return (
      err.code === McpErrorCode.MethodNotFound ||
      err.code === McpErrorCode.InvalidRequest
    );
  }
  if (err instanceof Error) {
    return (
      /does not support/i.test(err.message) ||
      /method not found/i.test(err.message) ||
      /-32601/.test(err.message)
    );
  }
  return false;
}

async function fetchAllTools(client: Client): Promise<CachedTool[]> {
  const tools: CachedTool[] = [];
  let cursor: string | undefined;

  for (let page = 0; page < MAX_PAGINATION_PAGES; page += 1) {
    const res = await client.listTools(cursor ? { cursor } : undefined);
    for (const tool of res.tools) {
      tools.push({
        name: tool.name,
        ...(tool.description !== undefined ? { description: tool.description } : {}),
        inputSchema: (tool.inputSchema ?? { type: "object" }) as Record<string, unknown>,
        ...(tool.annotations !== undefined
          ? { annotations: tool.annotations as Record<string, unknown> }
          : {}),
      });
    }
    if (!res.nextCursor) {
      break;
    }
    cursor = res.nextCursor;
  }

  return tools;
}

async function fetchAllResources(client: Client): Promise<CachedResource[]> {
  const caps = client.getServerCapabilities();
  if (caps && !caps.resources) {
    return [];
  }

  const resources: CachedResource[] = [];
  let cursor: string | undefined;

  try {
    for (let page = 0; page < MAX_PAGINATION_PAGES; page += 1) {
      const res = await client.listResources(cursor ? { cursor } : undefined);
      for (const resource of res.resources) {
        resources.push({
          uri: resource.uri,
          ...(resource.name !== undefined ? { name: resource.name } : {}),
          ...(resource.description !== undefined
            ? { description: resource.description }
            : {}),
          ...(resource.mimeType !== undefined ? { mimeType: resource.mimeType } : {}),
        });
      }
      if (!res.nextCursor) {
        break;
      }
      cursor = res.nextCursor;
    }
  } catch (err) {
    if (isUnsupportedCapabilityError(err)) {
      return [];
    }
    throw err;
  }

  return resources;
}

async function fetchAllPrompts(client: Client): Promise<CachedPrompt[]> {
  const caps = client.getServerCapabilities();
  if (caps && !caps.prompts) {
    return [];
  }

  const prompts: CachedPrompt[] = [];
  let cursor: string | undefined;

  try {
    for (let page = 0; page < MAX_PAGINATION_PAGES; page += 1) {
      const res = await client.listPrompts(cursor ? { cursor } : undefined);
      for (const prompt of res.prompts) {
        prompts.push({
          name: prompt.name,
          ...(prompt.description !== undefined ? { description: prompt.description } : {}),
          ...(prompt.arguments !== undefined
            ? {
                arguments: prompt.arguments.map((arg) => ({
                  name: arg.name,
                  ...(arg.description !== undefined ? { description: arg.description } : {}),
                  ...(arg.required !== undefined ? { required: arg.required } : {}),
                })),
              }
            : {}),
        });
      }
      if (!res.nextCursor) {
        break;
      }
      cursor = res.nextCursor;
    }
  } catch (err) {
    if (isUnsupportedCapabilityError(err)) {
      return [];
    }
    throw err;
  }

  return prompts;
}

async function fetchServerSnapshot(
  server: McpServerConfig,
  deps: McpClientDeps,
): Promise<ServerCatalogSnapshot> {
  return withMcpClient(server, deps, async (client) => {
    const tools = await fetchAllTools(client);
    const resources = await fetchAllResources(client);
    const prompts = await fetchAllPrompts(client);
    const serverVersion = client.getServerVersion();

    return {
      serverName: server.name,
      transport: server.transport,
      syncedAt: new Date().toISOString(),
      ...(serverVersion
        ? {
            serverInfo: {
              ...(serverVersion.name !== undefined ? { name: serverVersion.name } : {}),
              ...(serverVersion.version !== undefined ? { version: serverVersion.version } : {}),
            },
          }
        : {}),
      tools,
      resources,
      prompts,
    };
  });
}

export function parseToolRef(ref: string): { server: string; tool: string } {
  const slashIdx = ref.indexOf("/");
  if (slashIdx <= 0 || slashIdx === ref.length - 1) {
    throw new AnycliError(
      "VALIDATION_ERROR",
      `Invalid tool reference "${ref}". Expected "<server>/<tool>"`,
    );
  }
  return {
    server: ref.slice(0, slashIdx),
    tool: ref.slice(slashIdx + 1),
  };
}

/**
 * Manages the local cached index of tools, resources, and prompts across MCP servers.
 */
export class ToolCatalog {
  constructor(private readonly paths: AnycliPaths) {}

  load(): ToolCatalogIndex {
    if (!fs.existsSync(this.paths.toolsCacheFile)) {
      return emptyCatalog();
    }

    try {
      const raw = JSON.parse(fs.readFileSync(this.paths.toolsCacheFile, "utf8")) as Partial<ToolCatalogIndex>;
      if (!raw || typeof raw !== "object" || typeof raw.servers !== "object" || raw.servers === null) {
        return emptyCatalog();
      }
      return {
        version: typeof raw.version === "number" ? raw.version : CATALOG_VERSION,
        updatedAt: typeof raw.updatedAt === "string" ? raw.updatedAt : new Date(0).toISOString(),
        servers: raw.servers,
      };
    } catch (err) {
      throw new AnycliError(
        "IO_ERROR",
        `Failed to read tool catalog at ${this.paths.toolsCacheFile}: ${(err as Error).message}`,
        { cause: err },
      );
    }
  }

  save(index: ToolCatalogIndex): void {
    ensureDirSecure(path.dirname(this.paths.toolsCacheFile));
    const tmp = `${this.paths.toolsCacheFile}.tmp.${process.pid}.${crypto.randomBytes(4).toString("hex")}`;
    fs.writeFileSync(tmp, `${JSON.stringify(index, null, 2)}\n`, { mode: 0o600 });
    fs.renameSync(tmp, this.paths.toolsCacheFile);
  }

  getServer(serverName: string): ServerCatalogSnapshot | undefined {
    return this.load().servers[serverName];
  }

  removeServer(serverName: string): boolean {
    const index = this.load();
    if (!Object.prototype.hasOwnProperty.call(index.servers, serverName)) {
      return false;
    }
    delete index.servers[serverName];
    index.updatedAt = new Date().toISOString();
    this.save(index);
    return true;
  }

  listTools(serverName?: string): Array<{ ref: string; server: string; tool: CachedTool }> {
    const index = this.load();
    const results: Array<{ ref: string; server: string; tool: CachedTool }> = [];
    const serverNames = serverName
      ? Object.prototype.hasOwnProperty.call(index.servers, serverName)
        ? [serverName]
        : []
      : Object.keys(index.servers).sort();

    for (const name of serverNames) {
      const snapshot = index.servers[name];
      if (!snapshot) continue;
      for (const tool of snapshot.tools) {
        results.push({
          ref: `${name}/${tool.name}`,
          server: name,
          tool,
        });
      }
    }

    return results;
  }

  getTool(
    refOrServer: string,
    maybeTool?: string,
  ): { ref: string; server: string; tool: CachedTool } | undefined {
    const { server, tool: toolName } =
      maybeTool !== undefined ? { server: refOrServer, tool: maybeTool } : parseToolRef(refOrServer);

    const snapshot = this.getServer(server);
    if (!snapshot) {
      return undefined;
    }
    const found = snapshot.tools.find((t) => t.name === toolName);
    if (!found) {
      return undefined;
    }
    return {
      ref: `${server}/${found.name}`,
      server,
      tool: found,
    };
  }

  async syncServer(
    server: McpServerConfig,
    deps: McpClientDeps,
  ): Promise<ServerCatalogSnapshot> {
    try {
      const snapshot = await fetchServerSnapshot(server, deps);
      const index = this.load();
      index.servers[server.name] = snapshot;
      index.updatedAt = snapshot.syncedAt;
      this.save(index);
      return snapshot;
    } catch (err) {
      const anyErr = toAnycliError(err);
      const index = this.load();
      const existing = index.servers[server.name];
      const now = new Date().toISOString();
      index.servers[server.name] = {
        serverName: server.name,
        transport: server.transport,
        syncedAt: existing?.syncedAt ?? now,
        ...(existing?.serverInfo ? { serverInfo: existing.serverInfo } : {}),
        tools: existing?.tools ?? [],
        resources: existing?.resources ?? [],
        prompts: existing?.prompts ?? [],
        lastError: {
          code: anyErr.code,
          message: anyErr.message,
          at: now,
        },
      };
      index.updatedAt = now;
      this.save(index);
      throw anyErr;
    }
  }

  async syncAll(
    servers: McpServerConfig[],
    deps: McpClientDeps,
    concurrency = 4,
  ): Promise<SyncAllResult> {
    const enabled = servers.filter((s) => s.enabled);
    const workerCount = Math.max(1, Math.min(concurrency, enabled.length || 1));
    const synced: ServerCatalogSnapshot[] = [];
    const errors: SyncAllServerError[] = [];

    let cursor = 0;
    const workers = Array.from({ length: workerCount }, async () => {
      while (true) {
        const idx = cursor;
        cursor += 1;
        const server = enabled[idx];
        if (!server) {
          return;
        }

        try {
          const snapshot = await fetchServerSnapshot(server, deps);
          synced.push(snapshot);
        } catch (err) {
          const anyErr = toAnycliError(err);
          errors.push({
            server: server.name,
            code: anyErr.code,
            message: anyErr.message,
            ...(anyErr.hint ? { hint: anyErr.hint } : {}),
          });
        }
      }
    });

    await Promise.all(workers);

    const index = this.load();
    const now = new Date().toISOString();

    for (const snapshot of synced) {
      index.servers[snapshot.serverName] = snapshot;
    }

    for (const err of errors) {
      const serverCfg = enabled.find((s) => s.name === err.server);
      const existing = index.servers[err.server];
      index.servers[err.server] = {
        serverName: err.server,
        transport: serverCfg?.transport ?? existing?.transport ?? "stdio",
        syncedAt: existing?.syncedAt ?? now,
        ...(existing?.serverInfo ? { serverInfo: existing.serverInfo } : {}),
        tools: existing?.tools ?? [],
        resources: existing?.resources ?? [],
        prompts: existing?.prompts ?? [],
        lastError: {
          code: err.code,
          message: err.message,
          at: now,
        },
      };
    }

    index.updatedAt = now;
    this.save(index);

    synced.sort((a, b) => a.serverName.localeCompare(b.serverName));
    errors.sort((a, b) => a.server.localeCompare(b.server));

    return {
      updatedAt: now,
      synced,
      errors,
    };
  }
}
