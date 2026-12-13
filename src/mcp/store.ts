import { z } from "zod";
import { AnycliError } from "../core/errors.js";
import type { AnycliPaths } from "../core/paths.js";
import { EncryptedVault, ensureMasterKey } from "../crypto/index.js";
import type {
  McpAuthConfig,
  McpAuthStatus,
  McpServerConfig,
  RedactedMcpServerConfig,
  StoredOAuthCredential,
} from "../types/mcp.js";

const McpAuthConfigSchema: z.ZodType<McpAuthConfig> = z.discriminatedUnion("type", [
  z.object({ type: z.literal("none") }),
  z.object({
    type: z.literal("bearer"),
    token: z.string().optional(),
    tokenEnv: z.string().optional(),
  }),
  z.object({
    type: z.literal("oauth"),
    clientId: z.string().optional(),
    clientSecret: z.string().optional(),
    scopes: z.array(z.string()).optional(),
    callbackPort: z.number().int().positive().max(65535).optional(),
  }),
]);

export const McpServerConfigSchema: z.ZodType<McpServerConfig> = z.object({
  name: z.string().min(1),
  transport: z.enum(["stdio", "http", "sse"]),
  enabled: z.boolean(),
  description: z.string().optional(),
  tags: z.array(z.string()).optional(),
  command: z.string().optional(),
  args: z.array(z.string()).optional(),
  env: z.record(z.string()).optional(),
  cwd: z.string().optional(),
  url: z.string().optional(),
  headers: z.record(z.string()).optional(),
  headerEnv: z.record(z.string()).optional(),
  auth: McpAuthConfigSchema,
  timeoutMs: z.number().int().positive().optional(),
  createdAt: z.string(),
  updatedAt: z.string(),
});

interface ServersVaultPayload {
  version: number;
  servers: Record<string, McpServerConfig>;
}

const ServersVaultPayloadSchema: z.ZodType<ServersVaultPayload> = z.object({
  version: z.literal(1),
  servers: z.record(McpServerConfigSchema),
});

/**
 * Stored OAuth credential record, allowing optional SDK metadata fields
 * (such as issuer or discovery state) to persist alongside StoredOAuthCredential.
 */
export interface StoredOAuthCredentialRecord extends StoredOAuthCredential {
  issuer?: string;
  clientIssuer?: string;
  clientIdIssuedAt?: number;
  clientSecretExpiresAt?: number;
  tokenEndpointAuthMethod?: string;
  discoveryState?: Record<string, unknown>;
}

const StoredOAuthCredentialSchema = z
  .object({
    serverName: z.string().min(1),
    serverUrl: z.string(),
    accessToken: z.string(),
    refreshToken: z.string().optional(),
    tokenType: z.string().optional(),
    expiresAt: z.string().optional(),
    scope: z.string().optional(),
    clientId: z.string().optional(),
    clientSecret: z.string().optional(),
    codeVerifier: z.string().optional(),
    updatedAt: z.string(),
    issuer: z.string().optional(),
    clientIssuer: z.string().optional(),
    clientIdIssuedAt: z.number().optional(),
    clientSecretExpiresAt: z.number().optional(),
    tokenEndpointAuthMethod: z.string().optional(),
    discoveryState: z.record(z.unknown()).optional(),
  })
  .passthrough();

interface CredentialsVaultPayload {
  version: number;
  credentials: Record<string, StoredOAuthCredentialRecord>;
}

const CredentialsVaultPayloadSchema: z.ZodType<CredentialsVaultPayload> = z.object({
  version: z.literal(1),
  credentials: z.record(StoredOAuthCredentialSchema),
});

function defaultServersVault(): ServersVaultPayload {
  return { version: 1, servers: {} };
}

function defaultCredentialsVault(): CredentialsVaultPayload {
  return { version: 1, credentials: {} };
}

/**
 * Redacts all sensitive fields from an MCP server configuration before display or serialization.
 */
