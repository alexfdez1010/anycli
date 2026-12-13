import { spawn } from "node:child_process";
import crypto from "node:crypto";
import http from "node:http";
import path from "node:path";
import type {
  OAuthClientProvider,
  OAuthDiscoveryState,
} from "@modelcontextprotocol/sdk/client/auth.js";
import type {
  OAuthClientInformationMixed,
  OAuthClientMetadata,
  OAuthTokens,
} from "@modelcontextprotocol/sdk/shared/auth.js";
import { AnycliError } from "../core/errors.js";
import { withFileLock } from "../core/lock.js";
import type { AnycliPaths } from "../core/paths.js";
import type { McpServerConfig } from "../types/mcp.js";
import type { CredentialStore, StoredOAuthCredentialRecord } from "./store.js";

export type OAuthProviderMode = "background" | "login";

export interface AnycliOAuthProviderOptions {
  server: McpServerConfig;
  credentialStore: CredentialStore;
  mode: OAuthProviderMode;
  redirectPort?: number;
  onAuthorizationUrl?: (url: URL) => void | Promise<void>;
}

export interface LoopbackCallbackServerOptions {
  port?: number;
  expectedState?: string | (() => string | undefined);
  timeoutMs?: number;
}

export interface LoopbackCallbackResult {
  code: string;
  state?: string;
}

export interface LoopbackCallbackServer {
  callbackUrl: string;
  waitForCode(): Promise<LoopbackCallbackResult>;
  close(): Promise<void>;
}

