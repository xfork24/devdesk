#!/usr/bin/env node
// Signs a built bundle:
//   sign.mjs <bundle-dir> --key <ed25519-private-key.pem> --key-id <id> --publisher <name>
// Writes extension.sig.json. The digest and signing domain match
// crates/adapters/src/extensions/external_extensions/mod.rs byte for byte.
import crypto from "node:crypto";
import fs from "node:fs";
import path from "node:path";
import { publicKeyBase64FromPrivateKey } from "../../sdk/domain/lib/sign.mjs";

const SIGNING_DOMAIN = "devdesk-external-extension-v1\n";
const sha256 = (bytes) => crypto.createHash("sha256").update(bytes).digest("hex");

export function canonicalExtensionDigest(manifestBytes, executableSha256) {
  return sha256(
    Buffer.from(`manifest.json\0${sha256(manifestBytes)}\nexecutable\0${executableSha256}\n`, "utf8"),
  );
}

export function signBundle(directory, { privateKeyPem, keyId, publisher }) {
  const manifestBytes = fs.readFileSync(path.join(directory, "extension.json"));
  const manifest = JSON.parse(manifestBytes.toString("utf8"));
  const executable = fs.readFileSync(path.join(directory, manifest.executable));
  if (sha256(executable) !== manifest.executable_sha256) {
    throw new Error("the executable does not match the manifest");
  }
  for (const [relative, digest] of Object.entries(manifest.files ?? {})) {
    if (sha256(fs.readFileSync(path.join(directory, relative))) !== digest) {
      throw new Error(`${relative} does not match the manifest`);
    }
  }
  const payloadDigest = canonicalExtensionDigest(manifestBytes, manifest.executable_sha256);
  const message = Buffer.from(`${SIGNING_DOMAIN}${payloadDigest}`, "utf8");
  const record = {
    algorithm: "ed25519",
    key_id: keyId,
    publisher,
    public_key: publicKeyBase64FromPrivateKey(privateKeyPem),
    payload_digest: payloadDigest,
    signature: crypto.sign(null, message, crypto.createPrivateKey(privateKeyPem)).toString("base64"),
  };
  fs.writeFileSync(path.join(directory, "extension.sig.json"), `${JSON.stringify(record)}\n`);
  return record;
}

if (import.meta.url === `file://${process.argv[1]}`) {
  const [directory, ...rest] = process.argv.slice(2);
  const option = (name) => rest[rest.indexOf(name) + 1];
  if (!directory || !option("--key") || !option("--key-id") || !option("--publisher")) {
    console.error("usage: sign.mjs <bundle-dir> --key <pem> --key-id <id> --publisher <name>");
    process.exit(2);
  }
  const record = signBundle(directory, {
    privateKeyPem: fs.readFileSync(option("--key"), "utf8"),
    keyId: option("--key-id"),
    publisher: option("--publisher"),
  });
  console.log(`signed ${directory}; trust public key ${record.public_key}`);
}
