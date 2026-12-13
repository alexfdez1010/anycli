import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { afterEach, describe, expect, it } from "vitest";
import { AnycliError } from "../src/core/errors.js";
import { ensureBaseDirs, resolvePaths, type AnycliPaths } from "../src/core/paths.js";
import {
  CredentialStore,
  ServerStore,
  importMcpServersFromSource,
  parseCodexTomlMcpServers,
  parseJsonMcpServers,
  redactServer,
} from "../src/mcp/index.js";
import type { McpServerConfig } from "../src/types/mcp.js";

const tempDirs: string[] = [];

function makeTempPaths(): AnycliPaths {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), "anycli-mcp-store-"));
  tempDirs.push(dir);
  const paths = resolvePaths(dir);
  ensureBaseDirs(paths);
  return paths;
}

afterEach(() => {
  delete process.env.TEST_BEARER_ENV_VAR;
  while (tempDirs.length > 0) {
    const dir = tempDirs.pop()!;
    fs.rmSync(dir, { recursive: true, force: true });
  }
});

describe("ServerStore & redactServer", () => {
  it("performs encrypted CRUD and never leaks secrets on disk or when redacted", () => {
    const paths = makeTempPaths();
    const store = new ServerStore(paths);
    const now = new Date().toISOString();

    const bearerServer: McpServerConfig = {
      name: "github",
      transport: "http",
      enabled: true,
      url: "https://api.example.com/mcp",
      headers: { "X-Api-Key": "super-secret-header-value" },
      headerEnv: { "X-Env-Header": "PUBLIC_ENV_NAME" },
      auth: { type: "bearer", token: "ghp_super_secret_token_123" },
      createdAt: now,
      updatedAt: now,
    };

    const stdioServer: McpServerConfig = {
      name: "alpha-stdio",
      transport: "stdio",
      enabled: true,
      command: "node",
      args: ["server.js"],
      env: { API_SECRET: "secret-env-value", MODE: "prod" },
      auth: { type: "none" },
      createdAt: now,
      updatedAt: now,
    };

    const oauthServer: McpServerConfig = {
      name: "z-oauth",
      transport: "http",
      enabled: false,
      url: "https://oauth.example.com/mcp",
      auth: {
        type: "oauth",
        clientId: "client-id-secret",
        clientSecret: "client-secret-value",
        scopes: ["read", "write"],
        callbackPort: 43210,
      },
      createdAt: now,
      updatedAt: now,
    };

    store.upsert(bearerServer);
    store.upsert(stdioServer);
    store.upsert(oauthServer);

    // Encrypted vault must not contain raw secret strings
    const rawVault = fs.readFileSync(paths.serversVaultFile, "utf8");
    expect(rawVault).not.toContain("ghp_super_secret_token_123");
    expect(rawVault).not.toContain("super-secret-header-value");
    expect(rawVault).not.toContain("secret-env-value");
    expect(rawVault).not.toContain("client-secret-value");

    // Sorted by name
    const list = store.list();
    expect(list.map((s) => s.name)).toEqual(["alpha-stdio", "github", "z-oauth"]);

    expect(store.get("github")?.auth).toEqual({
      type: "bearer",
      token: "ghp_super_secret_token_123",
    });

    const toggled = store.setEnabled("z-oauth", true);
    expect(toggled.enabled).toBe(true);
    expect(store.require("z-oauth").enabled).toBe(true);

    // Redaction checks
    const redactedBearer = redactServer(bearerServer);
    expect(redactedBearer.headerKeys).toEqual(["X-Api-Key"]);
    expect(redactedBearer.headerEnv).toEqual({ "X-Env-Header": "PUBLIC_ENV_NAME" });
    expect(redactedBearer.auth).toEqual({ type: "bearer", hasToken: true });
    expect(JSON.stringify(redactedBearer)).not.toContain("ghp_super_secret_token_123");
    expect(JSON.stringify(redactedBearer)).not.toContain("super-secret-header-value");

    const redactedStdio = redactServer(stdioServer);
    expect(redactedStdio.envKeys).toEqual(["API_SECRET", "MODE"]);
    expect(JSON.stringify(redactedStdio)).not.toContain("secret-env-value");

    const redactedOauth = redactServer(oauthServer);
    expect(redactedOauth.auth).toEqual({
      type: "oauth",
      hasClientId: true,
      hasClientSecret: true,
      scopes: ["read", "write"],
      callbackPort: 43210,
    });
    expect(JSON.stringify(redactedOauth)).not.toContain("client-secret-value");
    expect(JSON.stringify(redactedOauth)).not.toContain("client-id-secret");

    expect(store.remove("alpha-stdio")).toBe(true);
    expect(store.remove("alpha-stdio")).toBe(false);
    expect(() => store.require("missing")).toThrowError(AnycliError);
    try {
      store.require("missing");
    } catch (err) {
      expect((err as AnycliError).code).toBe("NOT_FOUND");
    }
  });
});