export function redactServer(server: McpServerConfig): RedactedMcpServerConfig {
  let redactedAuth: RedactedMcpServerConfig["auth"];
  if (server.auth.type === "none") {
    redactedAuth = { type: "none" };
  } else if (server.auth.type === "bearer") {
    redactedAuth = {
      type: "bearer",
      hasToken: Boolean(server.auth.token),
      ...(server.auth.tokenEnv ? { tokenEnv: server.auth.tokenEnv } : {}),
    };
  } else {
    redactedAuth = {
      type: "oauth",
      hasClientId: Boolean(server.auth.clientId),
      hasClientSecret: Boolean(server.auth.clientSecret),
      ...(server.auth.scopes ? { scopes: [...server.auth.scopes] } : {}),
      ...(server.auth.callbackPort !== undefined ? { callbackPort: server.auth.callbackPort } : {}),
    };
  }

  return {
    name: server.name,
    transport: server.transport,
    enabled: server.enabled,
    ...(server.description !== undefined ? { description: server.description } : {}),
    ...(server.tags !== undefined ? { tags: [...server.tags] } : {}),
    ...(server.command !== undefined ? { command: server.command } : {}),
    ...(server.args !== undefined ? { args: [...server.args] } : {}),
    ...(server.env !== undefined ? { envKeys: Object.keys(server.env).sort() } : {}),
    ...(server.cwd !== undefined ? { cwd: server.cwd } : {}),
    ...(server.url !== undefined ? { url: server.url } : {}),
    ...(server.headers !== undefined ? { headerKeys: Object.keys(server.headers).sort() } : {}),
    ...(server.headerEnv !== undefined ? { headerEnv: { ...server.headerEnv } } : {}),
    auth: redactedAuth,
    ...(server.timeoutMs !== undefined ? { timeoutMs: server.timeoutMs } : {}),
    createdAt: server.createdAt,
    updatedAt: server.updatedAt,
  };
}

/**
 * Encrypted store for MCP server definitions.
 */
export class ServerStore {
  private readonly vault: EncryptedVault<ServersVaultPayload>;

  constructor(paths: AnycliPaths, keyProvider?: () => Buffer) {
    const resolveKey = keyProvider ?? (() => ensureMasterKey(paths, { createIfMissing: true }));
    this.vault = new EncryptedVault<ServersVaultPayload>(
      paths.serversVaultFile,
      "anycli-vault:servers",
      ServersVaultPayloadSchema,
      defaultServersVault,
      resolveKey,
    );
  }

  list(): McpServerConfig[] {
    const data = this.vault.read();
    return Object.values(data.servers).sort((a, b) => a.name.localeCompare(b.name));
  }

  get(name: string): McpServerConfig | undefined {
    const data = this.vault.read();
    return data.servers[name];
  }

  require(name: string): McpServerConfig {
    const server = this.get(name);
    if (!server) {
      throw new AnycliError("NOT_FOUND", `MCP server "${name}" not found`, {
        hint: "Run: anycli mcp list",
        details: { server: name },
      });
    }
    return server;
  }

  upsert(server: McpServerConfig): void {
    const validated = McpServerConfigSchema.safeParse(server);
    if (!validated.success) {
      throw new AnycliError("VALIDATION_ERROR", `Invalid MCP server configuration for "${server.name}"`, {
        details: validated.error.flatten(),
      });
    }
    this.vault.update((current) => ({
      version: 1,
      servers: {
        ...current.servers,
        [validated.data.name]: validated.data,
      },
    }));
  }

  remove(name: string): boolean {
    let removed = false;
    this.vault.update((current) => {
      if (!Object.prototype.hasOwnProperty.call(current.servers, name)) {
        return current;
      }
      removed = true;
      const nextServers = { ...current.servers };
      delete nextServers[name];
      return {
        version: 1,
        servers: nextServers,
      };
    });
    return removed;
  }

  setEnabled(name: string, enabled: boolean): McpServerConfig {
    let updated: McpServerConfig | undefined;
    this.vault.update((current) => {
      const existing = current.servers[name];
      if (!existing) {
        throw new AnycliError("NOT_FOUND", `MCP server "${name}" not found`, {
          hint: "Run: anycli mcp list",
          details: { server: name },
        });
      }
      updated = {
        ...existing,
        enabled,
        updatedAt: new Date().toISOString(),
      };
      return {
        version: 1,
        servers: {
          ...current.servers,
          [name]: updated,
        },
      };
    });
    if (!updated) {
      throw new AnycliError("NOT_FOUND", `MCP server "${name}" not found`);
    }
    return updated;
  }
}

/**
 * Encrypted store for OAuth credentials, tokens, client registrations, and PKCE verifiers.
 */
