import { type BrowserContext, chromium, test as base } from "@playwright/test";
import { execFileSync, spawn } from "node:child_process";
import { createHash, randomUUID } from "node:crypto";
import { readFileSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { delimiter, join } from "node:path";
import { createInterface } from "node:readline";
import { setTimeout as delay } from "node:timers/promises";
import { fileURLToPath } from "node:url";
import {
  coreWeb,
  domainSdk,
  hostBinary,
  python,
  softwarePackage,
  webRoot,
} from "./artifacts";

function askOperatorSite<T>(command: string, ...paths: string[]): T {
  const script = fileURLToPath(
    new URL("../../support/operator_site.py", import.meta.url),
  );
  return JSON.parse(
    execFileSync(python, [script, command, ...paths], { encoding: "utf8" }),
  );
}

function removeTestDataset(directory: string) {
  try {
    rmSync(directory, { recursive: true, force: true });
  } catch (error) {
    if (
      process.platform !== "darwin" ||
      !["ENOTEMPTY", "EACCES", "EPERM"].includes(
        (error as NodeJS.ErrnoException).code ?? "",
      )
    )
      throw error;
    // Docker Desktop can leave deny-delete ACLs on mount points. Only
    // clear leftover runtime directories in this stopped test Host, never links.
    execFileSync("/usr/bin/find", [
      "-P",
      directory,
      "-type",
      "d",
      "-path",
      "*/tool-executions/*/state/runtime/*",
      "-exec",
      "/bin/chmod",
      "-N",
      "{}",
      "+",
    ]);
    rmSync(directory, { recursive: true, force: true, maxRetries: 3 });
  }
}

type Reply = {
  result?: Record<string, unknown>;
  error?: { code?: string; message?: string };
};

/** A case's own kernel: the formal Host on the formal Web Core, ready for requests. */
export type Kernel = {
  origin: string;
  authenticate: (context: BrowserContext) => Promise<void>;
  /** An RPC as the workbench sends it; a refusal comes back as `error`. */
  rpc: (method: string, params?: object) => Promise<Reply>;
  packageBytes: (archive: Buffer) => Buffer;
};

type Fixtures = {
  kernel: Kernel;
  domainPackages: string[];
  executionProfile: string;
  trustedInlinePackages: boolean;
  forceDomainIframe: boolean;
  offlineDocker: boolean;
  /**
   * What an operator prepares before requests are accepted: a GitHub identity, the Harness
   * images, the browser of the page check, a trusted signing key and a project that takes
   * delegated work. Local stand-ins; see operator_site.py.
   */
  operatorSite: boolean;
  approvalRehearsal: boolean;
};

async function inlineSigner(
  rpc: Kernel["rpc"],
): Promise<Kernel["packageBytes"]> {
  const zipModule = new URL("../../../sdk/domain/lib/zip.mjs", import.meta.url);
  const signModule = new URL(
    "../../../sdk/domain/lib/sign.mjs",
    import.meta.url,
  );
  const { unzip, zip } = (await import(zipModule.href)) as {
    unzip: (archive: Buffer) => Record<string, Buffer>;
    zip: (entries: Record<string, Buffer>) => Buffer;
  };
  const { generateKeyPair, signEntries } = (await import(signModule.href)) as {
    generateKeyPair(): { privateKeyPem: string; publicKeyBase64: string };
    signEntries(
      entries: Record<string, Buffer>,
      options: {
        privateKeyPem: string;
        keyId: string;
        publisher: string;
      },
    ): { entries: Record<string, Buffer> };
  };
  const key = generateKeyPair();
  const keyId = "browser-inline-fixture";
  const publisher = "DevDesk Browser Tests";
  const trusted = await rpc("domain.trust.add", {
    key_id: keyId,
    publisher,
    public_key: key.publicKeyBase64,
  });
  if (trusted.error) throw new Error(JSON.stringify(trusted.error));

  const prepared = new Map<string, Buffer>();
  return (archive) => {
    const digest = createHash("sha256").update(archive).digest("hex");
    const previous = prepared.get(digest);
    if (previous) return previous;
    const entries = unzip(archive);
    const manifest = JSON.parse(entries["manifest.json"].toString("utf8"));
    for (const target of manifest.ui?.targets ?? [])
      target.isolation = "inline";
    entries["manifest.json"] = Buffer.from(JSON.stringify(manifest));
    const signed = zip(
      signEntries(entries, {
        privateKeyPem: key.privateKeyPem,
        keyId,
        publisher,
      }).entries,
    );
    prepared.set(digest, signed);
    return signed;
  };
}

// Each case owns its Host and dataset, so runtime failures cannot leak into another
// case. The Host opens an empty dataset; the packages the case declares are installed
// and activated before the case starts.
export const test = base.extend<Fixtures>({
  domainPackages: [[], { option: true }],
  executionProfile: ["", { option: true }],
  trustedInlinePackages: [false, { option: true }],
  forceDomainIframe: [false, { option: true }],
  offlineDocker: [false, { option: true }],
  operatorSite: [false, { option: true }],
  approvalRehearsal: [false, { option: true }],
  kernel: async (
    {
      domainPackages,
      trustedInlinePackages,
      executionProfile,
      forceDomainIframe,
      offlineDocker,
      operatorSite,
      approvalRehearsal,
    },
    use,
    info,
  ) => {
    const directory = mkdtempSync(join(tmpdir(), "devdesk-browser-kernel-"));
    const kernelEnv = { ...process.env };
    delete kernelEnv.DEVDESK_APPROVAL_REHEARSAL;
    if (approvalRehearsal) kernelEnv.DEVDESK_APPROVAL_REHEARSAL = "1";
    const accessToken = randomUUID() + randomUUID();
    kernelEnv.DEVDESK_ACCESS_TOKEN = accessToken;
    // The release Host has no build-tree SDK lookup. Provision the same
    // processing dependency that the archive builder uses.
    kernelEnv.DEVDESK_SDK = domainSdk;
    if (executionProfile)
      kernelEnv.DEVDESK_EXECUTION_PROFILE = executionProfile;
    if (forceDomainIframe) kernelEnv.DEVDESK_FORCE_DOMAIN_IFRAME = "1";
    if (operatorSite)
      Object.assign(
        kernelEnv,
        askOperatorSite<Record<string, string>>("environment", directory),
        {
          DEVDESK_TRIAL_WEB_ROOT: webRoot,
          DEVDESK_TRIAL_BROWSER_BIN: chromium.executablePath(),
        },
      );
    if (offlineDocker)
      kernelEnv.PATH = [directory, kernelEnv.PATH].join(delimiter);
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
        body: JSON.stringify({ access_token: accessToken }),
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
      const packageBytes = trustedInlinePackages
        ? await inlineSigner(rpc)
        : (archive: Buffer) => archive;
      const packages =
        operatorSite && !domainPackages.includes(softwarePackage)
          ? [...domainPackages, softwarePackage]
          : domainPackages;
      for (const file of packages) {
        const active = await rpc("query.domain.active");
        const installed = await rpc("domain.install", {
          archive: packageBytes(readFileSync(file)).toString("base64"),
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
      if (operatorSite) {
        const required = async (method: string, params: object) => {
          const reply = await rpc(method, params);
          if (reply.error)
            throw new Error(`${method}: ${JSON.stringify(reply.error)}`);
          return reply.result!;
        };
        const domain_id = "software-development";
        const { epoch } = await required("query.domain.active", { domain_id });
        await required("domain.project.create", {
          domain_id,
          epoch,
          title: "承接研发",
          command_id: randomUUID(),
        });
        await required(
          "domain.trust.add",
          askOperatorSite<object>("publisher", directory),
        );
        for (const provider of askOperatorSite<string[]>(
          "harnesses",
          ...packages,
        ))
          await required("runtime.prepare", { provider });
      }
      if (offlineDocker) {
        writeFileSync(join(directory, "docker"), "#!/bin/sh\nexit 1\n", {
          mode: 0o700,
        });
      }
      const authenticate = async (context: BrowserContext) => {
        const response = await context.request.post(`${origin}/session`, {
          data: { access_token: accessToken },
        });
        if (!response.ok())
          throw new Error(`Browser login: HTTP ${response.status()}`);
      };
      await use({ origin, rpc, packageBytes, authenticate });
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
      } else removeTestDataset(directory);
    }
  },
  baseURL: async ({ kernel }, use) => use(kernel.origin),
  context: async ({ context, kernel }, use) => {
    await kernel.authenticate(context);
    await use(context);
  },
  page: async ({ page }, use, info) => {
    if (!process.env.DEVDESK_QUALITY_COVERAGE) {
      await use(page);
      return;
    }
    // Playwright may finish coverage before its asynchronous getScriptSource
    // resolves. Capture Chromium's parse-time SHA-256 for the same script IDs.
    const cdp = await page.context().newCDPSession(page);
    const documents: { scriptId: string; url: string; hash: string }[][] = [[]];
    cdp.on("Runtime.executionContextsCleared", () => documents.push([]));
    cdp.on("Debugger.scriptParsed", ({ scriptId, url, hash }) => {
      if (url) documents.at(-1)!.push({ scriptId, url, hash });
    });
    await cdp.send("Runtime.enable");
    await cdp.send("Debugger.enable");
    await cdp.send("Debugger.setSkipAllPauses", { skip: true });
    await page.coverage.startJSCoverage({ resetOnNavigation: false });
    try {
      await use(page);
    } finally {
      if (!page.isClosed()) {
        const entries = await page.coverage.stopJSCoverage();
        await cdp.send("Debugger.disable");
        await cdp.detach();
        if (info.status === "passed")
          writeFileSync(
            info.outputPath("v8-coverage.json"),
            JSON.stringify({ entries, documents }),
          );
      }
    }
  },
});

export { expect } from "@playwright/test";
