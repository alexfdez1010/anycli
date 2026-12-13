import fs from "node:fs";
import http from "node:http";
import os from "node:os";
import path from "node:path";
import { StreamableHTTPServerTransport } from "@modelcontextprotocol/sdk/server/streamableHttp.js";
import { afterEach, describe, expect, it } from "vitest";
import { AnycliError } from "../src/core/errors.js";
import { ensureBaseDirs, resolvePaths, type AnycliPaths } from "../src/core/paths.js";
import {
  ToolCatalog,
  parseToolRef,
  searchTools,
  withMcpClient,
} from "../src/mcp/index.js";
import type { McpServerConfig, ToolCatalogIndex } from "../src/types/mcp.js";
import { createMockMcpServer, getMockStdioCommand } from "./helpers/mock-stdio-mcp.js";

const tempDirs: string[] = [];

function makeTempPaths(): AnycliPaths {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), "anycli-mcp-client-"));
  tempDirs.push(dir);
  const paths = resolvePaths(dir);
  ensureBaseDirs(paths);
  return paths;
}

function makeMockStdioServerConfig(name = "mock-stdio", env?: Record<string, string>): McpServerConfig {
  const { command, args } = getMockStdioCommand();
  const now = new Date().toISOString();
  return {
    name,
    transport: "stdio",
    enabled: true,
    command,
    args,
    ...(env ? { env } : {}),
    auth: { type: "none" },
    timeoutMs: 15_000,
    createdAt: now,
    updatedAt: now,
  };
}

afterEach(() => {
  delete process.env.TEST_HTTP_BEARER;
  while (tempDirs.length > 0) {
    const dir = tempDirs.pop()!;
    fs.rmSync(dir, { recursive: true, force: true });
  }
});

describe("MCP stdio client, ToolCatalog, and searchTools", () => {
  it("connects to real stdio MCP server, calls tools, and reads resources/prompts", async () => {
    const paths = makeTempPaths();
    const server = makeMockStdioServerConfig("notes", { MOCK_ENV_TAG: "unit" });

    await withMcpClient(server, { paths }, async (client) => {
      const tools = await client.listTools();
      expect(tools.tools.map((t) => t.name).sort()).toEqual(["add", "echo", "search_notes"]);

      const echoRes = await client.callTool({
        name: "echo",
        arguments: { message: "hello" },
      });
      expect(echoRes.content).toEqual([{ type: "text", text: "[unit] hello" }]);

      const addRes = await client.callTool({
        name: "add",
        arguments: { a: 7, b: 35 },
      });
      expect(addRes.content).toEqual([{ type: "text", text: "42" }]);

      const resources = await client.listResources();
      expect(resources.resources.map((r) => r.uri)).toEqual(["note://welcome"]);

      const prompts = await client.listPrompts();
      expect(prompts.prompts.map((p) => p.name)).toEqual(["summarize"]);
    });
  });

  it("syncs tools, resources, and prompts into ToolCatalog and reports per-server errors in syncAll", async () => {
    const paths = makeTempPaths();
    const catalog = new ToolCatalog(paths);
    const goodServer = makeMockStdioServerConfig("notes");
    const brokenServer: McpServerConfig = {
      name: "broken",
      transport: "stdio",
      enabled: true,
      command: "nonexistent-binary-anycli-test-xyz",
      auth: { type: "none" },
      timeoutMs: 3_000,
      createdAt: new Date().toISOString(),
      updatedAt: new Date().toISOString(),
    };
    const disabledServer = {
      ...makeMockStdioServerConfig("disabled-srv"),
      enabled: false,
    };

    const summary = await catalog.syncAll([goodServer, brokenServer, disabledServer], { paths }, 2);
    expect(summary.synced).toHaveLength(1);
    expect(summary.synced[0]?.serverName).toBe("notes");
    expect(summary.synced[0]?.tools).toHaveLength(3);
    expect(summary.synced[0]?.resources).toHaveLength(1);
    expect(summary.synced[0]?.prompts).toHaveLength(1);

    expect(summary.errors).toHaveLength(1);
    expect(summary.errors[0]?.server).toBe("broken");
    expect(summary.errors[0]?.code).toBe("CONNECTION_ERROR");

    // Disabled server should not have been synced
    expect(catalog.getServer("disabled-srv")).toBeUndefined();
    expect(catalog.getServer("broken")?.lastError?.code).toBe("CONNECTION_ERROR");

    const loadedTool = catalog.getTool("notes/search_notes");
    expect(loadedTool?.tool.name).toBe("search_notes");
    expect(catalog.listTools("notes")).toHaveLength(3);
    expect(parseToolRef("notes/add")).toEqual({ server: "notes", tool: "add" });

    expect(catalog.removeServer("broken")).toBe(true);
    expect(catalog.removeServer("broken")).toBe(false);
  });

  it("connects to HTTP Streamable server with bearer auth and maps missing env bearer to AUTH_REQUIRED", async () => {
    const paths = makeTempPaths();
    let seenHeader: string | undefined;

    const httpServer = http.createServer(async (req, res) => {
      if (req.url !== "/mcp") {
        res.writeHead(404).end();
        return;
      }
      const auth = req.headers.authorization;
      if (auth !== "Bearer top-secret-http-token") {
        res.writeHead(401, { "Content-Type": "application/json" }).end(JSON.stringify({ error: "unauthorized" }));
        return;
      }
      seenHeader = req.headers["x-custom-test"] as string | undefined;
      if (req.method === "GET") {
        res.writeHead(405).end();
        return;
      }
      const mcp = createMockMcpServer();
      const transport = new StreamableHTTPServerTransport({
        sessionIdGenerator: undefined,
        enableJsonResponse: true,
      });
      res.on("close", () => {
        void transport.close().catch(() => {});
        void mcp.close().catch(() => {});
      });
      await mcp.connect(transport);
      await transport.handleRequest(req, res);
    });

    await new Promise<void>((resolve) => httpServer.listen(0, "127.0.0.1", () => resolve()));
    const port = (httpServer.address() as { port: number }).port;

    try {
      const now = new Date().toISOString();
      const serverCfg: McpServerConfig = {
        name: "http-bearer",
        transport: "http",
        enabled: true,
        url: `http://127.0.0.1:${port}/mcp`,
        headers: { "X-Custom-Test": "yes" },
        auth: { type: "bearer", tokenEnv: "TEST_HTTP_BEARER" },
        createdAt: now,
        updatedAt: now,
      };

      await expect(withMcpClient(serverCfg, { paths }, async () => {})).rejects.toMatchObject({
        code: "AUTH_REQUIRED",
      });

      process.env.TEST_HTTP_BEARER = "top-secret-http-token";
      await withMcpClient(serverCfg, { paths }, async (client) => {
        const res = await client.callTool({ name: "add", arguments: { a: 10, b: 5 } });
        expect(res.content).toEqual([{ type: "text", text: "15" }]);
      });
      expect(seenHeader).toBe("yes");

      // Invalid token should map HTTP 401 to AUTH_REQUIRED
      process.env.TEST_HTTP_BEARER = "wrong-token";
      await expect(withMcpClient(serverCfg, { paths }, async () => {})).rejects.toSatisfy(
        (err: unknown) => err instanceof AnycliError && err.code === "AUTH_REQUIRED",
      );
    } finally {
      await new Promise<void>((resolve) => {
        httpServer.close(() => resolve());
        httpServer.closeAllConnections?.();
      });
    }
  });
});

