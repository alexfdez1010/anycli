import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { afterEach, describe, expect, it } from "vitest";
import { AnycliError } from "../src/core/errors.js";
import { ensureBaseDirs, resolvePaths, type AnycliPaths } from "../src/core/paths.js";
import {
  AnycliOAuthProvider,
  CredentialStore,
  loginMcpServer,
  startLoopbackCallbackServer,
  withMcpClient,
} from "../src/mcp/index.js";
import type { McpServerConfig } from "../src/types/mcp.js";
import { startMockOAuthMcpServer } from "./helpers/mock-oauth-mcp.js";

const tempDirs: string[] = [];

function makeTempPaths(): AnycliPaths {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), "anycli-mcp-oauth-"));
  tempDirs.push(dir);
  const paths = resolvePaths(dir);
  ensureBaseDirs(paths);
  return paths;
}

function makeOAuthServerConfig(
  name: string,
  url: string,
  extra?: Partial<Extract<McpServerConfig["auth"], { type: "oauth" }>>,
): McpServerConfig {
  const now = new Date().toISOString();
  return {
    name,
    transport: "http",
    enabled: true,
    url,
    auth: {
      type: "oauth",
      ...extra,
    },
    timeoutMs: 15_000,
    createdAt: now,
    updatedAt: now,
  };
}

afterEach(() => {
  while (tempDirs.length > 0) {
    const dir = tempDirs.pop()!;
    fs.rmSync(dir, { recursive: true, force: true });
  }
});

describe("AnycliOAuthProvider & loopback callback server", () => {
  it("throws AUTH_REQUIRED in background mode without opening a browser and rejects unsafe URLs", async () => {
    const paths = makeTempPaths();
    const credentialStore = new CredentialStore(paths);
    const server = makeOAuthServerConfig("oauth-srv", "https://mcp.example.com/mcp");

    const provider = new AnycliOAuthProvider({
      server,
      credentialStore,
      mode: "background",
    });

    await expect(
      provider.redirectToAuthorization(new URL("https://auth.example.com/authorize?client_id=1")),
    ).rejects.toSatisfy(
      (err: unknown) =>
        err instanceof AnycliError &&
        err.code === "AUTH_REQUIRED" &&
        (err.hint ?? "").includes("anycli mcp login oauth-srv"),
    );

    await expect(
      provider.redirectToAuthorization(new URL("javascript:alert(1)")),
    ).rejects.toSatisfy(
      (err: unknown) => err instanceof AnycliError && err.code === "VALIDATION_ERROR",
    );
  });

  it("validates state on loopback callback server", async () => {
    const cb = await startLoopbackCallbackServer({
      expectedState: "expected-state-123",
      timeoutMs: 5_000,
    });

    try {
      const badUrl = new URL(cb.callbackUrl);
      badUrl.searchParams.set("code", "abc");
      badUrl.searchParams.set("state", "wrong-state");

      const res = await fetch(badUrl);
      expect(res.status).toBe(400);
      await expect(cb.waitForCode()).rejects.toMatchObject({ code: "AUTH_REQUIRED" });
    } finally {
      await cb.close();
    }
  });
});