function escapeHtml(text: string): string {
  return text
    .replace(/&/g, "&amp;")
    .replace(/</g, "&lt;")
    .replace(/>/g, "&gt;")
    .replace(/"/g, "&quot;")
    .replace(/'/g, "&#39;");
}

function renderCallbackHtml(title: string, body: string, isError: boolean): string {
  const accent = isError ? "#dc2626" : "#16a34a";
  return `<!doctype html>
<html lang="en">
<head>
  <meta charset="utf-8" />
  <title>${escapeHtml(title)}</title>
  <style>
    body { font-family: -apple-system, BlinkMacSystemFont, "Segoe UI", sans-serif; margin: 3rem auto; max-width: 34rem; padding: 0 1.25rem; color: #111827; }
    .card { border: 1px solid #e5e7eb; border-top: 4px solid ${accent}; border-radius: 8px; padding: 1.5rem; }
    h1 { margin: 0 0 0.75rem 0; font-size: 1.25rem; color: ${accent}; }
    p { margin: 0; line-height: 1.5; color: #374151; }
  </style>
</head>
<body>
  <div class="card">
    <h1>${escapeHtml(title)}</h1>
    <p>${escapeHtml(body)}</p>
  </div>
</body>
</html>`;
}

/**
 * Starts an ephemeral loopback HTTP server on 127.0.0.1 to receive OAuth 2.1 authorization codes.
 */
export async function startLoopbackCallbackServer(
  opts: LoopbackCallbackServerOptions = {},
): Promise<LoopbackCallbackServer> {
  const timeoutMs = opts.timeoutMs ?? 120_000;
  let settled = false;
  let closed = false;
  let timer: NodeJS.Timeout | undefined;

  let resolveWait!: (result: LoopbackCallbackResult) => void;
  let rejectWait!: (err: Error) => void;
  const waitPromise = new Promise<LoopbackCallbackResult>((resolve, reject) => {
    resolveWait = resolve;
    rejectWait = reject;
  });
  // Prevent unhandled rejection if caller closes before awaiting waitForCode()
  waitPromise.catch(() => {});

  const finishWithError = (err: Error) => {
    if (settled) return;
    settled = true;
    if (timer) {
      clearTimeout(timer);
      timer = undefined;
    }
    rejectWait(err);
  };

  const finishWithSuccess = (result: LoopbackCallbackResult) => {
    if (settled) return;
    settled = true;
    if (timer) {
      clearTimeout(timer);
      timer = undefined;
    }
    resolveWait(result);
  };

  const server = http.createServer((req, res) => {
    const base = `http://127.0.0.1:${opts.port ?? 80}`;
    const reqUrl = new URL(req.url ?? "/", base);

    if (reqUrl.pathname !== "/callback") {
      res.writeHead(404, { "Content-Type": "text/plain; charset=utf-8", Connection: "close" });
      res.end("Not found");
      return;
    }

    const oauthError = reqUrl.searchParams.get("error");
    const oauthErrorDesc = reqUrl.searchParams.get("error_description");
    if (oauthError) {
      const detail = oauthErrorDesc ? `${oauthError}: ${oauthErrorDesc}` : oauthError;
      res.writeHead(400, { "Content-Type": "text/html; charset=utf-8", Connection: "close" });
      res.end(renderCallbackHtml("Authentication failed", detail, true));
      finishWithError(
        new AnycliError("AUTH_REQUIRED", `OAuth authorization failed: ${detail}`, {
          details: { error: oauthError, errorDescription: oauthErrorDesc },
        }),
      );
      return;
    }

    const code = reqUrl.searchParams.get("code");
    if (!code) {
      res.writeHead(400, { "Content-Type": "text/html; charset=utf-8", Connection: "close" });
      res.end(renderCallbackHtml("Authentication failed", "Missing authorization code in callback.", true));
      finishWithError(new AnycliError("AUTH_REQUIRED", "OAuth callback did not include an authorization code"));
      return;
    }

    const state = reqUrl.searchParams.get("state") ?? undefined;
    const expectedState =
      typeof opts.expectedState === "function" ? opts.expectedState() : opts.expectedState;
    if (expectedState !== undefined && state !== expectedState) {
      res.writeHead(400, { "Content-Type": "text/html; charset=utf-8", Connection: "close" });
      res.end(renderCallbackHtml("Authentication failed", "Invalid OAuth state parameter.", true));
      finishWithError(
        new AnycliError("AUTH_REQUIRED", "OAuth callback state mismatch (possible CSRF attempt)"),
      );
      return;
    }

    res.writeHead(200, { "Content-Type": "text/html; charset=utf-8", Connection: "close" });
    res.end(
      renderCallbackHtml(
        "Authentication complete",
        "You can close this browser tab and return to anycli.",
        false,
      ),
    );
    finishWithSuccess({ code, ...(state !== undefined ? { state } : {}) });
  });

  await new Promise<void>((resolve, reject) => {
    const onListenError = (err: Error) => {
      reject(
        new AnycliError("IO_ERROR", `Failed to start loopback OAuth server: ${err.message}`, {
          cause: err,
        }),
      );
    };
    server.once("error", onListenError);
    server.listen(opts.port ?? 0, "127.0.0.1", () => {
      server.removeListener("error", onListenError);
      resolve();
    });
  });

  const address = server.address();
  if (!address || typeof address === "string") {
    server.close();
    throw new AnycliError("IO_ERROR", "Unable to determine bound loopback OAuth port");
  }
  const callbackUrl = `http://127.0.0.1:${address.port}/callback`;

  if (timeoutMs > 0) {
    timer = setTimeout(() => {
      finishWithError(
        new AnycliError("AUTH_REQUIRED", `Timed out waiting for OAuth callback after ${timeoutMs}ms`),
      );
    }, timeoutMs);
    timer.unref?.();
  }

  const close = async () => {
    if (closed) return;
    closed = true;
    if (timer) {
      clearTimeout(timer);
      timer = undefined;
    }
    if (!settled) {
      finishWithError(new AnycliError("AUTH_REQUIRED", "OAuth callback server closed before completion"));
    }
    await new Promise<void>((resolve) => {
      server.close(() => resolve());
      server.closeAllConnections?.();
    });
  };

  return {
    callbackUrl,
    waitForCode: () => waitPromise,
    close,
  };
}

/**
 * Serializes OAuth token refresh per server across concurrent CLI processes.
 */
export async function withOAuthRefreshLock<T>(
  paths: AnycliPaths,
  serverName: string,
  fn: () => Promise<T>,
): Promise<T> {
  const safeName = serverName.replace(/[^a-zA-Z0-9._-]/g, "_");
  const lockFile = path.join(paths.locksDir, `oauth-${safeName}.lock`);
  return withFileLock(lockFile, fn);
}

/**
 * Best-effort cross-platform browser launcher for interactive OAuth login.
 */
export function openBrowserUrl(url: string): void {
  let command: string;
  let args: string[];
  if (process.platform === "darwin") {
    command = "open";
    args = [url];
  } else if (process.platform === "win32") {
    command = "cmd";
    args = ["/c", "start", "", url];
  } else {
    command = "xdg-open";
    args = [url];
  }

  try {
    const child = spawn(command, args, {
      detached: true,
      stdio: "ignore",
    });
    child.on("error", () => {
      // Ignore spawn errors; caller also surfaces the URL to stderr
    });
    child.unref();
  } catch {
    // Ignore errors when no browser opener is available
  }
}

/**
 * MCP SDK OAuthClientProvider backed by anycli's encrypted CredentialStore.
 */
export class AnycliOAuthProvider implements OAuthClientProvider {
  public readonly mode: OAuthProviderMode;
  public lastAuthorizationUrl?: URL;

  private readonly server: McpServerConfig;
  private readonly credentialStore: CredentialStore;
  private readonly redirectPort: number;
  private readonly onAuthorizationUrl?: (url: URL) => void | Promise<void>;
  private expectedState?: string;

  constructor(options: AnycliOAuthProviderOptions) {
    this.server = options.server;
    this.credentialStore = options.credentialStore;
    this.mode = options.mode;
    this.onAuthorizationUrl = options.onAuthorizationUrl;

    const configuredPort =
      options.server.auth.type === "oauth" ? options.server.auth.callbackPort : undefined;
    this.redirectPort = options.redirectPort ?? configuredPort ?? 0;
  }

  get redirectUrl(): string {
    return `http://127.0.0.1:${this.redirectPort}/callback`;
  }

  get clientMetadata(): OAuthClientMetadata {
    const stored = this.credentialStore.get(this.server.name);
    const configuredSecret =
      this.server.auth.type === "oauth" ? this.server.auth.clientSecret : undefined;
    const hasSecret = Boolean(configuredSecret || stored?.clientSecret);
    const scopes = this.server.auth.type === "oauth" ? this.server.auth.scopes : undefined;

    return {
      client_name: "anycli",
      redirect_uris: [this.redirectUrl],
      grant_types: ["authorization_code", "refresh_token"],
      response_types: ["code"],
      token_endpoint_auth_method: hasSecret ? "client_secret_post" : "none",
      ...(scopes && scopes.length > 0 ? { scope: scopes.join(" ") } : {}),
    };
  }

  getExpectedState(): string | undefined {
    return this.expectedState;
  }

  state(): string {
    const value = crypto.randomBytes(32).toString("hex");
    this.expectedState = value;
    return value;
  }

  clientInformation(): OAuthClientInformationMixed | undefined {
    const stored = this.credentialStore.get(this.server.name);
    const configuredId =
      this.server.auth.type === "oauth" ? this.server.auth.clientId : undefined;
    const configuredSecret =
      this.server.auth.type === "oauth" ? this.server.auth.clientSecret : undefined;

    if (configuredId) {
      return {
        client_id: configuredId,
        ...(configuredSecret ? { client_secret: configuredSecret } : {}),
        ...(stored?.clientIssuer ? { issuer: stored.clientIssuer } : {}),
      };
    }

    if (!stored?.clientId) {
      return undefined;
    }

    return {
      client_id: stored.clientId,
      ...(stored.clientSecret ? { client_secret: stored.clientSecret } : {}),
      ...(stored.clientIdIssuedAt !== undefined
        ? { client_id_issued_at: stored.clientIdIssuedAt }
        : {}),
      ...(stored.clientSecretExpiresAt !== undefined
        ? { client_secret_expires_at: stored.clientSecretExpiresAt }
        : {}),
      ...(stored.clientIssuer ? { issuer: stored.clientIssuer } : {}),
      ...(stored.tokenEndpointAuthMethod
        ? { token_endpoint_auth_method: stored.tokenEndpointAuthMethod }
        : {}),
    };
  }

  saveClientInformation(clientInformation: OAuthClientInformationMixed): void {
    const existing = this.credentialStore.get(this.server.name);
    const tokenEndpointAuthMethod =
      "token_endpoint_auth_method" in clientInformation &&
      typeof clientInformation.token_endpoint_auth_method === "string"
        ? clientInformation.token_endpoint_auth_method
        : existing?.tokenEndpointAuthMethod;

    const next: StoredOAuthCredentialRecord = {
      serverName: this.server.name,
      serverUrl: this.server.url ?? existing?.serverUrl ?? "",
      accessToken: existing?.accessToken ?? "",
      ...(existing?.refreshToken ? { refreshToken: existing.refreshToken } : {}),
      ...(existing?.tokenType ? { tokenType: existing.tokenType } : {}),
      ...(existing?.expiresAt ? { expiresAt: existing.expiresAt } : {}),
      ...(existing?.scope ? { scope: existing.scope } : {}),
      ...(existing?.codeVerifier ? { codeVerifier: existing.codeVerifier } : {}),
      ...(existing?.issuer ? { issuer: existing.issuer } : {}),
      ...(existing?.discoveryState ? { discoveryState: existing.discoveryState } : {}),
      clientId: clientInformation.client_id,
      ...(clientInformation.client_secret !== undefined
        ? { clientSecret: clientInformation.client_secret }
        : existing?.clientSecret !== undefined
          ? { clientSecret: existing.clientSecret }
          : {}),
      ...(clientInformation.client_id_issued_at !== undefined
        ? { clientIdIssuedAt: clientInformation.client_id_issued_at }
        : {}),
      ...(clientInformation.client_secret_expires_at !== undefined
        ? { clientSecretExpiresAt: clientInformation.client_secret_expires_at }
        : {}),
      ...(clientInformation.issuer !== undefined ? { clientIssuer: clientInformation.issuer } : {}),
      ...(tokenEndpointAuthMethod ? { tokenEndpointAuthMethod } : {}),
      updatedAt: new Date().toISOString(),
    };

    this.credentialStore.set(next);
  }

  tokens(): OAuthTokens | undefined {
    const stored = this.credentialStore.get(this.server.name);
    if (!stored || !stored.accessToken) {
      return undefined;
    }

    let expiresIn: number | undefined;
    if (stored.expiresAt) {
      const expiresAtMs = Date.parse(stored.expiresAt);
      if (Number.isFinite(expiresAtMs)) {
        expiresIn = Math.max(0, Math.floor((expiresAtMs - Date.now()) / 1000));
      }
    }

    return {
      access_token: stored.accessToken,
      token_type: stored.tokenType ?? "Bearer",
      ...(stored.refreshToken ? { refresh_token: stored.refreshToken } : {}),
      ...(stored.scope ? { scope: stored.scope } : {}),
      ...(expiresIn !== undefined ? { expires_in: expiresIn } : {}),
      ...(stored.issuer ? { issuer: stored.issuer } : {}),
    };
  }

  saveTokens(tokens: OAuthTokens): void {
    const existing = this.credentialStore.get(this.server.name);
    const expiresAt =
      tokens.expires_in !== undefined && Number.isFinite(tokens.expires_in)
        ? new Date(Date.now() + tokens.expires_in * 1000).toISOString()
        : undefined;
    const refreshToken = tokens.refresh_token ?? existing?.refreshToken;
    const issuer = tokens.issuer ?? existing?.issuer;
    const scope = tokens.scope ?? existing?.scope;

    const next: StoredOAuthCredentialRecord = {
      serverName: this.server.name,
      serverUrl: this.server.url ?? existing?.serverUrl ?? "",
      accessToken: tokens.access_token,
      tokenType: tokens.token_type || existing?.tokenType || "Bearer",
      ...(refreshToken ? { refreshToken } : {}),
      ...(expiresAt ? { expiresAt } : {}),
      ...(scope ? { scope } : {}),
      ...(existing?.clientId ? { clientId: existing.clientId } : {}),
      ...(existing?.clientSecret ? { clientSecret: existing.clientSecret } : {}),
      ...(existing?.clientIssuer ? { clientIssuer: existing.clientIssuer } : {}),
      ...(existing?.clientIdIssuedAt !== undefined
        ? { clientIdIssuedAt: existing.clientIdIssuedAt }
        : {}),
      ...(existing?.clientSecretExpiresAt !== undefined
        ? { clientSecretExpiresAt: existing.clientSecretExpiresAt }
        : {}),
      ...(existing?.tokenEndpointAuthMethod
        ? { tokenEndpointAuthMethod: existing.tokenEndpointAuthMethod }
        : {}),
      ...(existing?.codeVerifier ? { codeVerifier: existing.codeVerifier } : {}),
      ...(issuer ? { issuer } : {}),
      ...(existing?.discoveryState ? { discoveryState: existing.discoveryState } : {}),
      updatedAt: new Date().toISOString(),
    };

    this.credentialStore.set(next);
  }

  saveCodeVerifier(codeVerifier: string): void {
    const existing = this.credentialStore.get(this.server.name);
    const next: StoredOAuthCredentialRecord = {
      serverName: this.server.name,
      serverUrl: this.server.url ?? existing?.serverUrl ?? "",
      accessToken: existing?.accessToken ?? "",
      ...(existing?.refreshToken ? { refreshToken: existing.refreshToken } : {}),
      ...(existing?.tokenType ? { tokenType: existing.tokenType } : {}),
      ...(existing?.expiresAt ? { expiresAt: existing.expiresAt } : {}),
      ...(existing?.scope ? { scope: existing.scope } : {}),
      ...(existing?.clientId ? { clientId: existing.clientId } : {}),
      ...(existing?.clientSecret ? { clientSecret: existing.clientSecret } : {}),
      ...(existing?.clientIssuer ? { clientIssuer: existing.clientIssuer } : {}),
      ...(existing?.clientIdIssuedAt !== undefined
        ? { clientIdIssuedAt: existing.clientIdIssuedAt }
        : {}),
      ...(existing?.clientSecretExpiresAt !== undefined
        ? { clientSecretExpiresAt: existing.clientSecretExpiresAt }
        : {}),
      ...(existing?.tokenEndpointAuthMethod
        ? { tokenEndpointAuthMethod: existing.tokenEndpointAuthMethod }
        : {}),
      ...(existing?.issuer ? { issuer: existing.issuer } : {}),
      ...(existing?.discoveryState ? { discoveryState: existing.discoveryState } : {}),
      codeVerifier,
      updatedAt: new Date().toISOString(),
    };

    this.credentialStore.set(next);
  }

  codeVerifier(): string {
    const existing = this.credentialStore.get(this.server.name);
    if (!existing?.codeVerifier) {
      throw new AnycliError(
        "AUTH_REQUIRED",
        `Missing PKCE code verifier for MCP server "${this.server.name}"`,
        { hint: `Run: anycli mcp login ${this.server.name}` },
      );
    }
    return existing.codeVerifier;
  }

  saveDiscoveryState(state: OAuthDiscoveryState): void {
    const existing = this.credentialStore.get(this.server.name);
    const next: StoredOAuthCredentialRecord = {
      serverName: this.server.name,
      serverUrl: this.server.url ?? existing?.serverUrl ?? "",
      accessToken: existing?.accessToken ?? "",
      ...(existing?.refreshToken ? { refreshToken: existing.refreshToken } : {}),
      ...(existing?.tokenType ? { tokenType: existing.tokenType } : {}),
      ...(existing?.expiresAt ? { expiresAt: existing.expiresAt } : {}),
      ...(existing?.scope ? { scope: existing.scope } : {}),
      ...(existing?.clientId ? { clientId: existing.clientId } : {}),
      ...(existing?.clientSecret ? { clientSecret: existing.clientSecret } : {}),
      ...(existing?.clientIssuer ? { clientIssuer: existing.clientIssuer } : {}),
      ...(existing?.clientIdIssuedAt !== undefined
        ? { clientIdIssuedAt: existing.clientIdIssuedAt }
        : {}),
      ...(existing?.clientSecretExpiresAt !== undefined
        ? { clientSecretExpiresAt: existing.clientSecretExpiresAt }
        : {}),
      ...(existing?.tokenEndpointAuthMethod
        ? { tokenEndpointAuthMethod: existing.tokenEndpointAuthMethod }
        : {}),
      ...(existing?.codeVerifier ? { codeVerifier: existing.codeVerifier } : {}),
      ...(existing?.issuer ? { issuer: existing.issuer } : {}),
      discoveryState: state as unknown as Record<string, unknown>,
      updatedAt: new Date().toISOString(),
    };

    this.credentialStore.set(next);
  }

  discoveryState(): OAuthDiscoveryState | undefined {
    const existing = this.credentialStore.get(this.server.name);
    if (!existing?.discoveryState) {
      return undefined;
    }
    return existing.discoveryState as unknown as OAuthDiscoveryState;
  }

  invalidateCredentials(
    scope: "all" | "client" | "tokens" | "verifier" | "discovery",
  ): void {
    if (scope === "all") {
      this.credentialStore.delete(this.server.name);
      return;
    }

    const existing = this.credentialStore.get(this.server.name);
    if (!existing) {
      return;
    }

    const next: StoredOAuthCredentialRecord = {
      ...existing,
      updatedAt: new Date().toISOString(),
    };

    if (scope === "client") {
      delete next.clientId;
      delete next.clientSecret;
      delete next.clientIssuer;
      delete next.clientIdIssuedAt;
      delete next.clientSecretExpiresAt;
      delete next.tokenEndpointAuthMethod;
    } else if (scope === "tokens") {
      next.accessToken = "";
      delete next.refreshToken;
      delete next.tokenType;
      delete next.expiresAt;
      delete next.scope;
      delete next.issuer;
    } else if (scope === "verifier") {
      delete next.codeVerifier;
    } else if (scope === "discovery") {
      delete next.discoveryState;
    }

    this.credentialStore.set(next);
  }

  async redirectToAuthorization(authorizationUrl: URL): Promise<void> {
    if (authorizationUrl.protocol !== "http:" && authorizationUrl.protocol !== "https:") {
      throw new AnycliError(
        "VALIDATION_ERROR",
        `Refusing OAuth authorization URL with unsupported scheme "${authorizationUrl.protocol}"`,
      );
    }

    this.lastAuthorizationUrl = authorizationUrl;

    if (this.mode === "background") {
      throw new AnycliError(
        "AUTH_REQUIRED",
        `OAuth login required for MCP server "${this.server.name}"`,
        {
          hint: `Run: anycli mcp login ${this.server.name}`,
          details: { server: this.server.name },
        },
      );
    }

    if (this.onAuthorizationUrl) {
      await this.onAuthorizationUrl(authorizationUrl);
    }
  }
}
