import { test as base } from "@playwright/test";
import { spawn } from "node:child_process";
import { randomUUID } from "node:crypto";
import { readFileSync, mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { createInterface } from "node:readline";
import { setTimeout as delay } from "node:timers/promises";
import { coreWeb, hostBinary } from "./artifacts";

type Reply = {
  result?: Record<string, unknown>;
  error?: { code?: string; message?: string };
};

/** A case's own kernel: the formal Host on the formal Web Core, ready for requests. */
export type Kernel = {
  origin: string;
  /** An RPC as the workbench sends it; a refusal comes back as `error`. */
  rpc: (method: string, params?: object) => Promise<Reply>;
};

type Fixtures = { kernel: Kernel; domainPackages: string[] };

// Each case owns its Host and dataset, so runtime failures cannot leak into another
// case. The Host opens an empty dataset; the packages the case declares are installed
// and activated before the case starts.
export const test = base.extend<Fixtures>({
  domainPackages: [[], { option: true }],
  kernel: async ({ domainPackages }, use, info) => {
    const directory = mkdtempSync(join(tmpdir(), "devdesk-browser-kernel-"));
    const kernelEnv = { ...process.env };
    delete kernelEnv.DEVDESK_ACCESS_TOKEN;
    const child = spawn(
      hostBinary,
      ["--data", directory, "--port", "0", "--web-dir", coreWeb],
      { env: kernelEnv, stdio: ["ignore", "pipe", "pipe"] },
    );
    let diagnostics = "";
    child.stderr.on("data", (data) => {
      diagnostics = (diagnostics + data).slice(-4000);
    });
    try {
      const origin = await new Promise<string>((done, fail) => {
        const lines = createInterface({ input: child.stdout });
        const timer = setTimeout(
          () => fail(new Error("Isolated kernel startup timed out")),
          15000,
        );
        child.once("error", (error) => {
          clearTimeout(timer);
          fail(error);
        });
        child.once("exit", () => {
          clearTimeout(timer);
          fail(new Error(diagnostics));
        });
        lines.on("line", (line) => {
          if (line.startsWith("http://")) {
            clearTimeout(timer);
            lines.close();
            done(line.trim());
          }
        });
      });
      // A session, then the dataset the Host opened at start.
      const session = await fetch(`${origin}/session`, {
        method: "POST",
        headers: { "content-type": "application/json" },
        body: "{}",
      });
      if (!session.ok) throw new Error(`session: ${await session.text()}`);
      const cookie = session.headers.get("set-cookie")?.split(";")[0] ?? "";
      const rpc = async (method: string, params: object = {}) => {
        const response = await fetch(`${origin}/rpc`, {
          method: "POST",
          headers: { "content-type": "application/json", cookie },
          body: JSON.stringify({
            jsonrpc: "2.0",
            id: randomUUID(),
            method,
            params,
          }),
        });
        return response.json() as Promise<Reply>;
      };
      for (let attempt = 0; ; attempt++) {
        const capabilities = await (
          await fetch(`${origin}/capabilities`, { headers: { cookie } })
        ).json();
        if (
          !capabilities.setup_required &&
          capabilities.lifecycle?.status === "ready"
        )
          break;
        if (attempt === 300)
          throw new Error(
            `kernel not ready: ${JSON.stringify(capabilities)}\n${diagnostics}`,
          );
        await delay(100);
      }
      for (const file of domainPackages) {
        const active = await rpc("query.domain.active");
        const installed = await rpc("domain.install", {
          archive: readFileSync(file).toString("base64"),
        });
        if (installed.error)
          throw new Error(
            `domain.install ${file}: ${JSON.stringify(installed.error)}`,
          );
        const activated = await rpc("domain.activate", {
          digest: installed.result?.digest,
          epoch: active.result?.epoch,
        });
        if (activated.error)
          throw new Error(
            `domain.activate ${file}: ${JSON.stringify(activated.error)}`,
          );
      }
      await use({ origin, rpc });
    } finally {
      if (child.exitCode === null)
        await new Promise<void>((done) => {
          const timer = setTimeout(() => child.kill("SIGKILL"), 5000);
          child.once("exit", () => {
            clearTimeout(timer);
            done();
          });
          child.kill("SIGINT");
        });
      if (info.status !== info.expectedStatus) {
        await info.attach("isolated-kernel-failure", {
          body: `${directory}\n${diagnostics}`,
          contentType: "text/plain",
        });
      } else rmSync(directory, { recursive: true, force: true });
    }
  },
  baseURL: async ({ kernel }, use) => use(kernel.origin),
});

export { expect } from "@playwright/test";
