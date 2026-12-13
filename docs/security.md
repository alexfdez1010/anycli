# anycli Security Model

`anycli` is a single native Rust binary designed to keep MCP secrets, OAuth tokens, and portable configuration backups encrypted at rest and hidden from AI agent context windows by default.

---

## Threat Model & Boundaries

- **Local Multi-Agent Exposure** — AI coding assistants frequently read workspace files and tool outputs into prompts. Storing raw tokens in plaintext `.mcp.json` files or printing secret values in `mcp list` risks leaking credentials into LLM context and third-party logs.
- **At-Rest Disk Protection** — Server environment secrets, static HTTP headers, bearer tokens, and OAuth refresh/access tokens are encrypted at rest inside `~/.anycli/vault/`.
- **Cross-Machine Portability** — Exporting configurations for backup or machine migration uses an independent password-derived key (`scrypt` + `AES-256-GCM`) so the local `master.key` never needs to leave the host.
- **Minimal Supply-Chain Footprint** — Compiled into a single Rust binary with pure-Rust cryptography (`aes-gcm`, `scrypt`, `sha2`, `rand`) and `rustls-tls` (no OpenSSL system dependency or external runtime packages).

---

## At-Rest Vault Encryption

### Master Key Management

- On `anycli init`, a 256-bit random key is generated using the OS CSPRNG via Rust's `rand` crate and written to `~/.anycli/master.key` with POSIX permissions `0600` inside a `0700` directory.
- `keyStoreMode` in `config.json` supports:
  - `auto` (default): uses `ANYCLI_MASTER_KEY` environment variable if set, otherwise `~/.anycli/master.key`.
  - `file`: reads strictly from `master.key`.
  - `env`: reads strictly from `ANYCLI_MASTER_KEY`.

### Encrypted Vault Files

Two vault files live under `~/.anycli/vault/`:

- `servers.enc` — Full `McpServerConfig` objects, including `env`, `headers`, `bearer.token`, and `oauth.clientSecret`.
- `credentials.enc` — Stored `StoredOAuthCredential` records (`accessToken`, `refreshToken`, `clientSecret`, expiry timestamps).

Both files are encrypted with **AES-256-GCM** (`aes-gcm` crate):
- Unique 96-bit random nonce/IV per write.
- 128-bit GCM authentication tag verified on every read to detect tampering or wrong keys.
- Atomic write-to-temp-file + `sync_all` + rename so crashes never corrupt existing vault payloads.

---

## Secret Redaction in CLI Output

Agents inspecting configured servers via `anycli mcp list` receive `RedactedMcpServerConfig` records instead of raw secrets:

- `env` values are stripped; only `envKeys` (key names) are returned.
- `headers` values are stripped; only `headerKeys` are returned.
- `bearer.token` is replaced with `hasToken: boolean`.
- `oauth.clientId` and `oauth.clientSecret` are replaced with `hasClientId: boolean` and `hasClientSecret: boolean`.

Secrets are decrypted in memory only at execution time when spawning a `stdio` child process, attaching HTTP headers, or refreshing OAuth tokens.

---

## Portable Encrypted Backups (`.anycli.enc`)

`anycli export` and `anycli import` produce and consume a standalone `EncryptedBundleEnvelope`:

- **Format**: `anycli-bundle` (version `1`)
- **Key Derivation**: `scrypt` (`N`, `r`, `p`, `keyLen` recorded in `kdfParams`) with a fresh random salt per export.
- **Cipher**: `aes-256-gcm` with a fresh random IV and verified `authTag`.
- **Credential Opt-In**: By default, `anycli export` exports server definitions and canonical skills **without** OAuth tokens. Pass `--include-credentials` explicitly to bundle `StoredOAuthCredential` entries.
- **Safe Restoration**: `anycli import` supports `--only <all|mcps|skills>`, `--strategy <merge|overwrite|skip>`, and `--dry-run` so operators can inspect incoming changes before modifying the local vault.

---

## OAuth 2.1 Security Controls

- **PKCE (`S256`)** — Every authorization request generates a fresh high-entropy `code_verifier` and SHA-256 (`sha2`) `code_challenge`.
- **CSRF `state` Validation** — Random per-flow `state` parameter is verified strictly on callback before exchanging any authorization code.
- **Loopback Binding** — The temporary callback HTTP server (`tokio::net::TcpListener`) binds exclusively to `127.0.0.1`.
- **Concurrency Safety** — `with_file_lock` (`src/core/lock.rs`) creates an `O_CREAT | O_EXCL` (`OpenOptions::create_new(true)`, mode `0600`) lockfile with PID liveness and staleness recovery before refreshing tokens, preventing concurrent tool calls from invalidating rotating refresh tokens.

---

## Skill & Filesystem Hygiene

- `anycli skills resource <name> <relative-path>` canonicalizes paths with `std::fs::canonicalize` (`realpath`) and rejects traversal attempts outside the skill root directory (`..` escapes or external symlinks).
- `anycli doctor` checks directory/file permissions (`0700` / `0600`) and flags overly permissive `master.key` or `vault/` modes.
