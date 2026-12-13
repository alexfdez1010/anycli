export {
  DEFAULT_SCRYPT_PARAMS,
  decryptAesGcm,
  deriveKeyScrypt,
  encryptAesGcm,
  writeFileAtomicSecure,
  writeTempFileSecure,
  type EncryptedPayload,
} from "./cipher.js";
export {
  ensureMasterKey,
  hasMasterKey,
  parseMasterKey,
  rotateMasterKey,
} from "./master-key.js";
export { EncryptedVault } from "./vault.js";