export class CredentialStore {
  private readonly vault: EncryptedVault<CredentialsVaultPayload>;

  constructor(paths: AnycliPaths, keyProvider?: () => Buffer) {
    const resolveKey = keyProvider ?? (() => ensureMasterKey(paths, { createIfMissing: true }));
    this.vault = new EncryptedVault<CredentialsVaultPayload>(
      paths.credentialsVaultFile,
      "anycli-vault:credentials",
      CredentialsVaultPayloadSchema,
      defaultCredentialsVault,
      resolveKey,
    );
  }

  get(serverName: string): StoredOAuthCredentialRecord | undefined {
    const data = this.vault.read();
    return data.credentials[serverName];
  }

  set(cred: StoredOAuthCredentialRecord): void {
    const validated = StoredOAuthCredentialSchema.safeParse(cred);
    if (!validated.success) {
      throw new AnycliError("VALIDATION_ERROR", `Invalid OAuth credential record for "${cred.serverName}"`, {
        details: validated.error.flatten(),
      });
    }
    this.vault.update((current) => ({
      version: 1,
      credentials: {
        ...current.credentials,
        [validated.data.serverName]: validated.data,
      },
    }));
  }

  delete(serverName: string): boolean {
    let deleted = false;
    this.vault.update((current) => {
      if (!Object.prototype.hasOwnProperty.call(current.credentials, serverName)) {
        return current;
      }
      deleted = true;
      const nextCreds = { ...current.credentials };
      delete nextCreds[serverName];
      return {
        version: 1,
        credentials: nextCreds,
      };
    });
    return deleted;
  }

  list(): StoredOAuthCredentialRecord[] {
    const data = this.vault.read();
    return Object.values(data.credentials).sort((a, b) => a.serverName.localeCompare(b.serverName));
  }

  clearAll(): void {
    this.vault.write(defaultCredentialsVault());
  }

  getAuthStatus(server: McpServerConfig): McpAuthStatus {
    if (server.auth.type === "none") {
      return {
        server: server.name,
        authType: "none",
        state: "none",
      };
    }

    if (server.auth.type === "bearer") {
      if (server.auth.token) {
        return {
          server: server.name,
          authType: "bearer",
          state: "bearer",
        };
      }
      if (server.auth.tokenEnv) {
        const hasEnvValue = Boolean(process.env[server.auth.tokenEnv]?.trim());
        return {
          server: server.name,
          authType: "bearer",
          state: "env_bearer",
          ...(hasEnvValue
            ? {}
            : { hint: `Set environment variable ${server.auth.tokenEnv} to authenticate.` }),
        };
      }
      return {
        server: server.name,
        authType: "bearer",
        state: "unauthenticated",
        hint: "Bearer authentication is configured without a token or tokenEnv.",
      };
    }

    const cred = this.get(server.name);
    const configuredScopes = server.auth.scopes;
    const scopes = cred?.scope
      ? cred.scope.split(/\s+/).filter(Boolean)
      : configuredScopes && configuredScopes.length > 0
        ? [...configuredScopes]
        : undefined;

    if (!cred || !cred.accessToken) {
      return {
        server: server.name,
        authType: "oauth",
        state: "unauthenticated",
        hasRefreshToken: Boolean(cred?.refreshToken),
        ...(scopes ? { scopes } : {}),
        hint: `Run: anycli mcp login ${server.name}`,
      };
    }

    const hasRefreshToken = Boolean(cred.refreshToken);
    const expiresAtMs = cred.expiresAt ? Date.parse(cred.expiresAt) : Number.NaN;
    const isExpired = Number.isFinite(expiresAtMs) && expiresAtMs <= Date.now();

    if (isExpired) {
      return {
        server: server.name,
        authType: "oauth",
        state: hasRefreshToken ? "expired_refreshable" : "expired",
        ...(cred.expiresAt ? { expiresAt: cred.expiresAt } : {}),
        ...(scopes ? { scopes } : {}),
        hasRefreshToken,
        ...(hasRefreshToken ? {} : { hint: `Run: anycli mcp login ${server.name}` }),
      };
    }

    return {
      server: server.name,
      authType: "oauth",
      state: "authenticated",
      ...(cred.expiresAt ? { expiresAt: cred.expiresAt } : {}),
      ...(scopes ? { scopes } : {}),
      hasRefreshToken,
    };
  }
}
