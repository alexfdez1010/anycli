import { Client } from "@modelcontextprotocol/sdk/client/index.js";
import {
  UnauthorizedError,
  discoverOAuthServerInfo,
  refreshAuthorization,
  selectResourceURL,
} from "@modelcontextprotocol/sdk/client/auth.js";
import { SSEClientTransport, SseError } from "@modelcontextprotocol/sdk/client/sse.js";
import {
  StdioClientTransport,
  getDefaultEnvironment,
} from "@modelcontextprotocol/sdk/client/stdio.js";
import {
  StreamableHTTPClientTransport,
  StreamableHTTPError,
} from "@modelcontextprotocol/sdk/client/streamableHttp.js";
import { OAuthError } from "@modelcontextprotocol/sdk/server/auth/errors.js";
import type { Transport } from "@modelcontextprotocol/sdk/shared/transport.js";
import { AnycliError, isAnycliError } from "../core/errors.js";
import type { AnycliPaths } from "../core/paths.js";
import type { McpServerConfig } from "../types/mcp.js";
import {
  AnycliOAuthProvider,
  openBrowserUrl,
  startLoopbackCallbackServer,
  withOAuthRefreshLock,
} from "./oauth-provider.js";
import { CredentialStore, type ServerStore } from "./store.js";

const CLIENT_INFO = {
  name: "anycli",
  version: "0.1.0",
};

const REFRESH_SKEW_MS = 5_000;

export interface McpClientDeps {
  paths: AnycliPaths;
  serverStore?: ServerStore;
  credentialStore?: CredentialStore;
  defaultTimeoutMs?: number;
}

export interface LoginMcpServerOptions {
  noBrowser?: boolean;
  timeoutMs?: number;
  force?: boolean;
  onAuthorizationUrl?: (url: URL) => void | Promise<void>;
}

export interface LoginMcpServerResult {
  authenticated: true;
  server: string;
  toolsCount: number;
  authorizationUrl?: string;
}

function getCredentialStore(deps: McpClientDeps): CredentialStore {
  return deps.credentialStore ?? new CredentialStore(deps.paths);
}

/**
 * Resolves static headers, env-backed headers, and bearer authorization headers for remote MCP servers.
 */
export function resolveServerHeaders(server: McpServerConfig): Record<string, string> {
  const headers: Record<string, string> = {
    ...(server.headers ?? {}),
  };

  if (server.headerEnv) {
    for (const [headerName, envVarName] of Object.entries(server.headerEnv)) {
      const value = process.env[envVarName];
      if (value === undefined || value === "") {
        throw new AnycliError(
          "AUTH_REQUIRED",
          `Environment variable "${envVarName}" required for header "${headerName}" on server "${server.name}" is not set`,
          { hint: `Export ${envVarName} and retry.` },
        );
      }
      headers[headerName] = value;
    }
  }

  if (server.auth.type === "bearer") {
    let token = server.auth.token;
    if (!token && server.auth.tokenEnv) {
      token = process.env[server.auth.tokenEnv];
      if (!token) {
        throw new AnycliError(
          "AUTH_REQUIRED",
          `Bearer token environment variable "${server.auth.tokenEnv}" is not set for server "${server.name}"`,
          { hint: `Export ${server.auth.tokenEnv} and retry.` },
        );
      }
    }
    if (!token) {
      throw new AnycliError(
        "AUTH_REQUIRED",
        `Bearer authentication configured for server "${server.name}" without a token`,
        { hint: `Re-add or update "${server.name}" with --token or --token-env.` },
      );
    }
    headers["Authorization"] = `Bearer ${token}`;
  }

  return headers;
}

function isAuthFailure(err: unknown): boolean {
  if (err instanceof UnauthorizedError || err instanceof OAuthError) {
    return true;
  }
  if (err instanceof StreamableHTTPError && err.code === 401) {
    return true;
  }
  if (err instanceof SseError && err.code === 401) {
    return true;
  }
  if (err instanceof Error) {
    if (/\bHTTP\s*401\b/i.test(err.message) || /\bunauthorized\b/i.test(err.message)) {
      return true;
    }
  }
  return false;
}

