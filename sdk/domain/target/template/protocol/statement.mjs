// Signed statements, the same way the Adapter reads them (crates/host/src/cluster/saga/wire.rs).
// Without private keys nothing here can sign, so the conformance tool uses this file too.
import { createHash, createPublicKey, sign, verify } from "node:crypto";

const SPKI = Buffer.from("302a300506032b6570032100", "hex");
const IDENTITY = ["target", "scope", "merchant", "account", "recipient", "binding", "generation"];

export const sha256 = (data) => createHash("sha256").update(data).digest("hex");

export class Untrusted extends Error {}

const keyObject = (encoded) => {
  const raw = Buffer.from(encoded ?? "", "base64");
  if (raw.length !== 32) throw new Untrusted("公钥不是 32 字节");
  return createPublicKey({ key: Buffer.concat([SPKI, raw]), format: "der", type: "spki" });
};

export const publicKeyOf = (privateKey) =>
  createPublicKey(privateKey).export({ format: "der", type: "spki" }).subarray(-32).toString("base64");

export function signed(statement, privateKey) {
  const bytes = Buffer.from(JSON.stringify(statement));
  return {
    proof: bytes.toString("base64"),
    signature: sign(null, bytes, privateKey).toString("base64"),
  };
}

/** The statement in `envelope`, if one of `keys` signed it for `target`. */
export function read(envelope, keys, target) {
  const bytes = Buffer.from(envelope?.proof ?? "", "base64");
  const signature = Buffer.from(envelope?.signature ?? "", "base64");
  if (!bytes.length || bytes.length > 131072) throw new Untrusted("凭证为空或超过 131072 字节");
  if (!keys.some((key) => verify(null, bytes, keyObject(key), signature)))
    throw new Untrusted("签名不是目标的可信密钥所签");
  let statement;
  try {
    statement = JSON.parse(bytes);
  } catch {
    throw new Untrusted("凭证不是 JSON");
  }
  if (statement.version !== 2 || statement.target !== target)
    throw new Untrusted("凭证的版本或目标不符");
  return statement;
}

/** Every key of the target, oldest first. Each is named by a statement of the one before it. */
export function lineage(route) {
  let expected = null;
  const keys = (route.lineage ?? []).map((link) => {
    if (expected && expected !== link.public_key) throw new Untrusted("密钥链断开");
    expected = read(link, [link.public_key], route.target).next;
    return { public_key: link.public_key, trusted: link.revoked !== true };
  });
  if (expected && expected !== route.public_key)
    throw new Untrusted("密钥链没有交接到当前公钥");
  return [...keys, { public_key: route.public_key, trusted: true }];
}

/** The public keys whose receipts count. */
export const believed = (route) =>
  lineage(route).filter((key) => key.trusted).map((key) => key.public_key);

/** What stays the same for the life of a target. */
export const identity = (route) =>
  JSON.stringify([...IDENTITY.map((name) => route[name]), lineage(route)[0].public_key]);

/** The statement of the target about itself. The open fields of the route must repeat it. */
export function certificate(route) {
  const statement = read(route, [route.public_key], route.target);
  const differs = [...IDENTITY, "url"].filter((name) => statement[name] !== route[name]);
  if (differs.length) throw new Untrusted(`与签名证书不一致：${differs.join("、")}`);
  return statement;
}
