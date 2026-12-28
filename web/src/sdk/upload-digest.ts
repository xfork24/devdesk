import { sha256 } from "@noble/hashes/sha2.js";
import { bytesToHex } from "@noble/hashes/utils.js";

// WebCrypto only accepts a complete buffer. Keep one upload chunk in
// memory and check cancellation while hashing, before creating a session.
export async function digestUpload(file: Blob, signal: AbortSignal) {
  if (file.size > 64 * 1024 * 1024) throw new Error("单个文件最多 64 MiB");
  const hash = sha256.create();
  const chunk = 1024 * 1024;
  for (let start = 0; start < file.size; start += chunk) {
    signal.throwIfAborted();
    const bytes = await file.slice(start, start + chunk).arrayBuffer();
    signal.throwIfAborted();
    hash.update(new Uint8Array(bytes));
  }
  signal.throwIfAborted();
  return bytesToHex(hash.digest());
}
