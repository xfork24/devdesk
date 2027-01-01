// Run with a separately built core Host and core Web. Uses an actual Docker worker.
import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { execFile as call, spawn } from "node:child_process";
import {
  access,
  mkdir,
  mkdtemp,
  readFile,
  realpath,
  rm,
  writeFile,
} from "node:fs/promises";
import { once } from "node:events";
import { get } from "node:http";
import os from "node:os";
import path from "node:path";
import { createRequire } from "node:module";
import { fileURLToPath } from "node:url";
import { promisify } from "node:util";
import { generateKeyPair, signEntries } from "../../sdk/domain/lib/sign.mjs";
import { unzip, zip } from "../../sdk/domain/lib/zip.mjs";
import { sessionBody } from "../support/host-session.mjs";

const execFile = promisify(call);
const root = fileURLToPath(new URL("../..", import.meta.url));
const require = createRequire(path.join(root, "web", "package.json"));
const { chromium } = require("playwright");
const [hostBinary, web, packagedSoftware] = process.argv
  .slice(2)
  .map((argument) => path.resolve(argument));
assert(hostBinary && web, "Pass core devdesk-host and core Web paths");
const tmp = await mkdtemp(path.join(os.tmpdir(), "devdesk-domains-"));
const fixtures = path.join(root, "tests/fixtures/domain-packages/build.py");
const cli = path.join(root, "tests/entrypoints/domain_client.py");
const repository = path.join(tmp, "repository");
let host, browser, page, second;
const pageErrors = [];
let hostLog = "";
const publisher = "DevDesk dual-client fixture";
const keyId = "dual-client-fixture";
const { privateKeyPem, publicKeyBase64 } = generateKeyPair();
async function writeInlineFixture(file, source = file, versionSuffix = "") {
  const entries = unzip(await readFile(source));
  const manifest = JSON.parse(entries["manifest.json"].toString("utf8"));
  manifest.version += versionSuffix;
  for (const target of manifest.ui?.targets ?? []) {
    // Keep the shipped minimum Kit. domain-management.spec.ts exercises
    // both older supported minors and rejection of future requirements.
    target.isolation = "inline";
  }
  entries["manifest.json"] = Buffer.from(JSON.stringify(manifest));
  const signed = signEntries(entries, { privateKeyPem, keyId, publisher });
  await writeFile(file, zip(signed.entries));
}
try {
  await execFile("python3", [fixtures, tmp]);
  const gitZip = path.join(tmp, "git-probe.zip");
  const manuscriptZip = path.join(tmp, "manuscript.zip");
  const softwareZip = path.join(tmp, "software-development.zip");
  if (!packagedSoftware) {
    await execFile("python3", [
      path.join(root, "plugins/software-development/build.py"),
      softwareZip,
    ]);
  }
  await Promise.all([
    writeInlineFixture(gitZip),
    writeInlineFixture(manuscriptZip),
    writeInlineFixture(softwareZip, packagedSoftware ?? softwareZip),
  ]);
  const digests = await Promise.all(
    [gitZip, manuscriptZip, softwareZip].map(async (file) =>
      createHash("sha256")
        .update(await readFile(file))
        .digest("hex"),
    ),
  );
  await mkdir(repository);
  const git = async (...args) =>
    (await execFile("git", ["-C", repository, ...args])).stdout.trim();
  await git("init", "-b", "main");
  await writeFile(path.join(repository, "note.txt"), "packaged Git probe\n");
  await writeFile(
    path.join(repository, "package.json"),
    JSON.stringify({ scripts: { test: "node --test" } }),
  );
  await git("add", "note.txt", "package.json");
  await git(
    "-c",
    "user.name=Domain probe",
    "-c",
    "user.email=domain@localhost",
    "-c",
    "commit.gpgsign=false",
    "-c",
    "core.hooksPath=/dev/null",
    "commit",
    "-m",
    "probe",
  );
  const head = await git("rev-parse", "HEAD");
  const env = { ...process.env };
  delete env.DEVDESK_ACCESS_TOKEN;
  if (!env.DEVDESK_DOMAIN_TEST_GITHUB_REPO) {
    const fixtureBin = path.join(tmp, "bin");
    await mkdir(fixtureBin);
    await writeFile(path.join(fixtureBin, "gh"), "#!/bin/sh\nexit 1\n", {
      mode: 0o700,
    });
    env.PATH = [fixtureBin, env.PATH].join(path.delimiter);
  }
  host = spawn(hostBinary, ["--setup", "--web-dir", web, "--port", "0"], {
    env,
    cwd: tmp,
  });
  const exited = once(host, "exit");
  host.stderr.on("data", (data) => {
    hostLog += data;
  });
  const base = await new Promise((resolve, reject) => {
    const timer = setTimeout(
      () => reject(new Error("Host startup timed out")),
      15000,
    );
    host.stdout.on("data", (data) => {
      hostLog += data;
      const url = hostLog.match(/http:\/\/127\.0\.0\.1:\d+/)?.[0];
      if (url) {
        clearTimeout(timer);
        resolve(url);
      }
    });
    void exited.then(([code]) => {
      clearTimeout(timer);
      reject(new Error(`Host exited ${code}`));
    });
  });
  const native = async (action, ...args) =>
    JSON.parse(
      (
        await execFile("python3", [cli, base, action, ...args], {
          timeout: 40000,
        })
      ).stdout,
    );
  browser = await chromium.launch();
  page = await browser.newPage();
  second = await browser.newPage();
  for (const tab of [page, second]) {
    tab.on("pageerror", (error) => pageErrors.push(error.message));
    tab.on("console", (message) => {
      if (message.type() === "error") hostLog += `\nBrowser: ${message.text()}`;
    });
  }
  for (const tab of [page, second]) tab.setDefaultTimeout(12000);
  const rpc = async (tab, method, params = {}, { timeout } = {}) => {
    const response = await tab.request.post(base + "/rpc", {
      data: { jsonrpc: "2.0", id: crypto.randomUUID(), method, params },
      timeout,
    });
    assert.equal(response.status(), 200, await response.text());
    const reply = await response.json();
    assert(!reply.error, `${method}: ${JSON.stringify(reply.error)}`);
    return reply.result;
  };
  const loginBody = await sessionBody(base);
  await Promise.all([page, second].map(async (tab) => {
    const login = await tab.request.post(base + "/session", {
      headers: { "content-type": "application/json" },
      data: loginBody,
    });
    assert(login.ok(), await login.text());
    await tab.goto(base);
  }));
  await second.getByLabel("数据目录", { exact: true }).waitFor();
  await page
    .getByLabel("数据目录", { exact: true })
    .fill(path.join(tmp, "data"));
  await page.getByRole("button", { name: "初始化 / 打开数据集" }).click();
  await page.getByRole("heading", { name: "基础组件", exact: true }).waitFor();
  await second
    .getByRole("heading", { name: "基础组件", exact: true })
    .waitFor();
  await rpc(page, "domain.trust.add", {
    key_id: keyId,
    publisher,
    public_key: publicKeyBase64,
  });
  await page.getByText("v0.6.0", { exact: true }).waitFor();
  await page.getByText("GPT-6.2 Sol High", { exact: false }).first().waitFor();
  await rpc(page, "model.create", {
    command_id: crypto.randomUUID(),
    payload: {
      name: "Domain smoke model",
      scope: "global",
      data: {
        provider: "openai",
        model: "test-core-model",
        parameters: {},
        capabilities: ["structured-output", "tool-calling"],
      },
    },
  });
  await page.getByRole("tab", { name: "Internal Tools", exact: true }).click();
  await page.getByRole("button", { name: /Accept Step Outputs/ }).waitFor();
  await page.getByRole("button", { name: "历史记录", exact: true }).click();
  await page
    .getByRole("heading", { name: "历史记录", exact: true, level: 1 })
    .waitFor();
  await page.getByText("resource.changed", { exact: true }).first().waitFor();
  await page.getByRole("button", { name: "设置", exact: true }).click();
  await page.getByRole("heading", { name: "数据与运行" }).waitFor();
  assert.equal(
    await page.getByLabel("默认 Agent Harness", { exact: true }).inputValue(),
    (await rpc(page, "query.settings")).default_harness,
  );
  await page.getByLabel("全局并发额度", { exact: true }).fill("25");
  await page.getByRole("button", { name: "保存额度", exact: true }).click();
  await page.getByText("并发额度已保存", { exact: true }).waitFor();
  assert.equal((await rpc(page, "query.settings")).global_concurrency, 25);
  // A fresh runner may need to build the selected Docker recipe before registering it.
  const ready = {
    result: await rpc(
      page,
      "runtime.prepare_harness",
      { id: "builtin-harness-codex-managed:2" },
      { timeout: 15 * 60_000 },
    ),
  };
  assert.equal(ready.result.artifact.kind, "docker_image");
  assert.match(ready.result.artifact.image_id, /^sha256:[0-9a-f]{64}$/);
  assert.equal(
    (await rpc(page, "query.core.git.head", { path: repository })).head,
    head,
  );
  const openManagement = async (tab) => {
    const heading = tab.getByRole("heading", { name: "领域管理", exact: true });
    if (!(await heading.isVisible()))
      await tab.getByRole("button", { name: "领域管理", exact: true }).click();
    await heading.waitFor();
  };
  const packageRow = (tab, id, version) => tab.getByRole("listitem", {
    name: version ? `${id} ${version}` : new RegExp(`^${id} `),
    exact: version !== undefined,
  });
  const openDomain = async (tab, id, version) => {
    await openManagement(tab);
    await packageRow(tab, id, version).getByRole("button", { name: "打开", exact: true }).click();
  };
  await openManagement(page);
  await page.locator(".domain-management-summary").filter({ hasText: /已激活\s*0\s*个领域/ }).waitFor();

  const activate = async (file) => {
    await openManagement(page);
    await page.getByLabel("领域 ZIP").setInputFiles(file);
    const submit = async (name, method) => {
      const [response] = await Promise.all([
        page.waitForResponse(
          (r) =>
            r.url().endsWith("/rpc") &&
            r.request().postDataJSON()?.method === method,
        ),
        page.getByRole("button", { name, exact: true }).click(),
      ]);
      const reply = await response.json();
      assert(!reply.error, `${method}: ${JSON.stringify(reply.error)}`);
      return reply;
    };
    await submit("审阅权限", "domain.review");
    const installReply = await submit("确认安装", "domain.install");
    const row = packageRow(page, installReply.result.id, installReply.result.version);
    // A first activation reopens every project of the domain; give that time.
    const activated = page.waitForResponse(
      (r) =>
        r.url().endsWith("/rpc") &&
        r.request().postDataJSON()?.method === "domain.activate",
      { timeout: 30_000 },
    );
    await row.getByRole("button", { name: "激活", exact: true }).click();
    const activationReply = await (await activated).json();
    assert(!activationReply.error, JSON.stringify(activationReply.error));
  };
  await activate(gitZip);
  // Every loaded package sits in one group of the sidebar, which starts closed and
  // then keeps its state.
  for (const tab of [page, second]) {
    const group = tab.getByRole("button", { name: "已加载领域包", exact: true });
    await group.waitFor();
    if ((await group.getAttribute("aria-expanded")) !== "true") await group.click();
  }
  const gitPage = page.getByRole("button", { name: "Git repository" });
  await gitPage.click();
  await second.getByRole("button", { name: "Git repository" }).waitFor();
  await page.getByLabel("领域处理器").fill("git-probe.repository.head");
  await page.getByLabel("本地仓库路径").fill(repository);
  await page.getByRole("button", { name: "运行领域查询" }).click();
  await page.getByText(head, { exact: false }).waitFor();
  const webResult = JSON.parse(await page.locator("output").innerText());
  assert.deepEqual(webResult, await native("git", repository));
  assert.equal(webResult.head, head);
  assert.equal((await native("install-contract", gitZip)).digest, digests[0]);

  await activate(path.join(tmp, "stray-kit.zip"));
  await page.getByRole("button", { name: "Stray kit", exact: true }).click();
  await page
    .getByRole("alert")
    .filter({ hasText: "领域包与 Web Core 版本不兼容。" })
    .waitFor();

  await activate(manuscriptZip);
  await second
    .getByRole("button", { name: "Manuscript", exact: true })
    .waitFor();
  await second
    .getByRole("button", { name: "Git repository" })
    .waitFor({ state: "detached" });
  const result = await native("workflow");
  const manuscriptEpoch = (await rpc(page, "query.domain.active")).epoch;
  assert(
    await native(
      "entities",
      result.project_id,
      result.entity_id,
      result.sibling_id,
      result.proof_id,
      result.execution_id,
    ),
  );
  const documents = await rpc(page, "query.domain.invoke", {
    epoch: manuscriptEpoch,
    handler: "manuscript.documents.list",
    input: {},
    project_id: result.project_id,
  });
  // Titles come back as stored, with the editor's surrounding spaces.
  assert.deepEqual(documents.titles.map((title) => title.trim()).sort(), [
    "Draft",
    "Local manuscript",
  ]);
  assert.equal(documents.truncated, false);
  await assert.rejects(
    rpc(page, "query.domain.invoke", {
      epoch: manuscriptEpoch,
      handler: "manuscript.documents.list",
      input: {},
    }),
    /invalid_params/,
  );
  await page.getByRole("button", { name: "领域工作流" }).click();
  await page.getByLabel("项目 ID", { exact: true }).fill(result.project_id);
  await page.getByLabel("执行 ID").fill(result.execution_id);
  await page.getByRole("button", { name: "读取执行" }).click();
  const execution = page.getByLabel("领域执行结果");
  await execution.getByText("Local manuscript", { exact: false }).waitFor();
  const body = JSON.parse(await execution.innerText());
  assert.equal(body.record.id, result.execution_id);
  assert.equal(body.record.data.status, "completed");

  const mode = page.getByLabel("调度方式");
  await mode.locator('option[value="agent-workflow"]').waitFor({ state: "attached" });
  await mode.selectOption("manual");
  const owner = await native("prepare-owner");
  await page.getByLabel("归属项目 ID").fill(owner.project_id);
  await page.getByLabel("归属对象 ID").fill(owner.id);
  await page.getByLabel("归属对象修订").fill(String(owner.revision));
  const starting = page.waitForResponse(
    (r) =>
      r.url().endsWith("/rpc") &&
      r.request().postDataJSON()?.method === "domain.workflow.start",
  );
  await page.getByRole("button", { name: "启动工作流" }).click();
  const started = await (await starting).json();
  assert(!started.error, JSON.stringify(started.error));
  // The queue read reports the workflow of the owner as in flight: started, not yet dispatched.
  const queued = (
    await rpc(page, "query.domain.entities", {
      epoch: manuscriptEpoch,
      project_id: started.result.project_id,
      types: ["manuscript.document:1"],
    })
  ).records.find((row) => row.id === owner.id);
  assert.equal(queued.workflow.active, true);
  assert.deepEqual(queued.workflow.last, {
    id: started.result.execution_id,
    status: "queued",
    workflow_ref: "manuscript.workflow:1",
  });
  // A project with a workflow in flight stays where it is; the Host says why.
  await assert.rejects(
    rpc(page, "domain.project.remove", {
      epoch: manuscriptEpoch,
      project_id: started.result.project_id,
      command_id: crypto.randomUUID(),
    }),
    /domain_busy/,
  );
  const manual = await native(
    "manual",
    started.result.project_id,
    started.result.execution_id,
  );
  assert(
    await native("check-foreign-entity", manual.project_id, result.entity_id),
  );
  // A tool step reads the entities of the project it runs in, without naming a project.
  assert.deepEqual(await native("list-through-step"), [
    "Draft",
    "Local manuscript",
  ]);
  // Any project of the domain can be removed, also where the package has no project connection.
  const removable = await rpc(page, "domain.project.create", {
    epoch: manuscriptEpoch,
    command_id: crypto.randomUUID(),
    title: "Removable",
  });
  const listed = async () =>
    (
      await rpc(page, "query.project_directory", {
        domain_epoch: manuscriptEpoch,
      })
    ).projects.some((row) => row.id === removable.id);
  assert.equal(await listed(), true);
  assert.deepEqual(
    await rpc(page, "domain.project.remove", {
      epoch: manuscriptEpoch,
      project_id: removable.id,
      command_id: crypto.randomUUID(),
    }),
    { id: removable.id, removed: true },
  );
  assert.equal(await listed(), false);
  // A package without an extension group gets none of the engineering tools the kernel has.
  assert(
    !(
      await rpc(page, "query.configuration_index", {
        domain_epoch: manuscriptEpoch,
      })
    ).records.some((row) => row.id.startsWith("engineering-")),
  );

  await second.getByRole("button", { name: "Manuscript", exact: true }).click();
  await second.getByLabel("领域处理器").waitFor();
  assert.match(hostLog, /Runtime:/);
  const pid = host.pid;
  const waiting = await native("unload");
  await openManagement(second);
  await second.getByRole("list", { name: "已安装的领域包" }).waitFor();
  await packageRow(second, "manuscript").waitFor({ state: "detached" });
  await writeFile(
    path.join(repository, "package.json"),
    JSON.stringify({ scripts: { test: "no test specified" } }),
  );
  await activate(softwareZip);
  await openDomain(second, "software-development");
  const softwareNav = (tab) =>
    tab.getByRole("navigation", { name: "软件开发导航" });
  // Discussion, the catalogs and history are listed once, outside every package.
  const sharedEntry = (tab, name) =>
    tab
      .getByRole("navigation", { name: "工作台导航" })
      .getByRole("button", { name, exact: true });
  for (const tab of [page, second]) {
    await softwareNav(tab).waitFor();
    await tab.getByRole("heading", { name: "功能开发", exact: true }).waitFor();
    for (const name of [
      "Git",
      "领域工作流",
      "分支队列",
      "Pull Requests 与 Diff",
      "工程设置",
    ]) {
      assert.equal(
        await tab.getByRole("button", { name, exact: true }).count(),
        0,
        name,
      );
    }
    for (const name of ["角色讨论", "流程与规范", "角色与代理", "基础组件", "历史记录"]) {
      assert.equal(
        await softwareNav(tab).getByRole("button", { name, exact: true }).count(),
        0,
        name,
      );
    }
  }
  const analystRole = "software-development.role-analyst";
  await sharedEntry(page, "角色讨论").click();
  await page
    .getByLabel("讨论范围", { exact: true })
    .selectOption({ label: "SD · 不指定项目" });
  await page.getByLabel("讨论项目", { exact: true }).waitFor();
  await page
    .getByLabel("讨论角色", { exact: true })
    .selectOption(analystRole);
  const discussionAgent = page.getByLabel("Agent", { exact: true });
  const active = await rpc(page, "query.domain.active");
  const analystId = active.defaults.role_agent_bindings[`${analystRole}:2`];
  const globalAgents = await rpc(page, "query.configuration_index", {
    domain_epoch: active.epoch,
    kind: "agent",
    scope: "global",
  });
  const packagedAgentIds = new Set(
    active.sources.filter((row) => row.type === "agent").map(({ id }) => id),
  );
  const packagedAnalysts = globalAgents.records.filter(
    (row) =>
      packagedAgentIds.has(row.id) &&
      row.role_ref?.split(":")[0] === analystRole,
  );
  const packagedAnalystIds = packagedAnalysts.map(({ id }) => id).sort();
  assert(
    packagedAnalystIds.includes(analystId),
    "The default Analyst binding must resolve to a global Agent",
  );
  await discussionAgent.selectOption(analystId);
  const analystOptionIds = await discussionAgent.evaluate((select) =>
    Array.from(select.options, (option) => option.value)
      .filter(Boolean)
      .sort(),
  );
  assert.deepEqual(analystOptionIds, packagedAnalystIds);
  await page.getByRole("heading", { name: "Agent能力", exact: true }).waitFor();
  assert.equal(await page.getByText("Agent定义", { exact: true }).count(), 0);
  await page.getByText("角色经验", { exact: true }).click();
  await page.getByText("0 条经验", { exact: true }).waitFor();
  assert(
    await page
      .getByRole("button", { name: "开始 / 续用讨论", exact: true })
      .isEnabled(),
  );
  await page.getByRole("button", { name: "领域管理", exact: true }).click();
  await page.getByRole("heading", { name: "领域管理", exact: true }).waitFor();
  const workbenchButton = packageRow(page, "software-development").getByRole("button", { name: "打开", exact: true });
  await workbenchButton.click();
  await softwareNav(page).waitFor();
  const scope = { domain_epoch: active.epoch };
  const hostRoot = await realpath(path.join(tmp, "data"));
  const softwareParent = path.join(await realpath(tmp), "software-data");
  const softwareRoot = path.join(softwareParent, "software-development");
  const storageQuery = { epoch: active.epoch };
  const initialStorage = await rpc(page, "query.domain.storage", storageQuery);
  assert.equal(initialStorage.data_root, path.join(hostRoot, "software-development"));
  assert.equal(initialStorage.configured_root, null);
  await assert.rejects(
    rpc(page, "domain.storage.configure", {
      ...storageQuery,
      expected_revision: initialStorage.revision,
      data_root: path.join(hostRoot, "core"),
    }),
    /请选择数据父目录/,
  );
  await page.getByRole("button", { name: "领域管理", exact: true }).click();
  await page.getByRole("button", { name: "设置", exact: true }).click();
  await page
    .getByRole("heading", { name: "数据与运行", exact: true })
    .waitFor();
  assert.equal(
    await page.getByRole("region", { name: "领域数据目录设置" }).count(),
    0,
  );
  await openManagement(page);
  await workbenchButton.click();
  await softwareNav(page)
    .getByRole("button", { name: "项目设置", exact: true })
    .click();
  const dataPanel = page
    .locator("main.sd-settings-page > section.panel")
    .filter({
      has: page.getByRole("heading", { name: "数据与运行", exact: true }),
    });
  const storagePanel = dataPanel.getByRole("region", {
    name: "领域数据目录设置",
  });
  await storagePanel
    .getByLabel("数据父目录", { exact: true })
    .fill(softwareParent);
  assert(
    await storagePanel.evaluate(
      (row) => row.parentElement.lastElementChild === row,
    ),
  );
  await storagePanel
    .getByRole("button", { name: "保存领域数据目录", exact: true })
    .click();
  await page.getByText("领域数据目录已保存", { exact: true }).waitFor();
  const savedStorage = await rpc(page, "query.domain.storage", storageQuery);
  assert.equal(savedStorage.configured_root, softwareParent);
  await assert.rejects(
    rpc(page, "domain.storage.configure", {
      ...storageQuery,
      expected_revision: initialStorage.revision,
      data_root: null,
    }),
    /revision_conflict/,
  );
  await softwareNav(page)
    .getByRole("button", { name: "功能开发", exact: true })
    .click();
  await storagePanel.waitFor({ state: "detached" });
  assert.equal(
    (await rpc(page, "query.project_directory", scope)).total_projects,
    0,
  );
  async function configurationIndex(context, history = false) {
    const records = [];
    let total, version;
    do {
      const batch = await rpc(page, "query.configuration_index", {
        ...context,
        include_history: history,
        offset: records.length,
        ...(version && { index_version: version }),
      });
      assert(batch.records.length || !batch.total, "Configuration page made no progress");
      records.push(...batch.records);
      total = batch.total;
      version = batch.index_version;
    } while (records.length < total);
    assert.equal(records.length, total);
    return records.map((row) => row.id);
  }
  const historyIds = await configurationIndex(scope, true);
  const currentIds = await configurationIndex(scope);
  // Entity-only preflights and their exclusive dependencies are not listed.
  const privateIdentities = [
    "project-test-preflight",
    "repository-preflight",
    "detect-test-entry",
    "preflight-contract",
    "repository-revision",
    "test-configuration",
  ].map((name) => `software-development.${name}`);
  const automation = new Set(
    active.sources
      .map(({ id }) => id)
      .filter((id) => privateIdentities.includes(id.split(":")[0])),
  );
  assert.equal(
    new Set([...automation].map((id) => id.split(":")[0])).size,
    privateIdentities.length,
  );
  const packaged = new Set(active.sources.map(({ id }) => id));
  // In-flight work keeps the workflow revisions its entity types name. What only those
  // revisions use is an implementation detail, and is private even in the history.
  const archive = Object.entries(unzip(await readFile(softwareZip)))
    .filter(([name]) => /^configurations\/.+\/.+\.json$/.test(name))
    .map(([, content]) => JSON.parse(content.toString("utf8")));
  const named = (value, found = new Set()) => {
    if (typeof value === "string") {
      if (packaged.has(value)) found.add(value);
    } else if (value && typeof value === "object")
      Object.values(value).forEach((child) => named(child, found));
    return found;
  };
  const uses = new Map(
    archive
      .filter(({ identity }) => identity)
      .map(({ supersedes: _, ...row }) => [
        `${row.identity}:${row.revision}`,
        named(row),
      ]),
  );
  const closure = (roots) => {
    const seen = new Set();
    for (const pending = [...roots]; pending.length; ) {
      const id = pending.pop();
      if (!uses.has(id) || seen.has(id)) continue;
      seen.add(id);
      pending.push(...uses.get(id));
    }
    return seen;
  };
  const entityWorkflows = Object.values(active.entity_types).flatMap((type) =>
    Object.keys(type.workflows ?? {}),
  );
  for (const id of entityWorkflows) assert(packaged.has(id), id);
  const ofEntities = closure(entityWorkflows);
  const visible = closure([
    ...[...packaged].filter((id) => !ofEntities.has(id)),
    ...Object.values(active.defaults),
  ]);
  const privateHistory = new Set(
    [...ofEntities].filter((id) => !visible.has(id)),
  );
  for (const id of automation) assert(privateHistory.has(id), id);
  assert(!privateHistory.has(active.defaults.workflow_ref));
  assert(!privateHistory.has(active.defaults.task_workflow_ref));
  const latest = new Map();
  for (const id of packaged) {
    const [identity, revision] = id.split(":");
    latest.set(identity, Math.max(latest.get(identity) ?? 0, Number(revision)));
  }
  const unlisted = new Set(automation);
  for (const id of packaged) {
    const [identity, revision] = id.split(":");
    if (Number(revision) < latest.get(identity)) unlisted.add(id);
  }
  // Even when history is requested, entity-only implementation details
  // remain private. The default index also omits superseded revisions.
  for (const [ids, hidden] of [
    [historyIds, privateHistory],
    [currentIds, unlisted],
  ]) {
    assert.deepEqual(
      ids.filter((id) => id.startsWith("software-development.")).sort(),
      [...packaged].filter((id) => !hidden.has(id)).sort(),
    );
  }
  assert(currentIds.includes(active.defaults.workflow_ref));
  assert(currentIds.includes(active.defaults.task_workflow_ref));
  assert(currentIds.includes("software-development.skill-deliverable-validation:4"));
  assert(
    (await rpc(page, "query.workflows", scope)).records.every(
      (row) => !unlisted.has(row.id),
    ),
  );
  for (let offset = 0; offset < active.sources.length; offset += 64) {
    const expected = active.sources.slice(offset, offset + 64);
    const actual = await rpc(page, "query.configuration_records", {
      ...scope,
      refs: expected.map((row) => row.id),
    });
    assert.deepEqual(
      actual.records.map(({ id, content_hash }) => [id, content_hash]),
      expected.map(({ id, content_hash }) => [id, content_hash]),
    );
  }
  for (const [group, tab, name] of [
    ["基础组件", "Skills", "Requirements Analysis"],
    ["角色与代理", "Role", "Requirements Analyst"],
    ["角色与代理", "Capability", "Requirements Analysis Capability"],
    ["角色与代理", "Agent", "Requirements Analyst"],
    ["流程与规范", "Delivery", "Source Branch Publication Receipt"],
    ["流程与规范", "Spec", "PRD Specification"],
  ]) {
    await sharedEntry(page, group).click();
    await page.getByRole("tab", { name: tab, exact: true }).click();
    await page
      .getByText(name, { exact: false })
      .filter({ visible: true })
      .first()
      .waitFor();
  }
  await page.getByRole("tab", { name: "Workflow", exact: true }).click();
  await page
    .getByText("Feature Development", { exact: false })
    .filter({ visible: true })
    .first()
    .waitFor();
  assert.equal(
    await page.getByRole("button", { name: "返回流程列表", exact: true }).count(),
    0,
  );
  await page.getByRole("tab", { name: "Standard", exact: true }).click();
  await page
    .getByLabel("查看 Standard", { exact: true })
    .selectOption(active.defaults.standard_ref);
  await page
    .getByText("Engineering Standard", { exact: false })
    .filter({ visible: true })
    .first()
    .waitFor();
  await page.getByText(/不可变规范快照/).waitFor();
  await page.getByText(/使用位置 · 当前 Standard/).click();
  await page.getByText(/使用位置 · 当前 Standard.*（0）/).waitFor();
  const software = await native("software", repository, head, softwareZip);
  const project = software.run.project_id;
  const scopedProject = { ...scope, project_id: project };
  const database = path.join(
    softwareRoot,
    "projects",
    project,
    "project.sqlite3",
  );
  await access(database);
  await assert.rejects(
    access(path.join(hostRoot, "projects", project, "project.sqlite3")),
  );
  assert.equal(
    (await rpc(page, "query.workspace", scopedProject)).project_database,
    database,
  );
  assert.deepEqual(
    (await rpc(page, "query.domain.storage", storageQuery)).project_roots,
    [{ data_root: softwareRoot, projects: 1 }],
  );
  const bundledSkill = active.sources.find((row) => row.type === "skill");
  const bundledRole = active.sources.find((row) => row.type === "role");
  assert.equal((await rpc(page, "query.project_directory")).total_projects, 0);
  assert(
    (await rpc(page, "query.project_directory", scope)).projects.some(
      (row) => row.id === project,
    ),
  );
  // Read every page: engineering tools need not appear on the first page.
  const projectIndex = await configurationIndex(scopedProject);
  assert(projectIndex.every((id) => !unlisted.has(id)));
  assert(
    projectIndex.includes("engineering-tool-workspace-current:2"),
    JSON.stringify(projectIndex.filter((id) => id.startsWith("engineering-"))),
  );
  assert(projectIndex.includes("builtin-tool-workflow-start:5"));
  assert(
    (await rpc(page, "query.workflows", scopedProject)).records.every(
      (row) => !unlisted.has(row.id),
    ),
  );
  const githubRepo = process.env.DEVDESK_DOMAIN_TEST_GITHUB_REPO;
  const retainedRepository = "fixture/keep-test";
  if (!githubRepo) {
    const retained = await rpc(page, "domain.project.create", {
      epoch: active.epoch,
      command_id: crypto.randomUUID(),
      title: "Retained project",
    });
    const retainedScope = { ...scope, project_id: retained.id };
    const current = (await rpc(page, "query.workspace", retainedScope))
      .active_project;
    await rpc(page, "project.update", {
      ...retainedScope,
      target: retained.id,
      command_id: crypto.randomUUID(),
      expected_revision: current.revision,
      payload: {
        workspace_definition: {
          repository: retainedRepository,
          mainline: "main",
          path: "",
        },
      },
    });
  }
  const projectRole = await rpc(page, "role.create", {
    ...scopedProject,
    command_id: crypto.randomUUID(),
    payload: {
      name: "Software project specialist",
      scope: `project:${project}`,
      data: { instructions: "# Project duty" },
    },
  });
  const coreIndex = await rpc(page, "query.configuration_index", {
    include_history: true,
  });
  assert(
    coreIndex.records.every(
      (row) => !row.id.startsWith("software-development."),
    ),
  );
  assert(!coreIndex.records.some((row) => row.id === projectRole.id));
  assert(
    (await rpc(page, "query.configuration_index", scope)).records.some(
      (row) => row.id === projectRole.id,
    ),
  );
  await assert.rejects(
    rpc(page, "query.configuration_records", { refs: [projectRole.id] }),
    /not_found/,
  );
  const [originalRole] = (
    await rpc(page, "query.configuration_records", {
      ...scopedProject,
      refs: [bundledRole.id],
    })
  ).records;
  const revisedRole = await rpc(page, "role.revise", {
    ...scopedProject,
    command_id: crypto.randomUUID(),
    target: originalRole.id,
    expected_revision: originalRole.revision,
    payload: {
      name: originalRole.name,
      data: { instructions: "Domain role revision for this project" },
    },
  });
  assert(
    (
      await rpc(page, "query.configuration_records", {
        ...scopedProject,
        refs: [revisedRole.id],
      })
    ).records.some((row) => row.id === revisedRole.id),
  );
  await assert.rejects(
    rpc(page, "query.configuration_records", {
      refs: [bundledRole.id, revisedRole.id],
    }),
    /not_found/,
  );
  assert(!Object.hasOwn(coreIndex.catalog_version.source_epochs, project));
  assert(
    Object.hasOwn(
      (await rpc(page, "query.configuration_index", scope)).catalog_version
        .source_epochs,
      project,
    ),
  );
  const readConfigurationClock = async (tab, epoch) => {
    const url = new URL("/events?tail=true&configuration=true", base);
    if (epoch !== null) url.searchParams.set("domain_epoch", String(epoch));
    // Use the tab's session on a separate connection so this probe can run
    // while the workbench holds open its own browser event streams.
    const cookies = await tab.context().cookies(url.href);
    const request = get(url, {
      headers: {
        accept: "text/event-stream",
        cookie: cookies.map(({ name, value }) => `${name}=${value}`).join("; "),
      },
      signal: AbortSignal.timeout(15000),
    });
    const [response] = await once(request, "response");
    assert.equal(
      response.statusCode,
      200,
      `Configuration stream ${epoch ?? "Core"}`,
    );
    assert.match(response.headers["content-type"], /^text\/event-stream/);
    let pending = "";
    for await (const chunk of response.setEncoding("utf8")) {
      const lines = (pending + chunk).split("\n");
      pending = lines.pop();
      for (const line of lines) {
        if (!line.startsWith("data:")) continue;
        const version = JSON.parse(line.slice(5)).configuration_version;
        if (version) return version;
      }
    }
    throw new Error(
      `Configuration stream ${epoch ?? "Core"} closed before its clock`,
    );
  };
  const [coreClock, domainClock] = await Promise.all([
    readConfigurationClock(page, null),
    readConfigurationClock(second, active.epoch),
  ]);
  assert(!Object.hasOwn(coreClock.source_epochs, project));
  assert(Object.hasOwn(domainClock.source_epochs, project));
  await assert.rejects(
    rpc(page, "query.configuration_records", { refs: [bundledSkill.id] }),
    /not_found/,
  );
  await assert.rejects(
    rpc(page, "query.configuration_usage", { id: bundledSkill.id }),
    /not_found/,
  );
  await assert.rejects(
    rpc(page, "query.configuration_index", { domain_epoch: "invalid" }),
    /invalid_params/,
  );
  await assert.rejects(
    rpc(page, "query.configuration_index", { domain_epoch: active.epoch - 1 }),
    /domain_epoch_conflict/,
  );
  await sharedEntry(page, "基础组件").click();
  await page.getByRole("tab", { name: "Skills", exact: true }).click();
  await page
    .getByRole("button", { name: /Requirements Analysis/ })
    .first()
    .click();
  // An entry opens for reading; its fields unlock with the edit button.
  await page.getByRole("button", { name: "编辑 Skill", exact: true }).click();
  await page.getByLabel("名称", { exact: true }).fill("Software skill draft");
  await page.getByRole("button", { name: "领域管理", exact: true }).click();
  await sharedEntry(page, "基础组件").click();
  await page.getByRole("tab", { name: "Skills", exact: true }).click();
  await page
    .getByRole("heading", { name: "Skill 管理", exact: true })
    .waitFor();
  // There is one catalog page now: the draft is still there, and the platform's
  // own entries hold none of the package's.
  assert.equal(
    await page.getByLabel("名称", { exact: true }).inputValue(),
    "Software skill draft",
  );
  await page
    .getByRole("group", { name: "来源" })
    .getByRole("button", { name: "Core", exact: true })
    .click();
  assert.equal(
    await page.getByRole("button", { name: /Requirements Analysis/ }).count(),
    0,
  );
  await openDomain(page, "software-development");
  await softwareNav(page).waitFor();

  const settingsId = "software-development.engineering-settings";
  for (const tab of [page, second]) {
    await softwareNav(tab)
      .getByRole("button", { name: "项目设置", exact: true })
      .click();
    await tab.getByRole("heading", { name: "数据与运行" }).waitFor();
  }
  assert.equal(await page.locator(".app").count(), 1);
  assert.equal(await page.locator("iframe:not(#devdesk-connection-probe)").count(), 0);
  const style = page.locator(
    'link[href*="/domain-assets/"][href$="/workbench.css"]',
  );
  assert.equal(await style.count(), 1);
  const oldAsset = `/domain-assets/${active.active.id}/${software.epoch}/${digests[2]}/ui/web/workbench.mjs`;
  assert.equal((await page.request.get(base + oldAsset)).status(), 200);
  const nativeSettings = await native(
    "contribution",
    String(software.epoch),
    settingsId,
    JSON.stringify({ project_id: project }),
  );
  const uiSettings = await page.evaluate(
    async ({ epoch, contribution, project }) => {
      const response = await fetch("/rpc", {
        method: "POST",
        headers: { "content-type": "application/json" },
        body: JSON.stringify({
          jsonrpc: "2.0",
          id: 1,
          method: "query.domain.contribution",
          params: { epoch, contribution, input: { project_id: project } },
        }),
      });
      return (await response.json()).result;
    },
    { epoch: software.epoch, contribution: settingsId, project },
  );
  assert.deepEqual(uiSettings, nativeSettings);
  assert.deepEqual(
    software.contributions.map(({ id }) => id),
    [
      "software-development.branches",
      "software-development.delivery",
      settingsId,
    ],
  );
  let feature;
  if (githubRepo) {
    assert.match(
      githubRepo,
      /^(?!.*(?:^|\/)\.\.?\/)[a-z0-9_.-]+\/[a-z0-9_.-]*test[a-z0-9_.-]*$/i,
    );
    const rpcReply = (method, matches = () => true) =>
      page.waitForResponse(
        (response) => {
          if (!response.url().endsWith("/rpc")) return false;
          const body = response.request().postDataJSON();
          return body?.method === method && matches(body.params);
        },
        { timeout: 40_000 },
      );
    const accepted = async (pending) => {
      const reply = await (await pending).json();
      assert(!reply.error, JSON.stringify(reply.error));
      return reply.result;
    };
    await softwareNav(page)
      .getByRole("button", { name: "功能开发", exact: true })
      .click();
    await page.getByRole("navigation", { name: "软件开发导航" }).waitFor();
    await page
      .getByRole("button", { name: "打开 GitHub 项目", exact: true })
      .first()
      .click();
    const dialog = page.getByRole("dialog");
    await dialog
      .getByLabel("GitHub 仓库（owner/repo 或 URL）")
      .fill(githubRepo);
    await dialog
      .getByLabel("主分支")
      .fill(process.env.DEVDESK_DOMAIN_TEST_GITHUB_BRANCH || "main");
    await dialog.getByLabel("项目名称").fill("P5 domain Web acceptance");
    const creating = rpcReply("domain.project.create");
    await dialog.getByRole("button", { name: "确认", exact: true }).click();
    const connected = await accepted(creating);
    await page
      .getByLabel("当前项目", { exact: true })
      .locator(`option[value="${connected.id}"]`)
      .waitFor({ state: "attached" });
    await page
      .getByText("GitHub 已接入", { exact: true })
      .waitFor({ timeout: 120_000 });
    await page.getByRole("button", { name: "项目设置", exact: true }).click();
    await page.getByLabel("基础 Standard", { exact: true }).waitFor();
    assert.equal(
      await page.getByLabel("基础 Standard", { exact: true }).inputValue(),
      software.standard_ref,
    );
    const saving = rpcReply("project.configuration.update");
    await page
      .getByRole("button", { name: "保存项目配置", exact: true })
      .click();
    await accepted(saving);
    await page
      .getByRole("button", { name: "恢复领域默认配置", exact: true })
      .click();
    assert.equal(
      await page.getByLabel("基础 Standard", { exact: true }).inputValue(),
      software.standard_ref,
    );
    await page.getByText("集成新项目", { exact: true }).click();
    await page.getByLabel("GitHub 仓库", { exact: true }).fill(githubRepo);
    await page
      .getByLabel("主分支", { exact: true })
      .fill(process.env.DEVDESK_DOMAIN_TEST_GITHUB_BRANCH || "main");
    const reopening = rpcReply("domain.project.create");
    await page
      .getByRole("button", { name: "登记项目并配置", exact: true })
      .click();
    assert.equal((await accepted(reopening)).id, connected.id);
    await page.getByRole("button", { name: "功能开发", exact: true }).click();
    await page.getByRole("button", { name: "新 Feature", exact: true }).click();
    await dialog.getByLabel("Feature 名称").fill("P5 Web domain feature");
    await dialog
      .getByLabel("初始需求", { exact: true })
      .fill("验证领域页面创建 Feature 后可查看执行和历史。");
    const creatingFeature = rpcReply("domain.entity.put");
    await dialog.getByRole("button", { name: "确认", exact: true }).click();
    feature = {
      project: connected.id,
      id: (await accepted(creatingFeature)).id,
    };
    const branches = rpcReply(
      "query.domain.invoke",
      (params) => params.handler === "software-development.branches.list",
    );
    await page
      .getByRole("button", { name: "展开 P5 Web domain feature", exact: true })
      .click();
    const webBranch = await accepted(branches);
    assert.deepEqual(
      webBranch,
      await native(
        "invoke",
        String(software.epoch),
        "software-development.branches.list",
        JSON.stringify({ feature_id: feature.id, after: null }),
        connected.id,
      ),
    );
    const history = await native(
      "project-read",
      "query.history",
      connected.id,
      "{}",
    );
    assert(
      JSON.stringify(history).includes("domain.entity.put"),
      JSON.stringify(history).slice(0, 300),
    );
  }
  await softwareNav(page)
    .getByRole("button", { name: "项目设置", exact: true })
    .click();
  await page.getByRole("button", { name: "历史记录", exact: true }).click();
  await page
    .getByRole("heading", { name: "历史记录", exact: true, level: 1 })
    .waitFor();
  await page.goBack();
  await page.getByRole("heading", { name: "项目设置", exact: true }).first().waitFor();

  // A domain's lifecycle invalidates its own pages. Other domains remain enabled.
  const softwareDirectory = await rpc(page, "query.domain.active", { domain_id: "software-development" });
  await rpc(page, "domain.deactivate", {
    epoch: softwareDirectory.epoch,
    digest: softwareDirectory.active.digest,
  });
  await activate(manuscriptZip);
  await second
    .getByRole("navigation", { name: "软件开发导航" })
    .waitFor({ state: "detached" });
  await second
    .locator('link[href*="/domain-assets/"][href$="/workbench.css"]')
    .waitFor({ state: "detached" });
  assert.equal((await second.request.get(base + oldAsset)).status(), 404);
  assert(
    await native(
      "stale-contribution",
      String(software.epoch),
      settingsId,
      project,
    ),
  );
  const original = await native("read", result.project_id, result.execution_id);
  assert.equal(original.record.id, result.execution_id);
  assert.equal(original.record.data.status, "completed");
  const entity = await native(
    "read-entity",
    result.project_id,
    result.entity_id,
  );
  assert.equal(entity.revision, 2);
  assert.equal(entity.data.title, "  Local manuscript  ");
  const restoredWaiting = await native(
    "read",
    waiting.project_id,
    waiting.execution_id,
  );
  assert.equal(restoredWaiting.runtime.steps[0].status, "waiting_confirmation");
  await openManagement(page);
  await packageRow(page, "software-development", software.version)
    .getByRole("button", { name: "激活", exact: true })
    .click();
  await softwareNav(page).waitFor();
  await second.getByRole("button", { name: "software-development", exact: true }).waitFor();
  await openDomain(second, "software-development", software.version);
  await softwareNav(second).waitFor();
  await page.getByRole("button", { name: "领域管理", exact: true }).click();
  const preserved = await native("read", project, software.run.execution_id);
  assert.equal(preserved.record.data.status, "completed");
  assert.equal(
    preserved.domain_submission.entities.test_configuration,
    software.proof_id,
  );
  const updatedEpoch = (await rpc(page, "query.domain.active")).epoch;
  const restoredStorage = await rpc(page, "query.domain.storage", {
    epoch: updatedEpoch,
  });
  assert.equal(restoredStorage.configured_root, softwareParent);
  const resetStorage = await rpc(page, "domain.storage.configure", {
    epoch: updatedEpoch,
    expected_revision: restoredStorage.revision,
    data_root: null,
  });
  assert.equal(resetStorage.data_root, path.join(hostRoot, "software-development"));
  assert(
    resetStorage.project_roots.some(
      (root) => root.data_root === softwareRoot && root.projects > 0,
    ),
  );
  assert.equal(
    (
      await rpc(page, "query.workspace", {
        project_id: project,
        domain_epoch: updatedEpoch,
      })
    ).project_database,
    database,
  );

  await openManagement(page);
  await packageRow(page, "software-development", software.version)
    .getByRole("button", { name: "卸载", exact: true })
    .click();
  await openManagement(second);
  await packageRow(second, "software-development", software.version).getByText("未激活", { exact: true }).waitFor();
  assert.equal(
    (
      await rpc(second, "query.configuration_index", { include_history: true })
    ).records.some((row) => row.id.startsWith("software-development.")),
    false,
  );
  await second.getByRole("button", { name: "基础组件", exact: true }).click();
  await second.getByRole("tab", { name: "Model", exact: true }).click();
  await second
    .getByText("Domain smoke model", { exact: false })
    .first()
    .waitFor();

  if (!githubRepo) {
    // Give an existing project a retained GitHub registration. The fixture gh
    // exits locally if reopening tries to start a first connection.
    await activate(softwareZip);
    await softwareNav(page).waitFor();
    const removalEpoch = (await rpc(page, "query.domain.active")).epoch;
    const reopenedScope = { domain_epoch: removalEpoch, project_id: project };
    const existing = (await rpc(page, "query.workspace", reopenedScope))
      .active_project;
    const connection = { repository: "fixture/reopen-test", mainline: "main" };
    await rpc(page, "project.update", {
      ...reopenedScope,
      target: project,
      command_id: crypto.randomUUID(),
      expected_revision: existing.revision,
      payload: { workspace_definition: { ...connection, path: "" } },
    });
    const projectUrl = new URL(page.url());
    projectUrl.searchParams.set("project_id", project);
    projectUrl.searchParams.set("tab", "projects");
    await Promise.all([
      page.goto(projectUrl.href),
      second.goto(projectUrl.href),
    ]);
    const projectCard = (tab, repository = connection.repository) =>
      tab
        .locator(".sd-project-list")
        .getByRole("button")
        .filter({ hasText: repository });
    const projectOption = (tab) =>
      tab
        .getByRole("combobox", { name: "当前项目" })
        .locator(`option[value="${project}"]`);
    await Promise.all([page, second].map((tab) => projectCard(tab).waitFor()));
    await Promise.all(
      [page, second].map((tab) =>
        projectOption(tab).waitFor({ state: "attached" }),
      ),
    );
    const removed = page.waitForResponse(
      (response) =>
        response.request().postDataJSON()?.method === "domain.project.remove",
    );
    // The removal slot renders beside the save button in the page's own form.
    const projectActions = page.locator("form").filter({
      has: page.getByRole("button", { name: "保存项目配置", exact: true }),
    });
    await projectActions
      .getByRole("button", { name: "移除项目", exact: true })
      .click();
    const removalReply = await removed;
    assert.equal((await removalReply.json()).result?.id, project);
    await Promise.all(
      [page, second].map((tab) =>
        tab.waitForURL((url) => !url.searchParams.has("project_id")),
      ),
    );
    // The removal slot clears the project and the page keeps its view: the
    // projects page now lists what is left.
    await page
      .getByRole("heading", { name: "项目设置", exact: true, level: 1 })
      .waitFor();
    await projectCard(second, retainedRepository).waitFor();
    await projectCard(second).waitFor({ state: "detached" });
    await Promise.all(
      [page, second].map((tab) =>
        projectOption(tab).waitFor({ state: "detached" }),
      ),
    );
    await softwareNav(page)
      .getByRole("button", { name: "项目设置", exact: true })
      .click();
    await projectCard(page, retainedRepository).waitFor();
    await projectCard(page).waitFor({ state: "detached" });
    await softwareNav(page)
      .getByRole("button", { name: "功能开发", exact: true })
      .click();
    assert(
      !(
        await rpc(page, "query.project_directory", {
          domain_epoch: removalEpoch,
        })
      ).projects.some((entry) => entry.id === project),
    );
    await assert.rejects(
      rpc(page, "query.workspace", reopenedScope),
      /not_found/,
    );
    await access(database);

    await page
      .getByRole("button", { name: "打开 GitHub 项目", exact: true })
      .first()
      .click();
    const open = page.getByRole("dialog");
    await open
      .getByLabel("GitHub 仓库（owner/repo 或 URL）")
      .fill(connection.repository);
    const reopened = page.waitForResponse(
      (response) =>
        response.request().postDataJSON()?.method === "domain.project.create",
    );
    await open.getByRole("button", { name: "确认", exact: true }).click();
    assert.equal((await (await reopened).json()).result?.id, project);
    await page.waitForURL(
      (url) => url.searchParams.get("project_id") === project,
    );
    await projectCard(second).waitFor();
    await projectOption(second).waitFor({ state: "attached" });
    assert.equal(
      (await rpc(page, "query.workspace", reopenedScope)).project_database,
      database,
    );
    const retained = await native("read", project, software.run.execution_id);
    assert.equal(
      retained.domain_submission.entities.test_configuration,
      software.proof_id,
    );
    await rpc(
      page,
      "domain.project.remove",
      removalReply.request().postDataJSON().params,
    );
    assert(
      (
        await rpc(page, "query.project_directory", {
          domain_epoch: removalEpoch,
        })
      ).projects.some((entry) => entry.id === project),
    );

    // Reopen the same repository after uninstalling the release that created it.
    const nextZip = path.join(tmp, "software-next.zip");
    await writeInlineFixture(nextZip, softwareZip, "-project-reuse");
    const countBeforeUpgrade = (
      await rpc(page, "query.project_directory", { domain_epoch: removalEpoch })
    ).total_projects;
    const oldProof = await native("read-entity", project, software.proof_id);
    await rpc(page, "domain.uninstall", {
      epoch: removalEpoch,
      digest: digests[2],
    });
    await openManagement(page);
    await packageRow(page, "software-development", software.version).waitFor({ state: "detached" });
    await activate(nextZip);
    const upgraded = await rpc(page, "query.domain.active");
    assert.equal(upgraded.active.id, "software-development");
    assert.notEqual(upgraded.active.digest, digests[2]);
    const reopenedOnUpgrade = await rpc(page, "domain.project.create", {
      epoch: upgraded.epoch,
      command_id: crypto.randomUUID(),
      title: "Reopened across releases",
      connection,
      reuse_connection: true,
    });
    assert.equal(reopenedOnUpgrade.id, project);
    const upgradedScope = { project_id: project, domain_epoch: upgraded.epoch };
    assert.equal(
      (await rpc(page, "query.workspace", upgradedScope)).project_database,
      database,
    );
    assert.equal(
      (await rpc(page, "query.project_directory", upgradedScope))
        .total_projects,
      countBeforeUpgrade,
    );
    const oldRun = await native("read", project, software.run.execution_id);
    assert.equal(
      oldRun.domain_submission.entities.test_configuration,
      software.proof_id,
    );
    assert.deepEqual(
      await native("read-entity", project, software.proof_id),
      oldProof,
    );
    const manuscript = upgraded.domains.find(({ id }) => id === "manuscript");
    assert(manuscript, "Upgrading software must preserve the active manuscript domain");
    const manuscriptRun = await rpc(page, "query.domain.workflow", {
      domain_id: manuscript.id,
      epoch: manuscript.epoch,
      project_id: result.project_id,
      execution_id: result.execution_id,
    });
    assert.equal(manuscriptRun.record.data.status, "completed");
  }
  assert.equal(host.pid, pid);
  assert.equal(host.exitCode, null);
  assert.deepEqual(pageErrors, []);
  console.log(
    JSON.stringify({
      pid,
      head,
      image: ready.result.artifact.image_id,
      execution: result,
      manual,
      software,
      feature,
      configurationSources: active.sources.length,
      automationSources: automation.size,
      unloaded: true,
    }),
  );
} catch (error) {
  console.error(hostLog, pageErrors);
  for (const tab of [page, second].filter(Boolean)) {
    console.error(
      tab.url(),
      (await tab.locator("body").innerText()).slice(0, 2200),
    );
  }
  throw error;
} finally {
  if (browser) await browser.close();
  if (host?.exitCode === null) {
    const exited = once(host, "exit");
    host.kill("SIGTERM");
    const timer = setTimeout(() => host.kill("SIGKILL"), 6000);
    try {
      await exited;
    } finally {
      clearTimeout(timer);
    }
  }
  await rm(tmp, { recursive: true, force: true });
}