describe("CredentialStore", () => {
  it("stores encrypted credentials and reports accurate auth statuses", () => {
    const paths = makeTempPaths();
    const creds = new CredentialStore(paths);
    const now = new Date().toISOString();

    const noneServer: McpServerConfig = {
      name: "local",
      transport: "stdio",
      enabled: true,
      command: "echo",
      auth: { type: "none" },
      createdAt: now,
      updatedAt: now,
    };
    expect(creds.getAuthStatus(noneServer)).toEqual({
      server: "local",
      authType: "none",
      state: "none",
    });

    const bearerServer: McpServerConfig = {
      name: "static-bearer",
      transport: "http",
      enabled: true,
      url: "https://example.com/mcp",
      auth: { type: "bearer", token: "tok" },
      createdAt: now,
      updatedAt: now,
    };
    expect(creds.getAuthStatus(bearerServer).state).toBe("bearer");

    const envBearerServer: McpServerConfig = {
      name: "env-bearer",
      transport: "http",
      enabled: true,
      url: "https://example.com/mcp",
      auth: { type: "bearer", tokenEnv: "TEST_BEARER_ENV_VAR" },
      createdAt: now,
      updatedAt: now,
    };
    const missingEnvStatus = creds.getAuthStatus(envBearerServer);
    expect(missingEnvStatus.state).toBe("env_bearer");
    expect(missingEnvStatus.hint).toContain("TEST_BEARER_ENV_VAR");

    process.env.TEST_BEARER_ENV_VAR = "secret-from-env";
    const presentEnvStatus = creds.getAuthStatus(envBearerServer);
    expect(presentEnvStatus.state).toBe("env_bearer");
    expect(presentEnvStatus.hint).toBeUndefined();

    const oauthServer: McpServerConfig = {
      name: "remote-oauth",
      transport: "http",
      enabled: true,
      url: "https://oauth.example.com/mcp",
      auth: { type: "oauth", scopes: ["read"] },
      createdAt: now,
      updatedAt: now,
    };
    expect(creds.getAuthStatus(oauthServer).state).toBe("unauthenticated");

    creds.set({
      serverName: "remote-oauth",
      serverUrl: "https://oauth.example.com/mcp",
      accessToken: "access-token-secret",
      refreshToken: "refresh-token-secret",
      expiresAt: new Date(Date.now() + 60_000).toISOString(),
      scope: "read write",
      updatedAt: now,
    });
    const rawCredVault = fs.readFileSync(paths.credentialsVaultFile, "utf8");
    expect(rawCredVault).not.toContain("access-token-secret");
    expect(rawCredVault).not.toContain("refresh-token-secret");

    expect(creds.getAuthStatus(oauthServer)).toMatchObject({
      server: "remote-oauth",
      authType: "oauth",
      state: "authenticated",
      scopes: ["read", "write"],
      hasRefreshToken: true,
    });

    creds.set({
      serverName: "remote-oauth",
      serverUrl: "https://oauth.example.com/mcp",
      accessToken: "expired-access",
      refreshToken: "refresh-token-secret",
      expiresAt: new Date(Date.now() - 10_000).toISOString(),
      updatedAt: now,
    });
    expect(creds.getAuthStatus(oauthServer).state).toBe("expired_refreshable");

    creds.set({
      serverName: "remote-oauth",
      serverUrl: "https://oauth.example.com/mcp",
      accessToken: "expired-access",
      expiresAt: new Date(Date.now() - 10_000).toISOString(),
      updatedAt: now,
    });
    expect(creds.getAuthStatus(oauthServer).state).toBe("expired");

    expect(creds.list()).toHaveLength(1);
    expect(creds.delete("remote-oauth")).toBe(true);
    expect(creds.delete("remote-oauth")).toBe(false);
    creds.clearAll();
    expect(creds.list()).toEqual([]);
  });
});

