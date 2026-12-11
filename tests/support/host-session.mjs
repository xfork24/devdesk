import { readFile } from "node:fs/promises";
import os from "node:os";
import path from "node:path";

export async function sessionBody(origin) {
  const explicit = process.env.DEVDESK_VERIFY_ACCESS_TOKEN;
  if (explicit) return JSON.stringify({ access_token: explicit });
  const host = new URL(origin);
  if (!["127.0.0.1", "[::1]", "localhost"].includes(host.hostname))
    throw new Error("Set DEVDESK_VERIFY_ACCESS_TOKEN for a remote test Host");
  const home = process.platform === "win32" ? process.env.LOCALAPPDATA : os.homedir();
  const port = host.port || (host.protocol === "https:" ? 443 : 80);
  const key = await readFile(path.join(home, ".devdesk-host-auth", `${port}.token`), "utf8");
  return JSON.stringify({ access_token: key.trim() });
}
