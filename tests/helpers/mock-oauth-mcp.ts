import crypto from "node:crypto";
import http from "node:http";
import { StreamableHTTPServerTransport } from "@modelcontextprotocol/sdk/server/streamableHttp.js";
import { createMockMcpServer } from "./mock-stdio-mcp.js";

export interface MockOAuthServerOptions {
  accessTokenTtlSec?: number;
  omitRefreshOnRefresh?: boolean;
  preRegisteredClient?: {
    clientId: string;
    clientSecret?: string;
  };
}

interface RegisteredClient {
  clientId: string;
  clientSecret?: string;
  redirectUris: string[];
  tokenEndpointAuthMethod: string;
}

interface AuthCodeRecord {
  code: string;
  clientId: string;
  redirectUri: string;
  codeChallenge: string;
  scope?: string;
  resource?: string;
}

interface TokenRecord {
  accessToken: string;
  refreshToken: string;
  clientId: string;
  scope?: string;
  expiresAtMs: number;
  revoked: boolean;
}

export interface AuthorizeRequestLog {
  clientId: string;
  redirectUri: string;
  codeChallenge: string;
  codeChallengeMethod: string;
  state?: string;
  scope?: string;
  resource?: string;
}

export interface MockOAuthMcpServer {
  baseUrl: string;
  mcpUrl: string;
  authorizeRequests: AuthorizeRequestLog[];
  refreshCount: number;
  registerCount: number;
  tokenExchangeCount: number;
  revokeAllAccessTokens(): void;
  close(): Promise<void>;
}

function readBody(req: http.IncomingMessage): Promise<string> {
  return new Promise((resolve, reject) => {
    const chunks: Buffer[] = [];
    req.on("data", (chunk: Buffer) => chunks.push(chunk));
    req.on("end", () => resolve(Buffer.concat(chunks).toString("utf8")));
    req.on("error", reject);
  });
}

function sendJson(res: http.ServerResponse, status: number, payload: unknown): void {
  res.writeHead(status, {
    "Content-Type": "application/json",
    Connection: "close",
  });
  res.end(JSON.stringify(payload));
}

function sendOAuthError(
  res: http.ServerResponse,
  status: number,
  error: string,
  errorDescription?: string,
): void {
  sendJson(res, status, {
    error,
    ...(errorDescription ? { error_description: errorDescription } : {}),
  });
}