function mapConnectionError(
  server: McpServerConfig,
  err: unknown,
  stderrDetail?: string,
): AnycliError {
  if (isAnycliError(err)) {
    return err;
  }

  if (isAuthFailure(err)) {
    const message = err instanceof Error ? err.message : String(err);
    return new AnycliError(
      "AUTH_REQUIRED",
      `Authentication required for MCP server "${server.name}": ${message}`,
      {
        hint:
          server.auth.type === "oauth"
            ? `Run: anycli mcp login ${server.name}`
            : "Verify credentials or environment variables for this server.",
        details: { server: server.name },
        cause: err,
      },
    );
  }

  const baseMessage = err instanceof Error ? err.message : String(err);
  const fullMessage = stderrDetail
    ? `${baseMessage} (stderr: ${stderrDetail})`
    : baseMessage;

  return new AnycliError(
    "CONNECTION_ERROR",
    `Failed to connect to MCP server "${server.name}": ${fullMessage}`,
    {
      details: { server: server.name, transport: server.transport },
      cause: err,
    },
  );
}

async function refreshExpiredOAuthTokenIfNeeded(
  server: McpServerConfig,
  deps: McpClientDeps,
  credentialStore: CredentialStore,
  provider: AnycliOAuthProvider,
): Promise<void> {
  if (server.auth.type !== "oauth" || !server.url) {
    return;
  }

  const current = credentialStore.get(server.name);
  if (!current || !current.accessToken || !current.refreshToken || !current.expiresAt) {
    return;
  }

  const expiresAtMs = Date.parse(current.expiresAt);
  if (!Number.isFinite(expiresAtMs) || expiresAtMs > Date.now() + REFRESH_SKEW_MS) {
    return;
  }

  await withOAuthRefreshLock(deps.paths, server.name, async () => {
    // Re-read after acquiring lock in case another process already refreshed
    const latest = credentialStore.get(server.name);
    if (!latest || !latest.refreshToken || !latest.expiresAt) {
      return;
    }
    const latestExpiresMs = Date.parse(latest.expiresAt);
    if (!Number.isFinite(latestExpiresMs) || latestExpiresMs > Date.now() + REFRESH_SKEW_MS) {
      return;
    }

    const clientInfo = provider.clientInformation();
    if (!clientInfo) {
      return;
    }

    const cachedDiscovery = provider.discoveryState();
    const serverInfo =
      cachedDiscovery ?? (await discoverOAuthServerInfo(server.url!));
    if (!cachedDiscovery) {
      provider.saveDiscoveryState(serverInfo);
    }

    const selectedResource = await selectResourceURL(
      server.url!,
      provider,
      serverInfo.resourceMetadata,
    );
    const resource =
      selectedResource && serverInfo.resourceMetadata
        ? serverInfo.resourceMetadata.resource
        : selectedResource;

    try {
      const refreshed = await refreshAuthorization(serverInfo.authorizationServerUrl, {
        metadata: serverInfo.authorizationServerMetadata,
        clientInformation: clientInfo,
        refreshToken: latest.refreshToken,
        resource,
      });
      provider.saveTokens({
        ...refreshed,
        issuer: String(serverInfo.authorizationServerUrl),
      });
    } catch (err) {
      if (err instanceof OAuthError) {
        provider.invalidateCredentials("tokens");
        throw new AnycliError(
          "AUTH_REQUIRED",
          `OAuth token refresh failed for MCP server "${server.name}": ${err.message}`,
          {
            hint: `Run: anycli mcp login ${server.name}`,
            details: { server: server.name },
            cause: err,
          },
        );
      }
      throw err;
    }
  });
}