describe("searchTools BM25 & fuzzy fallback", () => {
  const sampleCatalog: ToolCatalogIndex = {
    version: 1,
    updatedAt: new Date().toISOString(),
    servers: {
      github: {
        serverName: "github",
        transport: "http",
        syncedAt: new Date().toISOString(),
        tools: [
          {
            name: "createPullRequest",
            description: "Open a new pull request in a repository",
            inputSchema: {
              type: "object",
              properties: {
                owner: { type: "string", description: "Repository owner" },
                repo: { type: "string", description: "Repository name" },
                headBranch: { type: "string", description: "Source branch name" },
              },
              required: ["owner", "repo", "headBranch"],
            },
          },
          {
            name: "listIssues",
            description: "List repository issues",
            inputSchema: {
              type: "object",
              properties: {
                state: { type: "string", description: "open or closed" },
              },
            },
          },
        ],
        resources: [],
        prompts: [],
      },
      notes: {
        serverName: "notes",
        transport: "stdio",
        syncedAt: new Date().toISOString(),
        tools: [
          {
            name: "search_notes",
            description: "Search markdown notes by keyword",
            inputSchema: {
              type: "object",
              properties: {
                query: { type: "string", description: "Keywords to find" },
              },
              required: ["query"],
            },
          },
        ],
        resources: [],
        prompts: [],
      },
    },
  };

  it("ranks camelCase & snake_case matches and indexes schema properties", () => {
    const prHits = searchTools(sampleCatalog, "pull request branch");
    expect(prHits[0]?.ref).toBe("github/createPullRequest");
    expect(prHits[0]?.requiredParams).toEqual(["owner", "repo", "headBranch"]);

    const noteHits = searchTools(sampleCatalog, "search notes");
    expect(noteHits[0]?.ref).toBe("notes/search_notes");

    const filtered = searchTools(sampleCatalog, "list", { server: "notes" });
    expect(filtered).toEqual([]);
  });

  it("falls back to fuzzy matching on minor typos", () => {
    const fuzzyHits = searchTools(sampleCatalog, "serch_ntes");
    expect(fuzzyHits.length).toBeGreaterThan(0);
    expect(fuzzyHits[0]?.ref).toBe("notes/search_notes");
  });
});