export async function startMockOAuthMcpServer(
  opts: MockOAuthServerOptions = {},
): Promise<MockOAuthMcpServer> {
  const clients = new Map<string, RegisteredClient>();
  const authCodes = new Map<string, AuthCodeRecord>();
  const accessTokens = new Map<string, TokenRecord>();
  const refreshTokens = new Map<string, TokenRecord>();

  if (opts.preRegisteredClient) {
    clients.set(opts.preRegisteredClient.clientId, {
      clientId: opts.preRegisteredClient.clientId,
      ...(opts.preRegisteredClient.clientSecret
        ? { clientSecret: opts.preRegisteredClient.clientSecret }
        : {}),
      redirectUris: [],
      tokenEndpointAuthMethod: opts.preRegisteredClient.clientSecret
        ? "client_secret_post"
        : "none",
    });
  }

  let clientSeq = 0;
  let tokenSeq = 0;
  const authorizeRequests: AuthorizeRequestLog[] = [];
  let refreshCount = 0;
  let registerCount = 0;
  let tokenExchangeCount = 0;
  let baseUrl = "";

  const ttlSec = opts.accessTokenTtlSec ?? 3600;

  const issueTokens = (clientId: string, scope?: string, reuseRefresh?: string): TokenRecord => {
    tokenSeq += 1;
    const accessToken = `mock-access-${tokenSeq}-${crypto.randomBytes(8).toString("hex")}`;
    const refreshToken =
      reuseRefresh ?? `mock-refresh-${tokenSeq}-${crypto.randomBytes(8).toString("hex")}`;
    const record: TokenRecord = {
      accessToken,
      refreshToken,
      clientId,
      ...(scope ? { scope } : {}),
      expiresAtMs: Date.now() + ttlSec * 1000,
      revoked: false,
    };
    accessTokens.set(accessToken, record);
    refreshTokens.set(refreshToken, record);
    return record;
  };

  const server = http.createServer(async (req, res) => {
    const reqUrl = new URL(req.url ?? "/", baseUrl || "http://127.0.0.1");
    const pathname = reqUrl.pathname;
    const method = (req.method ?? "GET").toUpperCase();

    if (
      method === "GET" &&
      (pathname === "/.well-known/oauth-protected-resource" ||
        pathname === "/.well-known/oauth-protected-resource/mcp")
    ) {
      sendJson(res, 200, {
        resource: `${baseUrl}/mcp`,
        authorization_servers: [baseUrl],
        scopes_supported: ["mcp:read", "mcp:write"],
        bearer_methods_supported: ["header"],
      });
      return;
    }

    if (method === "GET" && pathname === "/.well-known/oauth-authorization-server") {
      sendJson(res, 200, {
        issuer: baseUrl,
        authorization_endpoint: `${baseUrl}/authorize`,
        token_endpoint: `${baseUrl}/token`,
        registration_endpoint: `${baseUrl}/register`,
        response_types_supported: ["code"],
        grant_types_supported: ["authorization_code", "refresh_token"],
        code_challenge_methods_supported: ["S256"],
        token_endpoint_auth_methods_supported: [
          "none",
          "client_secret_post",
          "client_secret_basic",
        ],
        scopes_supported: ["mcp:read", "mcp:write"],
      });
      return;
    }

    if (method === "POST" && pathname === "/register") {
      const raw = await readBody(req);
      let body: Record<string, unknown>;
      try {
        body = JSON.parse(raw) as Record<string, unknown>;
      } catch {
        sendOAuthError(res, 400, "invalid_client_metadata", "Invalid JSON body");
        return;
      }

      const redirectUris = Array.isArray(body.redirect_uris)
        ? body.redirect_uris.filter((u): u is string => typeof u === "string")
        : [];
      if (redirectUris.length === 0) {
        sendOAuthError(res, 400, "invalid_redirect_uri", "redirect_uris is required");
        return;
      }

      clientSeq += 1;
      registerCount += 1;
      const clientId = `dcr-client-${clientSeq}`;
      const authMethod =
        typeof body.token_endpoint_auth_method === "string"
          ? body.token_endpoint_auth_method
          : "none";
      const clientSecret =
        authMethod === "none" ? undefined : `dcr-secret-${crypto.randomBytes(8).toString("hex")}`;

      clients.set(clientId, {
        clientId,
        ...(clientSecret ? { clientSecret } : {}),
        redirectUris,
        tokenEndpointAuthMethod: authMethod,
      });

      sendJson(res, 201, {
        client_id: clientId,
        ...(clientSecret ? { client_secret: clientSecret } : {}),
        client_id_issued_at: Math.floor(Date.now() / 1000),
        redirect_uris: redirectUris,
        token_endpoint_auth_method: authMethod,
        grant_types: body.grant_types ?? ["authorization_code", "refresh_token"],
        response_types: body.response_types ?? ["code"],
      });
      return;
    }

    if (method === "GET" && pathname === "/authorize") {
      const clientId = reqUrl.searchParams.get("client_id") ?? "";
      const redirectUri = reqUrl.searchParams.get("redirect_uri") ?? "";
      const responseType = reqUrl.searchParams.get("response_type") ?? "";
      const codeChallenge = reqUrl.searchParams.get("code_challenge") ?? "";
      const codeChallengeMethod = reqUrl.searchParams.get("code_challenge_method") ?? "";
      const state = reqUrl.searchParams.get("state") ?? undefined;
      const scope = reqUrl.searchParams.get("scope") ?? undefined;
      const resource = reqUrl.searchParams.get("resource") ?? undefined;

      if (!clientId || !clients.has(clientId)) {
        sendOAuthError(res, 400, "unauthorized_client", "Unknown client_id");
        return;
      }
      if (responseType !== "code") {
        sendOAuthError(res, 400, "unsupported_response_type", "Expected response_type=code");
        return;
      }
      if (!codeChallenge || codeChallengeMethod !== "S256") {
        sendOAuthError(res, 400, "invalid_request", "PKCE S256 code_challenge is required");
        return;
      }
      if (!redirectUri) {
        sendOAuthError(res, 400, "invalid_request", "redirect_uri is required");
        return;
      }

      authorizeRequests.push({
        clientId,
        redirectUri,
        codeChallenge,
        codeChallengeMethod,
        ...(state ? { state } : {}),
        ...(scope ? { scope } : {}),
        ...(resource ? { resource } : {}),
      });

      const code = `authcode-${crypto.randomBytes(12).toString("hex")}`;
      authCodes.set(code, {
        code,
        clientId,
        redirectUri,
        codeChallenge,
        ...(scope ? { scope } : {}),
        ...(resource ? { resource } : {}),
      });

      const target = new URL(redirectUri);
      target.searchParams.set("code", code);
      if (state) {
        target.searchParams.set("state", state);
      }

      res.writeHead(302, {
        Location: target.toString(),
        Connection: "close",
      });
      res.end();
      return;
    }

    if (method === "POST" && pathname === "/token") {
      const raw = await readBody(req);
      const params = new URLSearchParams(raw);

      let clientId = params.get("client_id") ?? undefined;
      let clientSecret = params.get("client_secret") ?? undefined;
      const authHeader = req.headers.authorization;
      if (authHeader && authHeader.startsWith("Basic ")) {
        const decoded = Buffer.from(authHeader.slice(6), "base64").toString("utf8");
        const colonIdx = decoded.indexOf(":");
        if (colonIdx !== -1) {
          clientId = decoded.slice(0, colonIdx);
          clientSecret = decoded.slice(colonIdx + 1);
        }
      }

      const client = clientId ? clients.get(clientId) : undefined;
      if (!client) {
        sendOAuthError(res, 401, "invalid_client", "Unknown client");
        return;
      }
      if (client.clientSecret && client.clientSecret !== clientSecret) {
        sendOAuthError(res, 401, "invalid_client", "Invalid client_secret");
        return;
      }

      const grantType = params.get("grant_type");
      if (grantType === "authorization_code") {
        const code = params.get("code") ?? "";
        const redirectUri = params.get("redirect_uri") ?? "";
        const codeVerifier = params.get("code_verifier") ?? "";

        const codeRecord = authCodes.get(code);
        authCodes.delete(code);
        if (!codeRecord) {
          sendOAuthError(res, 400, "invalid_grant", "Unknown or already used authorization code");
          return;
        }
        if (codeRecord.clientId !== client.clientId || codeRecord.redirectUri !== redirectUri) {
          sendOAuthError(res, 400, "invalid_grant", "client_id or redirect_uri mismatch");
          return;
        }

        const expectedChallenge = crypto
          .createHash("sha256")
          .update(codeVerifier)
          .digest("base64url");
        if (expectedChallenge !== codeRecord.codeChallenge) {
          sendOAuthError(res, 400, "invalid_grant", "PKCE code_verifier mismatch");
          return;
        }

        tokenExchangeCount += 1;
        const issued = issueTokens(client.clientId, codeRecord.scope ?? "mcp:read mcp:write");
        sendJson(res, 200, {
          access_token: issued.accessToken,
          refresh_token: issued.refreshToken,
          token_type: "Bearer",
          expires_in: ttlSec,
          scope: issued.scope,
        });
        return;
      }

      if (grantType === "refresh_token") {
        const refreshToken = params.get("refresh_token") ?? "";
        const existing = refreshTokens.get(refreshToken);
        if (!existing || existing.clientId !== client.clientId) {
          sendOAuthError(res, 400, "invalid_grant", "Invalid refresh_token");
          return;
        }

        refreshCount += 1;
        const issued = issueTokens(
          client.clientId,
          existing.scope,
          opts.omitRefreshOnRefresh ? existing.refreshToken : undefined,
        );
        sendJson(res, 200, {
          access_token: issued.accessToken,
          ...(opts.omitRefreshOnRefresh ? {} : { refresh_token: issued.refreshToken }),
          token_type: "Bearer",
          expires_in: ttlSec,
          scope: issued.scope,
        });
        return;
      }

      sendOAuthError(res, 400, "unsupported_grant_type", `Unsupported grant_type: ${grantType}`);
      return;
    }

    if (pathname === "/mcp") {
      const authHeader = req.headers.authorization ?? "";
      const bearerMatch = /^Bearer\s+(.+)$/i.exec(authHeader);
      const tokenStr = bearerMatch?.[1]?.trim();
      const tokenRecord = tokenStr ? accessTokens.get(tokenStr) : undefined;

      if (!tokenRecord || tokenRecord.revoked || Date.now() > tokenRecord.expiresAtMs) {
        res.writeHead(401, {
          "Content-Type": "application/json",
          "WWW-Authenticate": `Bearer resource_metadata="${baseUrl}/.well-known/oauth-protected-resource", scope="mcp:read mcp:write"`,
          Connection: "close",
        });
        res.end(JSON.stringify({ error: "unauthorized" }));
        return;
      }

      if (method === "GET") {
        res.writeHead(405, { Connection: "close" });
        res.end();
        return;
      }

      if (method === "POST") {
        const mcpServer = createMockMcpServer();
        const transport = new StreamableHTTPServerTransport({
          sessionIdGenerator: undefined,
          enableJsonResponse: true,
        });
        res.on("close", () => {
          void transport.close().catch(() => {});
          void mcpServer.close().catch(() => {});
        });
        await mcpServer.connect(transport);
        await transport.handleRequest(req, res);
        return;
      }

      res.writeHead(405, { Connection: "close" });
      res.end();
      return;
    }

    res.writeHead(404, { "Content-Type": "text/plain", Connection: "close" });
    res.end("Not found");
  });

  await new Promise<void>((resolve) => {
    server.listen(0, "127.0.0.1", () => resolve());
  });

  const addr = server.address();
  if (!addr || typeof addr === "string") {
    server.close();
    throw new Error("Failed to bind mock OAuth MCP server");
  }
  baseUrl = `http://127.0.0.1:${addr.port}`;

  return {
    baseUrl,
    mcpUrl: `${baseUrl}/mcp`,
    authorizeRequests,
    get refreshCount() {
      return refreshCount;
    },
    get registerCount() {
      return registerCount;
    },
    get tokenExchangeCount() {
      return tokenExchangeCount;
    },
    revokeAllAccessTokens() {
      for (const rec of accessTokens.values()) {
        rec.revoked = true;
      }
    },
    async close() {
      await new Promise<void>((resolve) => {
        server.close(() => resolve());
        server.closeAllConnections?.();
      });
    },
  };
}
