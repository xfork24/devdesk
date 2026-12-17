// A managed report is compiled through the same typed DSL as other domains.
import { spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import { readFileSync } from "node:fs";
import path from "node:path";
import { Failure, loadSdk } from "./sdk.mjs";
import { unzip } from "./zip.mjs";
import { digest } from "./model-revision.mjs";
import { refreshCatalogDigest } from "./domain-model.mjs";

export function processMaterials(sdk, input, local = false) {
  const v4 =
    ["layout", "extract", "calibrate"].includes(input.operation) ||
    input.plan?.version === 2 ||
    input.calibration !== undefined;
  const script = path.join(
    sdk.root,
    "lib/materials",
    v4 ? "run_v4.py" : "run.py",
  );
  const run = spawnSync(
    process.env.DEVDESK_PYTHON ?? "python3",
    ["-E", "-B", script, ...(local ? ["--local"] : [])],
    {
      encoding: "utf8",
      timeout: 90000,
      maxBuffer: 96 * 1024 * 1024,
      input: JSON.stringify(input),
    },
  );
  if (run.error || run.status !== 0)
    throw new Failure("材料运行端不可用 " + (run.error?.message ?? run.stderr));
  const reply = JSON.parse(run.stdout);
  if (!reply.ok)
    throw new Failure(
      [reply.error.code, reply.error.location, reply.error.message]
        .filter(Boolean)
        .join(" "),
    );
  return reply.result;
}

export function reportModel(plan, mode = "rust", sdk = loadSdk()) {
  const materialTool = [...sdk.tools]
    .filter(([, tool]) => tool.qualified_name === "material.process")
    .sort(([a], [b]) => Number(b.split(":").at(-1)) - Number(a.split(":").at(-1)))[0]?.[0];
  if (!materialTool) throw new Failure("目标 SDK 缺少材料处理能力");
  if (!["rust", "agent_auto"].includes(mode))
    throw new Failure("请选择 rust 或 agent_auto");
  const inputs = { materials: "array", day: "string", revision: "integer" };
  const receipt = {
    output: "object",
    plan_digest: "string",
    ...(plan.version === 2 ? { projection_digest: "string" } : {}),
    row_count: "integer",
    sha256: "string",
    verified: { type: "boolean", enum: [true] },
    day: "string",
    samples: "array",
    sources: "array",
    partial: "boolean",
  };
  const model = {
    schema_version: 1,
    domain: plan.domain,
    entry: { workflow: "generate", mode },
    roles:
      mode === "agent_auto"
        ? { reviewer: "核对成品来源，遇到错误退回责任岗位。" }
        : {},
    bindings: {
      report: materialTool,
    },
    entities: {
      batch: {
        name: "制表批次",
        fields: inputs,
        workflows: { generate: "request" },
        submissions: {
          generate: { entity: "workbook", owner_relation: "batch" },
        },
      },
      workbook: {
        name: "报表成品",
        fields: receipt,
        relations: { batch: { target: "batch", min: 1, max: 1 } },
      },
    },
    deliveries: {
      submission: {
        name: "制表请求",
        fields: inputs,
        acceptance: "核验原材料引用、业务日和修订。",
      },
      result: {
        name: "制表及回读凭证",
        fields: receipt,
        producedBy: "report",
        acceptance:
          plan.version === 2
            ? "各表分别校验、聚合、按组一对一关联。核对工作簿回读及封存摘要。"
            : "两表分别校验、聚合、按组一对一关联。核对工作簿回读及封存摘要。",
      },
    },
    workflows: {
      generate: {
        name: plan.domain.name,
        inputs: { request: "submission" },
        result: "render",
        steps: [
          {
            id: "render",
            name: "校验、汇总、制表并回读",
            operation: "report",
            output: "result",
            arguments: {
              operation: { literal: "render" },
              plan: { literal: plan },
              materials: { input: "request", pointer: "/materials" },
              day: { input: "request", pointer: "/day" },
            },
          },
        ],
      },
    },
  };
  if (plan.compute?.settlement) {
    const steps = model.workflows.generate.steps;
    const render = steps[0];
    model.workers = {
      settle: {
        fields: { spec: "object", groups: "array" },
        output: "settlement",
        select: { spec: "spec", settled: "groups" },
      },
    };
    model.deliveries.groups = {
      name: "待结算分组",
      fields: { raw_groups: "array" },
      producedBy: "report",
      acceptance: "输入明细先分组，交付全部未取整合计与分组键。",
    };
    model.deliveries.settlement = {
      name: "分组结算",
      fields: { spec: "object", settled: "array" },
      acceptance: "按已确认的步长及方向结算，输出每个分组的两侧数值。",
    };
    steps.unshift(
      {
        id: "aggregate",
        name: "核对原表并分别汇总",
        operation: "report",
        output: "groups",
        arguments: {
          ...render.arguments,
          operation: { literal: "preview" },
          plan: { literal: { spec: plan, raw: true } },
        },
      },
      {
        id: "settle",
        name: "按签署规则进行分组结算",
        after: ["aggregate"],
        worker: "settle",
        output: "settlement",
        arguments: {
          spec: { literal: plan },
          groups: { step: "aggregate", pointer: "/raw_groups" },
        },
      },
    );
    render.after = ["settle"];
    render.arguments.plan = { step: "settle" };
  }
  return model;
}

// Keep every previously adopted reference byte-for-byte. Build the historic
// UI descriptors from the typed workflow literals, never from previous JS.
function retainReports(files, archive, plan, proof) {
  if (!archive) return [];
  const raw = readFileSync(archive);
  if (raw.length > 2 * 1024 * 1024) throw new Failure("旧包超过 2 MiB");
  const entries = unzip(raw, 8 * 1024 * 1024);
  const parsed = (name) => JSON.parse(entries[name].toString("utf8"));
  const manifest = parsed("manifest.json");
  for (const [name, expected] of Object.entries(manifest.files)) {
    if (
      !Object.hasOwn(entries, name) ||
      createHash("sha256").update(entries[name]).digest("hex") !== expected
    )
      throw new Failure("旧包内容与声明的摘要不符 " + name);
  }
  const { id, revision } = plan.domain;
  const prior = parsed("configurations/defaults.json");
  const current = files.get("catalog/defaults.json");
  const typeFile = "configurations/entity-types/model.json";
  if (
    manifest.id !== id ||
    manifest.entity_types !== typeFile ||
    prior.orchestration?.mode !== "rust" ||
    current.orchestration?.mode !== "rust" ||
    manifest.runtime ||
    prior.authoring?.generator !== "devdesk-domain/v1"
  ) {
    throw new Failure("须提供同一领域的固定制表包");
  }
  const oldTypes = parsed(typeFile),
    nextTypes = files.get(typeFile);
  if (Object.keys(oldTypes).some((key) => Object.hasOwn(nextTypes, key)))
    throw new Failure("对象修订重复，请增加领域模型修订号");
  const catalog = files.get("catalog/manifest.json");
  const old = parsed("configurations/manifest.json");
  const history = [];
  for (const [type, paths] of Object.entries(old.types)) {
    for (const file of paths) {
      if (
        !["delivery_type", "spec", "standard", "workflow"].includes(type) ||
        !/^[a-z_]+\/[a-z0-9._-]+-v[1-9][0-9]*\.json$/.test(file)
      )
        throw new Failure("不支持自动迁移的历史来源 " + file);
      const source = parsed("configurations/" + file);
      if (
        file !==
          type + "/" + source.identity + "-v" + source.revision + ".json" ||
        !source.identity.startsWith(id + ".") ||
        source.type !== type ||
        source.revision >= revision ||
        Object.keys(source.data).some((key) => key.endsWith("_file")) ||
        files.has("catalog/" + file)
      )
        throw new Failure("历史来源身份或修订错误 " + file);
      catalog.types[type].push(file);
      files.set("catalog/" + file, source);
      if (type !== "workflow") continue;
      const step = source.data.steps?.[0];
      const oldPlan = step?.executor?.arguments?.plan?.value;
      const rev = source.revision;
      if (
        source.identity !== id + ".generate" ||
        source.data.steps.length !== 1 ||
        !/^builtin-tool-material-process:[1-9][0-9]*$/.test(step.executor?.tool_ref ?? "") ||
        oldPlan?.domain?.id !== id ||
        oldPlan.domain.revision !== rev
      )
        throw new Failure("无法核验旧版制表规则");
      history.push({
        selection: {
          standard_ref: id + ".standard:" + rev,
          workflow_ref: id + ".generate:" + rev,
          role_agent_bindings: {},
          orchestration: { mode: "rust" },
        },
        name: oldPlan.domain.name,
        plan_digest: digest(oldPlan),
        labels: oldPlan.sources.map((s) => s.name ?? s.sheet),
        batch: id + ".batch:" + rev,
        workbook: id + ".workbook:" + rev,
        template: oldPlan.output.template_sha256 ?? null,
      });
    }
  }
  if (
    !history.some(
      (v) =>
        v.selection.standard_ref === prior.standard_ref &&
        v.selection.workflow_ref === prior.workflow_ref,
    )
  )
    throw new Failure("旧包未保留当前选择");
  files.set(typeFile, { ...oldTypes, ...nextTypes });
  refreshCatalogDigest(files);
  proof.previous = {
    archive_sha256: createHash("sha256").update(raw).digest("hex"),
    version: manifest.version,
    retained: history.map((v) => ({
      standard_ref: v.selection.standard_ref,
      workflow_ref: v.selection.workflow_ref,
      plan_digest: v.plan_digest,
    })),
  };
  return history;
}

export function reportPage(files, plan, proof, previous) {
  const history = retainReports(files, previous, plan, proof);
  const manifest = files.get("domain.json");
  const contribution = manifest.id + ".reports";
  const entry = "ui/web/reports.mjs";
  const contributions = "ui/contributions.json";
  const { id, name, revision } = plan.domain;
  if (plan.compute?.settlement) {
    // The domain runtime mounts a single module. Leave explicit extension
    // points that cannot silently issue an unimplemented settlement report.
    files.set(
      "runtime/worker.mjs",
      `// Source one: use the complete group sum, never round individual rows.
export function settleLeft(value, rule) {
  throw new Error("请实现左表结算");
}

// The Host verifies each result against the original material and rule.
// Keep decimal strings and group order intact across the sandbox boundary.
export const handlers = {
  ${JSON.stringify(id + ".settle")}({spec, groups}) {
    const {left, right} = spec.compute.settlement;
    return {
      spec,
      settled: groups.map(group => ({
        key: group.key,
        left: settleLeft(group.left, left),
        right: settleRight(group.right, right),
      })),
    };
  },
};

// Source two: use the complete group sum, never round individual rows.
export function settleRight(value, rule) {
  throw new Error("请实现右表结算");
}
`,
    );
  }
  manifest.requires.rpc.push(
    "query.domain.entity",
    "query.domain.entities",
    "query.workspace",
    "query.work_configuration",
    "query.project_configuration",
    "project.configuration.update",
    "workflow.release.feedback",
    "material.received",
    "material.begin",
    "material.describe",
    "material.commit",
    "material.cancel",
  );
  files.set(contributions, [
    {
      id: contribution,
      title: name,
      context: "project",
      kind: "collection",
      projection: true,
      query: "query.workspace",
      fields: [],
    },
  ]);
  manifest.ui = {
    contributions,
    targets: [
      {
        renderer: "web.react",
        sdk: 1,
        isolation: "iframe",
        bindings: [{ contribution, entry, export: "Reports", home: true }],
      },
    ],
  };
  const defaults = files.get("catalog/defaults.json");
  if (defaults.orchestration?.mode === "agent_auto")
    manifest.requires.rpc.push(
      "query.orchestration",
      "orchestration.input",
      "orchestration.resume",
    );
  const config = {
    history,
    selection: {
      standard_ref: defaults.standard_ref,
      workflow_ref: defaults.workflow_ref,
      role_agent_bindings: defaults.role_agent_bindings ?? {},
      orchestration: defaults.orchestration,
      ...(defaults.orchestrator_role_ref
        ? { orchestrator_role_ref: defaults.orchestrator_role_ref }
        : {}),
    },
    name,
    plan_digest: proof.plan_digest,
    labels: plan.sources.map((s) => s.name ?? s.sheet),
    batch: id + ".batch:" + revision,
    workbook: id + ".workbook:" + revision,
    template: plan.output.template_sha256 ?? null,
  };
  const view = readFileSync(
    new URL("./report-ui.mjs", import.meta.url),
    "utf8",
  );
  const marker = /\/\*CONFIG\*\/\s*null/;
  if (!marker.test(view)) throw new Failure("缺少报表页面配置标记");
  files.set(
    entry,
    view.replace(marker, () => JSON.stringify(config)),
  );
  files.set(
    "tests/report.test.mjs",
    [
      'import test from "node:test";',
      'import assert from "node:assert/strict";',
      'import { readFileSync } from "node:fs";',
      'test("generated report bindings", () => {',
      'const read = path => JSON.parse(readFileSync(new URL("../"+path,import.meta.url)));',
      'const defaults = read("catalog/defaults.json");',
      'const types = read("configurations/entity-types/model.json");',
      "const contract = " + JSON.stringify(config) + ";",
      "assert.ok(defaults.standard_ref);",
      "assert.equal(types[contract.batch].workflows[defaults.workflow_ref].outputs.result,contract.workbook);",
      'assert.equal(read("domain.json").ui.targets[0].bindings[0].entry,"ui/web/reports.mjs");',
      "});",
      "",
    ].join("\n"),
  );
}

export function reportReceipt(plan, proof, result, sdk) {
  const sha = (bytes) => createHash("sha256").update(bytes).digest("hex");
  return {
    schema_version: 1,
    domain: plan.domain,
    ...proof,
    archive_sha256: sha(result.archive),
    archive_bytes: result.archive.byteLength,
    signed: !!result.signature,
    ...(sdk.capability_pin ? { capabilities: sdk.capability_pin } : {}),
    requires: result.assembled.manifest.requires,
    runtime_files: Object.fromEntries(
      [
        "run.py",
        "report.py",
        "documents.py",
        "office_documents.py",
        "office.py",
        "ocr_engines.py",
        "recognize.swift",
        "inputs.py",
        "verify.py",
        "trial.py",
        "trial_web.py",
        "trial-web.mjs",
        "plan.schema.json",
        "requirements.txt",
        ...(plan.version === 2
          ? [
              "run_v4.py",
              "layout.py",
              "extract.py",
              "calibration.py",
              "report_v2.py",
              "plan-v2.schema.json",
            ]
          : []),
      ].map((file) => [
        file,
        sha(readFileSync(path.join(sdk.root, "lib/materials", file))),
      ]),
    ),
    defaults: JSON.parse(
      result.assembled.files.get("configurations/defaults.json"),
    ),
    template_sha256: plan.output.template_sha256 ?? null,
    sources: result.assembled.sources.map((s) => s.identity + ":" + s.revision),
  };
}
