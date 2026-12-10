// Offline RFC 8032 Ed25519 signing and verification for DevDesk domain packages.
// Matches crates/adapters/src/domain_packages/signature.rs byte-for-byte.
import crypto from "node:crypto";
import { unzip, zip } from "./zip.mjs";

export const SIGNATURE_FILE = "domain.sig.json";
export const SIGNING_DOMAIN = "devdesk-domain-package-v3\n";
const SPKI_ED25519_PREFIX = Buffer.from("302a300506032b6570032100", "hex");

export function canonicalPayloadDigest(entries) {
  const hasher = crypto.createHash("sha256");
  for (const name of Object.keys(entries).sort()) {
    if (name === SIGNATURE_FILE) continue;
    const raw = Buffer.isBuffer(entries[name])
      ? entries[name]
      : Buffer.from(entries[name]);
    const fileHash = crypto.createHash("sha256").update(raw).digest("hex");
    hasher.update(`${name}\0${raw.length}\0${fileHash}\n`, "utf8");
  }
  return hasher.digest("hex");
}

export function generateKeyPair() {
  const { publicKey, privateKey } = crypto.generateKeyPairSync("ed25519");
  const privateKeyPem = privateKey.export({ type: "pkcs8", format: "pem" });
  const spkiDer = publicKey.export({ type: "spki", format: "der" });
  const publicKeyBase64 = Buffer.from(spkiDer.subarray(-32)).toString("base64");
  return { privateKeyPem, publicKeyBase64 };
}

export function publicKeyBase64FromPrivateKey(privateKeyPem) {
  const privateKey = crypto.createPrivateKey(privateKeyPem);
  const publicKey = crypto.createPublicKey(privateKey);
  const spkiDer = publicKey.export({ type: "spki", format: "der" });
  return Buffer.from(spkiDer.subarray(-32)).toString("base64");
}

export function signEntries(
  entries,
  { privateKeyPem, keyId = "default-key", publisher = "third-party" },
) {
  const privateKey = crypto.createPrivateKey(privateKeyPem);
  const publicKeyBase64 = publicKeyBase64FromPrivateKey(privateKeyPem);
  const payloadDigest = canonicalPayloadDigest(entries);
  const message = Buffer.from(`${SIGNING_DOMAIN}${payloadDigest}`, "utf8");
  const sigBytes = crypto.sign(null, message, privateKey);
  const signatureRecord = {
    algorithm: "ed25519",
    key_id: keyId,
    publisher,
    public_key: publicKeyBase64,
    payload_digest: payloadDigest,
    signature: sigBytes.toString("base64"),
    signed_at: new Date().toISOString(),
  };
  const next = { ...entries };
  next[SIGNATURE_FILE] = Buffer.from(
    `${JSON.stringify(signatureRecord, null, 2)}\n`,
    "utf8",
  );
  return { entries: next, signature: signatureRecord };
}

export function signZip(zipBytes, options) {
  const entries = unzip(zipBytes);
  const { entries: signedEntries, signature } = signEntries(entries, options);
  return { archive: zip(signedEntries), signature };
}

export function verifyZipSignature(zipBytes, expectedPublicKeyBase64) {
  const entries = unzip(zipBytes);
  const rawSig = entries[SIGNATURE_FILE];
  if (!rawSig) {
    throw new Error("领域包未包含签名文件 domain.sig.json");
  }
  const sig = JSON.parse(rawSig.toString("utf8"));
  if (sig.algorithm !== "ed25519") {
    throw new Error(`不支持的签名算法：${sig.algorithm}`);
  }
  const computed = canonicalPayloadDigest(entries);
  if (sig.payload_digest !== computed) {
    throw new Error("领域包内容摘要与签名不符（可能被篡改）");
  }
  if (
    expectedPublicKeyBase64 &&
    sig.public_key.trim() !== expectedPublicKeyBase64.trim()
  ) {
    throw new Error("签名公钥与指定信任公钥不匹配");
  }
  const rawPk = Buffer.from(sig.public_key, "base64");
  const rawSignature = Buffer.from(sig.signature, "base64");
  if (rawPk.length !== 32 || rawSignature.length !== 64) {
    throw new Error("Ed25519 公钥或签名长度无效");
  }
  const spki = Buffer.concat([SPKI_ED25519_PREFIX, rawPk]);
  const publicKey = crypto.createPublicKey({
    key: spki,
    format: "der",
    type: "spki",
  });
  const message = Buffer.from(`${SIGNING_DOMAIN}${computed}`, "utf8");
  const ok = crypto.verify(null, message, publicKey, rawSignature);
  if (!ok) {
    throw new Error("Ed25519 签名验证失败");
  }
  return sig;
}
