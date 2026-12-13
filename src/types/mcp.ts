export type McpTransportType = "stdio" | "http" | "sse";

export type McpAuthConfig =
  | { type: "none" }
  | { type: "bearer"; token?: string; tokenEnv?: string }
  | {
      type: "oauth";
      clientId?: string;
      clientSecret?: string;
      scopes?: string[];
      callbackPort?: number;
    };

export interface McpServerConfig {
  name: string;
  transport: McpTransportType;
  enabled: boolean;
  description?: string;
  tags?: string[];
  command?: string;
  args?: string[];
  env?: Record<string, string>;
  cwd?: string;
  url?: string;
  headers?: Record<string, string>;
  headerEnv?: Record<string, string>;
  auth: McpAuthConfig;
  timeoutMs?: number;
  createdAt: string;
  updatedAt: string;
}

export interface RedactedMcpServerConfig {
  name: string;
  transport: McpTransportType;
  enabled: boolean;
  description?: string;
  tags?: string[];
  command?: string;
  args?: string[];
  envKeys?: string[];
  cwd?: string;
  url?: string;
  headerKeys?: string[];
  headerEnv?: Record<string, string>;
  auth:
    | { type: "none" }
    | { type: "bearer"; hasToken: boolean; tokenEnv?: string }
    | {
        type: "oauth";
        hasClientId: boolean;
        hasClientSecret: boolean;
        scopes?: string[];
        callbackPort?: number;
      };
  timeoutMs?: number;
  createdAt: string;
  updatedAt: string;
}

export interface StoredOAuthCredential {
  serverName: string;
  serverUrl: string;
  accessToken: string;
  refreshToken?: string;
  tokenType?: string;
  expiresAt?: string;
  scope?: string;
  clientId?: string;
  clientSecret?: string;
  codeVerifier?: string;
  updatedAt: string;
}

export type AuthStatusState =
  | "authenticated"
  | "expired_refreshable"
  | "expired"
  | "unauthenticated"
  | "bearer"
  | "env_bearer"
  | "none";

export interface McpAuthStatus {
  server: string;
  authType: McpAuthConfig["type"];
  state: AuthStatusState;
  expiresAt?: string;
  scopes?: string[];
  hasRefreshToken?: boolean;
  hint?: string;
}

export interface CachedTool {
  name: string;
  description?: string;
  inputSchema: Record<string, unknown>;
  annotations?: Record<string, unknown>;
}

export interface CachedResource {
  uri: string;
  name?: string;
  description?: string;
  mimeType?: string;
}

export interface CachedPrompt {
  name: string;
  description?: string;
  arguments?: Array<{
    name: string;
    description?: string;
    required?: boolean;
  }>;
}

export interface ServerCatalogSnapshot {
  serverName: string;
  transport: McpTransportType;
  syncedAt: string;
  serverInfo?: {
    name?: string;
    version?: string;
  };
  tools: CachedTool[];
  resources: CachedResource[];
  prompts: CachedPrompt[];
  lastError?: {
    code: string;
    message: string;
    at: string;
  };
}

export interface ToolCatalogIndex {
  version: number;
  updatedAt: string;
  servers: Record<string, ServerCatalogSnapshot>;
}

export interface ToolSearchHit {
  ref: string;
  server: string;
  tool: string;
  description: string;
  requiredParams: string[];
  score: number;
}
