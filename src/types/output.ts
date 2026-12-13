export type ErrorCode =
  | "VALIDATION_ERROR"
  | "AUTH_REQUIRED"
  | "NOT_FOUND"
  | "CONFLICT"
  | "CONNECTION_ERROR"
  | "CRYPTO_ERROR"
  | "BUNDLE_ERROR"
  | "IO_ERROR"
  | "INTERNAL_ERROR";

export const ExitCode = {
  OK: 0,
  ERROR: 1,
  USAGE: 2,
  AUTH_REQUIRED: 3,
  NOT_FOUND: 4,
  CONNECTION: 5,
} as const;

export type ExitCodeValue = (typeof ExitCode)[keyof typeof ExitCode];

export interface CliErrorPayload {
  code: ErrorCode;
  message: string;
  hint?: string;
  details?: unknown;
}

export interface CliEnvelope<T = unknown> {
  ok: boolean;
  command?: string;
  data?: T;
  error?: CliErrorPayload;
  meta?: Record<string, unknown>;
}

export type OutputFormat = "json" | "compact" | "text";
