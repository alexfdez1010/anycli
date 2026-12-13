import { toAnycliError } from "./errors.js";
import type { CliEnvelope, OutputFormat } from "../types/output.js";

export interface OutputOptions {
  format?: OutputFormat;
  command?: string;
}

export function resolveOutputFormat(opts?: { compact?: boolean; text?: boolean; json?: boolean }): OutputFormat {
  if (opts?.text) return "text";
  if (opts?.compact) return "compact";
  return "json";
}

function formatTextEnvelope(envelope: CliEnvelope): string {
  if (!envelope.ok && envelope.error) {
    const lines = [`ERROR [${envelope.error.code}]: ${envelope.error.message}`];
    if (envelope.error.hint) {
      lines.push(`HINT: ${envelope.error.hint}`);
    }
    return lines.join("\n");
  }

  const data = envelope.data;
  if (data === undefined || data === null) {
    return "OK";
  }
  if (typeof data === "string") {
    return data;
  }
  return JSON.stringify(data, null, 2);
}

export function writeSuccess<T>(
  data: T,
  options: OutputOptions = {},
  meta?: Record<string, unknown>,
): void {
  const format = options.format ?? "json";
  const envelope: CliEnvelope<T> = {
    ok: true,
    ...(options.command ? { command: options.command } : {}),
    data,
    ...(meta && Object.keys(meta).length > 0 ? { meta } : {}),
  };

  if (format === "text") {
    process.stdout.write(`${formatTextEnvelope(envelope)}\n`);
    return;
  }
  const serialized = format === "compact" ? JSON.stringify(envelope) : JSON.stringify(envelope, null, 2);
  process.stdout.write(`${serialized}\n`);
}

export function writeError(err: unknown, options: OutputOptions = {}): number {
  const anyErr = toAnycliError(err);
  const format = options.format ?? "json";
  const envelope: CliEnvelope<never> = {
    ok: false,
    ...(options.command ? { command: options.command } : {}),
    error: {
      code: anyErr.code,
      message: anyErr.message,
      ...(anyErr.hint ? { hint: anyErr.hint } : {}),
      ...(anyErr.details !== undefined ? { details: anyErr.details } : {}),
    },
  };

  if (format === "text") {
    process.stderr.write(`${formatTextEnvelope(envelope)}\n`);
  } else {
    const serialized = format === "compact" ? JSON.stringify(envelope) : JSON.stringify(envelope, null, 2);
    process.stdout.write(`${serialized}\n`);
  }

  return anyErr.exitCode;
}
