// The keys of this target and the statement it makes about itself. Everything secret stays in
// the data directory and is made here, on this machine. Nothing of it belongs in a repository.
import { execFileSync } from "node:child_process";
import { createPrivateKey, generateKeyPairSync, randomBytes } from "node:crypto";
import { chmodSync, existsSync, mkdirSync, readFileSync, renameSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { publicKeyOf, signed } from "./statement.mjs";

const IDENTITY = ["target", "scope", "merchant", "account", "recipient", "binding", "generation"];

const write = (file, text) => {
  writeFileSync(`${file}.new`, text, { mode: 0o600 });
  renameSync(`${file}.new`, file);
};
const newKey = () => {
  const { privateKey } = generateKeyPairSync("ed25519");
  return { pem: privateKey.export({ format: "pem", type: "pkcs8" }) };
};

export class Keys {
  constructor(directory) {
    mkdirSync(directory, { recursive: true, mode: 0o700 });
    chmodSync(directory, 0o700);
    this.directory = directory;
  }
  file = (name) => join(this.directory, name);
  #ring = () => JSON.parse(readFileSync(this.file("signing.json"), "utf8"));

  /** Makes what is missing and keeps what is there. */
  setup(config) {
    if (!existsSync(this.file("signing.json")))
      write(this.file("signing.json"), JSON.stringify({ keys: [newKey()], answers_with: 0 }));
    if (!existsSync(this.file("credential")))
      write(this.file("credential"), `${randomBytes(32).toString("hex")}\n`);
    if (!existsSync(config.tls.cert)) this.#testAuthority(config);
  }

  /** Every line of the file is accepted, so that a credential can be replaced without a gap. */
  credentials = () =>
    readFileSync(this.file("credential"), "utf8").split("\n").map((line) => line.trim()).filter(Boolean);

  signer = () => {
    const ring = this.#ring();
    return createPrivateKey(ring.keys[ring.answers_with].pem);
  };

  /** A new key becomes current. Receipts keep the old one until `adopt`, unless it has leaked. */
  rotate({ compromised = false } = {}) {
    const ring = this.#ring();
    const last = ring.keys.length - 1;
    const keys = ring.keys.map((key, n) => (n === last && compromised ? { ...key, revoked: true } : key));
    const answers_with = compromised ? keys.length : ring.answers_with;
    write(this.file("signing.json"), JSON.stringify({ keys: [...keys, newKey()], answers_with }));
  }

  /** Receipts are signed with the current key from now on. */
  adopt() {
    const ring = this.#ring();
    write(this.file("signing.json"), JSON.stringify({ ...ring, answers_with: ring.keys.length - 1 }));
  }

  /** Writes route.json, the entry for `saga_targets`. */
  issue(config) {
    const ring = this.#ring();
    const keys = ring.keys.map((key) => ({ ...key, secret: createPrivateKey(key.pem) }));
    const current = keys.at(-1).secret;
    const route = Object.fromEntries([...IDENTITY, "url"].map((name) => [name, config[name]]));
    const lineage = keys.slice(0, -1).map((key, n) => ({
      public_key: publicKeyOf(key.secret),
      ...(key.revoked ? { revoked: true } : {}),
      ...signed({ version: 2, target: config.target, next: publicKeyOf(keys[n + 1].secret) }, key.secret),
    }));
    const statement = {
      version: 2,
      ...route,
      valid_until: Date.now() + config.certificate_days * 86_400_000,
      environment: config.environment,
      capabilities: config.capabilities,
    };
    const issued = {
      ...route,
      public_key: publicKeyOf(current),
      ...(lineage.length ? { lineage } : {}),
      ...signed(statement, current),
    };
    write(this.file("route.json"), `${JSON.stringify(issued, null, 2)}\n`);
    return issued;
  }

  /** A private authority and a server certificate for this machine. For a test target only. */
  #testAuthority(config) {
    if (config.environment !== "test")
      throw new Error(`找不到 TLS 证书 ${config.tls.cert}，生产目标请使用公司签发的证书`);
    const host = new URL(config.url).hostname;
    const name = /^[\d.]+$/.test(host) ? `IP:${host}` : `DNS:${host}`;
    const directory = this.file("tls");
    mkdirSync(directory, { recursive: true, mode: 0o700 });
    const openssl = (...args) => execFileSync("openssl", args, { cwd: directory, stdio: "pipe" });
    write(
      join(directory, "openssl.cnf"),
      "[req]\ndistinguished_name=name\n[name]\n" +
        "[ca]\nbasicConstraints=critical,CA:TRUE\nkeyUsage=keyCertSign\n" +
        `[server]\nbasicConstraints=CA:FALSE\nsubjectAltName=${name}\n`,
    );
    const request = ["req", "-config", "openssl.cnf", "-newkey", "ec", "-pkeyopt", "ec_paramgen_curve:prime256v1", "-nodes"];
    openssl(...request, "-subj", "/CN=test target authority", "-x509", "-extensions", "ca", "-days", "365", "-keyout", "ca.key", "-out", "ca.pem");
    openssl(...request, "-subj", "/CN=test target", "-keyout", "server.key", "-out", "server.csr");
    openssl("x509", "-req", "-in", "server.csr", "-CA", "ca.pem", "-CAkey", "ca.key", "-CAcreateserial", "-days", "365", "-extfile", "openssl.cnf", "-extensions", "server", "-out", "server.pem");
  }
}