function createRemoteTransport(
  server: McpServerConfig,
  kind: "http" | "sse",
  headers: Record<string, string>,
  authProvider?: AnycliOAuthProvider,
): StreamableHTTPClientTransport | SSEClientTransport {
  if (!server.url) {
    throw new AnycliError(
      "VALIDATION_ERROR",
      `MCP server "${server.name}" (${server.transport}) is missing a url`,
    );
  }

  let parsedUrl: URL;
  try {
    parsedUrl = new URL(server.url);
  } catch (err) {
    throw new AnycliError(
      "VALIDATION_ERROR",
      `Invalid URL "${server.url}" for MCP server "${server.name}"`,
      { cause: err },
    );
  }

  const requestInit = Object.keys(headers).length > 0 ? { headers } : undefined;

  if (kind === "http") {
    return new StreamableHTTPClientTransport(parsedUrl, {
      ...(authProvider ? { authProvider } : {}),
      ...(requestInit ? { requestInit } : {}),
    });
  }

  return new SSEClientTransport(parsedUrl, {
    ...(authProvider ? { authProvider } : {}),
    ...(requestInit ? { requestInit } : {}),
  });
}

function isStreamableHttpFallbackCandidate(err: unknown): boolean {
  return err instanceof StreamableHTTPError && (err.code === 404 || err.code === 405);
}

/**
 * Connects to a configured MCP server over stdio, Streamable HTTP (with SSE fallback), or SSE.
 */
export async function connectMcpServer(
  server: McpServerConfig,
  deps: McpClientDeps,
): Promise<Client> {
  const timeout = server.timeoutMs ?? deps.defaultTimeoutMs;
  const connectOptions = timeout !== undefined ? { timeout } : undefined;

  if (server.transport === "stdio") {
    if (!server.command) {
      throw new AnycliError(
        "VALIDATION_ERROR",
        `MCP stdio server "${server.name}" is missing a command`,
      );
    }

    const env = {
      ...getDefaultEnvironment(),
      ...(server.env ?? {}),
    };

    const transport = new StdioClientTransport({
      command: server.command,
      ...(server.args ? { args: server.args } : {}),
      env,
      ...(server.cwd ? { cwd: server.cwd } : {}),
      stderr: "pipe",
    });

    const stderrChunks: string[] = [];
    let stderrBytes = 0;
    transport.stderr?.on("data", (chunk: Buffer | string) => {
      if (stderrBytes >= 2048) return;
      const text = typeof chunk === "string" ? chunk : chunk.toString("utf8");
      stderrChunks.push(text);
      stderrBytes += text.length;
    });

    const client = new Client(CLIENT_INFO, { capabilities: {} });
    try {
      await client.connect(transport, connectOptions);
      return client;
    } catch (err) {
      await client.close().catch(() => {});
      const stderrText = stderrChunks.join("").trim();
      throw mapConnectionError(server, err, stderrText || undefined);
    }
  }

  const credentialStore = getCredentialStore(deps);
  const headers = resolveServerHeaders(server);
  let authProvider: AnycliOAuthProvider | undefined;

  if (server.auth.type === "oauth") {
    authProvider = new AnycliOAuthProvider({
      server,
      credentialStore,
      mode: "background",
    });
    await refreshExpiredOAuthTokenIfNeeded(server, deps, credentialStore, authProvider);
  }

  const primaryKind: "http" | "sse" = server.transport === "sse" ? "sse" : "http";
  const primaryTransport = createRemoteTransport(server, primaryKind, headers, authProvider);
  const primaryClient = new Client(CLIENT_INFO, { capabilities: {} });

  try {
    await primaryClient.connect(primaryTransport, connectOptions);
    return primaryClient;
  } catch (err) {
    await primaryClient.close().catch(() => {});

    if (server.transport === "http" && isStreamableHttpFallbackCandidate(err)) {
      const sseTransport = createRemoteTransport(server, "sse", headers, authProvider);
      const sseClient = new Client(CLIENT_INFO, { capabilities: {} });
      try {
        await sseClient.connect(sseTransport, connectOptions);
        return sseClient;
      } catch (sseErr) {
        await sseClient.close().catch(() => {});
        throw mapConnectionError(server, sseErr);
      }
    }

    throw mapConnectionError(server, err);
  }
}

/**
 * Connects to an MCP server, runs the callback, and guarantees client cleanup in finally.
 */