describe("MCP config importers", () => {
  it("parses JSON configs (Claude Desktop, Claude Code, Cursor) and extracts bearer auth", () => {
    const parsed = parseJsonMcpServers({
      mcpServers: {
        filesystem: {
          command: "npx",
          args: ["-y", "@modelcontextprotocol/server-filesystem", "/tmp"],
          env: { DEBUG: "1" },
        },
        remoteHttp: {
          type: "http",
          url: "https://mcp.example.com/v1",
          headers: {
            Authorization: "Bearer secret-tok",
            "X-Custom": "abc",
          },
        },
        legacySse: {
          type: "sse",
          url: "https://legacy.example.com/sse",
          disabled: true,
        },
      },
    });

    expect(parsed).toHaveLength(3);
    const fsServer = parsed.find((s) => s.name === "filesystem")!;
    expect(fsServer.transport).toBe("stdio");
    expect(fsServer.command).toBe("npx");
    expect(fsServer.args).toEqual(["-y", "@modelcontextprotocol/server-filesystem", "/tmp"]);
    expect(fsServer.env).toEqual({ DEBUG: "1" });

    const remoteHttp = parsed.find((s) => s.name === "remoteHttp")!;
    expect(remoteHttp.transport).toBe("http");
    expect(remoteHttp.auth).toEqual({ type: "bearer", token: "secret-tok" });
    expect(remoteHttp.headers).toEqual({ "X-Custom": "abc" });

    const legacySse = parsed.find((s) => s.name === "legacySse")!;
    expect(legacySse.transport).toBe("sse");
    expect(legacySse.enabled).toBe(false);
  });

  it("parses Codex config.toml [mcp_servers.<name>] sections", () => {
    const toml = `
model = "gpt-5"

[mcp_servers.local_tools]
command = "node"
args = [
  "dist/server.js",
  "--stdio"
]
cwd = "/workspace"
tool_timeout_sec = 45

[mcp_servers.local_tools.env]
NODE_ENV = "production"
API_KEY = "k123"

[mcp_servers."remote-api"]
url = "https://mcp.remote.dev/mcp"
bearer_token_env_var = "REMOTE_MCP_TOKEN"
http_headers = { "X-Client" = "codex" }

[mcp_servers."remote-api".env_http_headers]
X-Tenant = "TENANT_ID"
`;

    const servers = parseCodexTomlMcpServers(toml);
    expect(servers).toHaveLength(2);

    const local = servers.find((s) => s.name === "local_tools")!;
    expect(local.transport).toBe("stdio");
    expect(local.command).toBe("node");
    expect(local.args).toEqual(["dist/server.js", "--stdio"]);
    expect(local.cwd).toBe("/workspace");
    expect(local.timeoutMs).toBe(45_000);
    expect(local.env).toEqual({ NODE_ENV: "production", API_KEY: "k123" });

    const remote = servers.find((s) => s.name === "remote-api")!;
    expect(remote.transport).toBe("http");
    expect(remote.url).toBe("https://mcp.remote.dev/mcp");
    expect(remote.auth).toEqual({ type: "bearer", tokenEnv: "REMOTE_MCP_TOKEN" });
    expect(remote.headers).toEqual({ "X-Client": "codex" });
    expect(remote.headerEnv).toEqual({ "X-Tenant": "TENANT_ID" });
  });

  it("imports from an arbitrary JSON file path", () => {
    const dir = fs.mkdtempSync(path.join(os.tmpdir(), "anycli-import-"));
    tempDirs.push(dir);
    const jsonFile = path.join(dir, "custom-mcp.json");
    fs.writeFileSync(
      jsonFile,
      JSON.stringify({
        mcpServers: {
          demo: { command: "echo", args: ["hi"] },
        },
      }),
      "utf8",
    );

    const result = importMcpServersFromSource(jsonFile);
    expect(result.filePath).toBe(jsonFile);
    expect(result.servers).toHaveLength(1);
    expect(result.servers[0]?.name).toBe("demo");
  });
});
