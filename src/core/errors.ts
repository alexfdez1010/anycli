import { ExitCode, type ErrorCode, type ExitCodeValue } from "../types/output.js";

const ERROR_CODE_TO_EXIT: Record<ErrorCode, ExitCodeValue> = {
  VALIDATION_ERROR: ExitCode.USAGE,
  AUTH_REQUIRED: ExitCode.AUTH_REQUIRED,
  NOT_FOUND: ExitCode.NOT_FOUND,
  CONFLICT: ExitCode.ERROR,
  CONNECTION_ERROR: ExitCode.CONNECTION,
  CRYPTO_ERROR: ExitCode.ERROR,
  BUNDLE_ERROR: ExitCode.ERROR,
  IO_ERROR: ExitCode.ERROR,
  INTERNAL_ERROR: ExitCode.ERROR,
};

export interface AnycliErrorOptions {
  exitCode?: ExitCodeValue;
  hint?: string;
  details?: unknown;
  cause?: unknown;
}

export class AnycliError extends Error {
  public readonly code: ErrorCode;
  public readonly exitCode: ExitCodeValue;
  public readonly hint?: string;
  public readonly details?: unknown;

  constructor(code: ErrorCode, message: string, options: AnycliErrorOptions = {}) {
    super(message, options.cause !== undefined ? { cause: options.cause } : undefined);
    this.name = "AnycliError";
    this.code = code;
    this.exitCode = options.exitCode ?? ERROR_CODE_TO_EXIT[code];
    this.hint = options.hint;
    this.details = options.details;
  }
}

export function isAnycliError(err: unknown): err is AnycliError {
  return err instanceof AnycliError;
}

export function toAnycliError(err: unknown): AnycliError {
  if (isAnycliError(err)) {
    return err;
  }
  if (err instanceof Error) {
    return new AnycliError("INTERNAL_ERROR", err.message, { cause: err });
  }
  return new AnycliError("INTERNAL_ERROR", String(err));
}
