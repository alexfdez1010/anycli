import fs from "node:fs";
import path from "node:path";
import { z } from "zod";
import { AnycliError } from "../core/errors.js";
import { ensureDirSecure } from "../core/paths.js";
import { decryptAesGcm, encryptAesGcm, writeFileAtomicSecure } from "./cipher.js";

const VaultEnvelopeSchema = z.object({
  version: z.literal(1),
  cipher: z.literal("aes-256-gcm"),
  iv: z.string().min(1),
  authTag: z.string().min(1),
  ciphertext: z.string().min(1),
});

type VaultEnvelope = z.infer<typeof VaultEnvelopeSchema>;

export class EncryptedVault<T> {
  private readonly aad: Buffer;

  constructor(
    private readonly filePath: string,
    private readonly aadLabel: string,
    private readonly schema: z.ZodType<T>,
    private readonly defaultValue: () => T,
    private readonly keyProvider: () => Buffer,
  ) {
    this.aad = Buffer.from(aadLabel, "utf8");
  }

  read(): T {
    if (!fs.existsSync(this.filePath)) {
      return this.defaultValue();
    }

    let rawText: string;
    try {
      rawText = fs.readFileSync(this.filePath, "utf8");
    } catch (err) {
      throw new AnycliError("IO_ERROR", `Failed to read encrypted vault ${this.filePath}: ${(err as Error).message}`, {
        cause: err,
      });
    }

    let parsedJson: unknown;
    try {
      parsedJson = JSON.parse(rawText) as unknown;
    } catch (err) {
      throw new AnycliError("CRYPTO_ERROR", `Corrupted encrypted vault JSON at ${this.filePath}`, {
        cause: err,
      });
    }

    const envelope = VaultEnvelopeSchema.safeParse(parsedJson);
    if (!envelope.success) {
      throw new AnycliError("CRYPTO_ERROR", `Invalid encrypted vault envelope at ${this.filePath}`, {
        details: envelope.error.flatten(),
      });
    }

    const key = this.keyProvider();
    const plaintext = decryptAesGcm(
      {
        iv: envelope.data.iv,
        authTag: envelope.data.authTag,
        ciphertext: envelope.data.ciphertext,
      },
      key,
      this.aad,
    );

    let decryptedJson: unknown;
    try {
      decryptedJson = JSON.parse(plaintext.toString("utf8")) as unknown;
    } catch (err) {
      throw new AnycliError("CRYPTO_ERROR", `Corrupted decrypted vault payload at ${this.filePath}`, {
        cause: err,
      });
    }

    const validated = this.schema.safeParse(decryptedJson);
    if (!validated.success) {
      throw new AnycliError("VALIDATION_ERROR", `Vault payload failed schema validation for ${this.aadLabel}`, {
        details: validated.error.flatten(),
        cause: validated.error,
      });
    }

    return validated.data;
  }

  write(data: T): void {
    const validated = this.schema.safeParse(data);
    if (!validated.success) {
      throw new AnycliError("VALIDATION_ERROR", `Vault write payload failed schema validation for ${this.aadLabel}`, {
        details: validated.error.flatten(),
        cause: validated.error,
      });
    }

    const key = this.keyProvider();
    const plaintext = Buffer.from(JSON.stringify(validated.data), "utf8");
    const encrypted = encryptAesGcm(plaintext, key, this.aad);

    const envelope: VaultEnvelope = {
      version: 1,
      cipher: "aes-256-gcm",
      iv: encrypted.iv,
      authTag: encrypted.authTag,
      ciphertext: encrypted.ciphertext,
    };

    ensureDirSecure(path.dirname(this.filePath));
    writeFileAtomicSecure(this.filePath, `${JSON.stringify(envelope, null, 2)}\n`, 0o600);
  }

  update(updater: (current: T) => T): T {
    const current = this.read();
    const next = updater(current);
    this.write(next);
    return next;
  }
}