describe("OAuth 2.1 + PKCE + DCR + refresh end-to-end", () => {
  it("completes full RFC 9728 / 8414 / 7591 DCR / PKCE S256 login flow and background tool calls", async () => {
    const paths = makeTempPaths();
    const mockServer = await startMockOAuthMcpServer();

    try {
      const serverCfg = makeOAuthServerConfig("oauth-demo", mockServer.mcpUrl);
      const result = await loginMcpServer(
        serverCfg,
        { paths },
        {
          noBrowser: true,
          timeoutMs: 10_000,
          onAuthorizationUrl: async (url) => {
            // Simulate user browser visiting authorization URL and following redirect to 127.0.0.1/callback
            const response = await fetch(url, { redirect: "follow" });
            expect(response.status).toBe(200);
          },
        },
      );

      expect(result.authenticated).toBe(true);
      expect(result.server).toBe("oauth-demo");
      expect(result.toolsCount).toBe(3);
      expect(mockServer.registerCount).toBe(1);
      expect(mockServer.tokenExchangeCount).toBe(1);
      expect(mockServer.authorizeRequests).toHaveLength(1);
      expect(mockServer.authorizeRequests[0]).toMatchObject({
        codeChallengeMethod: "S256",
        resource: mockServer.mcpUrl,
      });
      expect(mockServer.authorizeRequests[0]?.state).toBeTruthy();

      const credStore = new CredentialStore(paths);
      const stored = credStore.get("oauth-demo");
      expect(stored?.accessToken).toBeTruthy();
      expect(stored?.refreshToken).toBeTruthy();
      expect(stored?.clientId).toBeTruthy();
      expect(credStore.getAuthStatus(serverCfg).state).toBe("authenticated");

      // Encrypted on disk
      const rawVault = fs.readFileSync(paths.credentialsVaultFile, "utf8");
      expect(rawVault).not.toContain(stored!.accessToken);

      // Background client call succeeds using stored OAuth token
      await withMcpClient(serverCfg, { paths }, async (client) => {
        const res = await client.callTool({ name: "add", arguments: { a: 20, b: 22 } });
        expect(res.content).toEqual([{ type: "text", text: "42" }]);
      });
    } finally {
      await mockServer.close();
    }
  });

  it("refreshes expired OAuth tokens under lock and preserves refreshToken when omitted", async () => {
    const paths = makeTempPaths();
    const mockServer = await startMockOAuthMcpServer({ omitRefreshOnRefresh: true });

    try {
      const serverCfg = makeOAuthServerConfig("oauth-refresh", mockServer.mcpUrl);
      await loginMcpServer(
        serverCfg,
        { paths },
        {
          noBrowser: true,
          timeoutMs: 10_000,
          onAuthorizationUrl: async (url) => {
            const response = await fetch(url, { redirect: "follow" });
            expect(response.status).toBe(200);
          },
        },
      );

      const credStore = new CredentialStore(paths);
      const initial = credStore.get("oauth-refresh")!;
      expect(initial.refreshToken).toBeTruthy();

      // Force access token expiry in local store so background client refreshes it
      credStore.set({
        ...initial,
        expiresAt: new Date(Date.now() - 60_000).toISOString(),
        updatedAt: new Date().toISOString(),
      });
      expect(credStore.getAuthStatus(serverCfg).state).toBe("expired_refreshable");

      await withMcpClient(serverCfg, { paths }, async (client) => {
        const res = await client.callTool({ name: "echo", arguments: { message: "refreshed" } });
        expect(res.content).toEqual([{ type: "text", text: "refreshed" }]);
      });

      expect(mockServer.refreshCount).toBe(1);
      const afterRefresh = credStore.get("oauth-refresh")!;
      expect(afterRefresh.accessToken).not.toBe(initial.accessToken);
      expect(afterRefresh.refreshToken).toBe(initial.refreshToken);
      expect(credStore.getAuthStatus(serverCfg).state).toBe("authenticated");
    } finally {
      await mockServer.close();
    }
  });

  it("supports pre-registered OAuth client credentials without DCR", async () => {
    const paths = makeTempPaths();
    const mockServer = await startMockOAuthMcpServer({
      preRegisteredClient: {
        clientId: "static-client-id",
        clientSecret: "static-client-secret",
      },
    });

    try {
      const serverCfg = makeOAuthServerConfig("oauth-static", mockServer.mcpUrl, {
        clientId: "static-client-id",
        clientSecret: "static-client-secret",
      });

      const result = await loginMcpServer(
        serverCfg,
        { paths },
        {
          noBrowser: true,
          timeoutMs: 10_000,
          onAuthorizationUrl: async (url) => {
            const response = await fetch(url, { redirect: "follow" });
            expect(response.status).toBe(200);
          },
        },
      );

      expect(result.authenticated).toBe(true);
      expect(mockServer.registerCount).toBe(0);
      expect(mockServer.authorizeRequests[0]?.clientId).toBe("static-client-id");
    } finally {
      await mockServer.close();
    }
  });

  it("fails in background mode when unauthenticated and server returns 401", async () => {
    const paths = makeTempPaths();
    const mockServer = await startMockOAuthMcpServer();

    try {
      const serverCfg = makeOAuthServerConfig("oauth-unauth", mockServer.mcpUrl);
      await expect(withMcpClient(serverCfg, { paths }, async () => {})).rejects.toSatisfy(
        (err: unknown) =>
          err instanceof AnycliError &&
          err.code === "AUTH_REQUIRED" &&
          (err.hint ?? "").includes("anycli mcp login oauth-unauth"),
      );
    } finally {
      await mockServer.close();
    }
  });
});