export async function withMcpClient<T>(
  server: McpServerConfig,
  deps: McpClientDeps,
  fn: (client: Client) => Promise<T>,
): Promise<T> {
  const client = await connectMcpServer(server, deps);
  try {
    return await fn(client);
  } finally {
    await client.close().catch(() => {});
  }
}

/**
 * Runs an interactive OAuth 2.1 Authorization Code + PKCE loopback login flow for an MCP server.
 */
export async function loginMcpServer(
  server: McpServerConfig,
  deps: McpClientDeps,
  opts: LoginMcpServerOptions = {},
): Promise<LoginMcpServerResult> {
  if (server.auth.type !== "oauth") {
    throw new AnycliError(
      "VALIDATION_ERROR",
      `MCP server "${server.name}" is configured with auth type "${server.auth.type}", not "oauth"`,
    );
  }
  if (server.transport === "stdio" || !server.url) {
    throw new AnycliError(
      "VALIDATION_ERROR",
      `OAuth login requires an HTTP or SSE MCP server with a valid URL`,
    );
  }

  const credentialStore = getCredentialStore(deps);
  const headers = resolveServerHeaders(server);
  const timeout = server.timeoutMs ?? deps.defaultTimeoutMs;
  const connectOptions = timeout !== undefined ? { timeout } : undefined;

  let provider!: AnycliOAuthProvider;
  const callback = await startLoopbackCallbackServer({
    port: server.auth.callbackPort,
    expectedState: () => provider?.getExpectedState(),
    timeoutMs: opts.timeoutMs,
  });

  try {
    const callbackPort = Number(new URL(callback.callbackUrl).port);
    provider = new AnycliOAuthProvider({
      server,
      credentialStore,
      mode: "login",
      redirectPort: callbackPort,
      onAuthorizationUrl: async (url) => {
        if (opts.onAuthorizationUrl) {
          await opts.onAuthorizationUrl(url);
        }
        process.stderr.write(
          `Authenticate "${server.name}" by opening:\n${url.toString()}\n`,
        );
        if (!opts.noBrowser) {
          openBrowserUrl(url.toString());
        }
      },
    });

    if (opts.force) {
      provider.invalidateCredentials("tokens");
    }

    const attemptLoginFlow = async (
      kind: "http" | "sse",
    ): Promise<LoginMcpServerResult> => {
      const transport = createRemoteTransport(server, kind, headers, provider);
      const client = new Client(CLIENT_INFO, { capabilities: {} });

      try {
        await client.connect(transport, connectOptions);
        const toolsResult = await client.listTools();
        return {
          authenticated: true,
          server: server.name,
          toolsCount: toolsResult.tools.length,
        };
      } catch (err) {
        if (kind === "http" && server.transport === "http" && isStreamableHttpFallbackCandidate(err)) {
          await client.close().catch(() => {});
          return attemptLoginFlow("sse");
        }

        if (!(err instanceof UnauthorizedError)) {
          await client.close().catch(() => {});
          throw mapConnectionError(server, err);
        }

        const { code } = await callback.waitForCode();
        try {
          await (transport as StreamableHTTPClientTransport | SSEClientTransport).finishAuth(code);
        } finally {
          await client.close().catch(() => {});
        }

        const verifyTransport: Transport = createRemoteTransport(
          server,
          kind,
          headers,
          provider,
        );
        const verifyClient = new Client(CLIENT_INFO, { capabilities: {} });
        try {
          await verifyClient.connect(verifyTransport, connectOptions);
          const toolsResult = await verifyClient.listTools();
          return {
            authenticated: true,
            server: server.name,
            toolsCount: toolsResult.tools.length,
            ...(provider.lastAuthorizationUrl
              ? { authorizationUrl: provider.lastAuthorizationUrl.toString() }
              : {}),
          };
        } finally {
          await verifyClient.close().catch(() => {});
        }
      } finally {
        await client.close().catch(() => {});
      }
    };

    const initialKind: "http" | "sse" = server.transport === "sse" ? "sse" : "http";
    return await attemptLoginFlow(initialKind);
  } catch (err) {
    throw mapConnectionError(server, err);
  } finally {
    await callback.close();
  }
}
