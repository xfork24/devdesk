// Append-only publication. Existing projects keep their original workflow,
// bindings and delivery contracts, including the legacy spreadsheet pilot.
export function publishLifecycle(files, defaults) {
  const manifest = files.get("catalog/manifest.json").types;
  const read = (type, source) =>
    structuredClone(files.get("catalog/" + type + "/" + source + ".json"));
  function add(type, source, id, revision, configure) {
    const row = read(type, source);
    row.identity = "domain-onboarding." + id;
    row.revision = revision;
    configure(row);
    const path = type + "/" + id + "-v" + revision + ".json";
    files.set("catalog/" + path, row);
    manifest[type].push(path);
    return row.identity + ":" + revision;
  }
  const string = { type: "string", minLength: 1 };
  const object = { type: "object" };
  const record = (properties) => ({
    type: "object",
    properties,
    required: Object.keys(properties),
    additionalProperties: false,
  });
  const list = (items) => ({ type: "array", minItems: 1, items });
  const check = record({
    summary: string,
    passed: { type: "boolean", enum: [true] },
    checks: list(string),
  });
  const entry = record({
    standard_ref: string,
    workflow_ref: string,
    input_type: string,
    output_type: string,
  });
  const example = record({
    kind: {
      type: "string",
      enum: ["positive", "negative", "holdout", "regression"],
    },
    input: object,
    expected: object,
    reason: { type: "string" },
  });
  example.properties.entry = record({
    ...entry.properties,
    result_fields: list(string),
  });
  const verification = record({
    input_type: string,
    output_type: string,
    workflow_ref: string,
    cases: list(example),
    result_fields: list(string),
  });
  verification.properties.trial_entry = entry;
  function delivery(id, from, name, body, edit) {
    const spec = add("spec", "spec.implementation-v1", "spec." + id, 1, (s) => {
      s.name = name;
      s.data.body = body;
      s.data.checks = [{ key: "acceptance", name, instructions: body }];
    });
    return add("delivery_type", from, id, 1, (s) => {
      s.name = name;
      s.spec_refs = [spec];
      edit(s.data);
    });
  }
  const input = delivery(
    "onboarding_input",
    "expansion_input-v1",
    "领域接入申请",
    "按原话保存目标和材料。仅扩展提供原包基线与新业务标识。",
    (d) => {
      d.content_schema.required = ["title", "request", "materials"];
    },
  );
  const contract =
    "verification 指定 input_type、output_type、workflow_ref 精确修订与 result_fields 结果字段名。cases 每项含 kind、input、expected，至少 positive 正例、negative 应拒绝的无效输入（expected 为空对象，reason 填预期拒绝原因关键字，其他样例 reason 为空字符串）、holdout 独立留样，扩展再验 regression 旧业务。原业务入口不同时为 regression 提供 entry，含 standard_ref、workflow_ref、input_type、output_type 和 result_fields。自动调度业务须另附 trial_entry，列出同包可离线执行的固定试装入口及其 standard_ref、workflow_ref、input_type、output_type。试装仅验证该入口，不代替正式业务核验。使用合成数据，留样不得发给研发。文件输入可用 {$file:{name,sha256,content_base64}}，文件预期用 {$sha256:摘要}。";
  const outputs = {};
  for (const key of ["outline", "definition"]) {
    const name =
      key === "outline" ? "业务设计与验收约定" : "完整领域定义与验收约定";
    outputs[key] = delivery(
      "onboarding_" + key,
      key + "-v3",
      name,
      read("spec", "spec.definition-v2").data.body + "\n" + contract,
      (d) => {
        const schema = d.content_schema;
        schema.required = schema.required
          .filter((x) => x !== "extension")
          .concat("verification");
        schema.properties.verification = verification;
      },
    );
  }
  const engineer =
    "先核对完整 H1。本次增量仅处理 added、changed。平台缺口单列 Feature 草案（条目、接口、依赖、验收与恢复条件），交主管等待平台复验。已有能力可声明时 route 为 direct，delegation_id 为空，model 给出完整公开 SDK compile-model 声明。需要领域代码或已有工程时 route 为 delegated，通过 workflow.delegation.inspect 查研发授权。缺失时请项目负责人在领域包定义中授权，暂停等待。只向授权项目提交一次 sdk.domain-package.v1，request_key 使用 blueprint.domain，材料数组为空，仅使用授权范围内的说明及公开合成样例。不得外发原件、独立留样、本地路径或签署凭证。记录真实 delegation_id 及 evidence。";
  const tester =
    "从已签需求独立核对实际试装结果、反例、留样和旧业务回归，逐项给出差异和证据。验收须逐字复制 build_id 和原候选 archive.sha256 和 sample.sha256。任何必验项缺失都退回处理。首单复核必须先查平台核验回执。";
  const coordinator =
    "对当前冻结的四个阶段使用阶段标识规划和派发，逐项核实操作回执。分析师统一补问，先设计再独立复核。定义变化先停止旧委托，返工设计与复核后重新 H1，原请求键递增修订。H1 后在原事项继续，委托前检查研发授权。缺授权或平台依赖时向项目负责人发出待办。工程师委托，主管查验原票、请求修订、合入提交、独立测试、受管 ZIP 及摘要后按 report_digest 用 workflow.delegation.adopt 签收。不要再开研发根。直接装配无需委托。试装失败退回实现，换候选重做 H2、H3。H1 需求、H2 验收、H3 上线须分别由人确认，不得代签。发布登记后以服务回执为准，等待实际激活和业务方首单。handed_over 后将首单回执交独立验收岗，核实后才申请完成。异常先读回真实状态再恢复，不重复下发。";
  for (const [role, body] of Object.entries({
    coordinator,
    engineer,
    tester,
    operations:
      "按 H2 对应的试装候选核对目标域、试点项目、兼容性、权限和回退。提交 H3 人审。发布意图、实际激活和首单核验分别记录。",
  })) {
    const manager = role === "coordinator";
    const suffix = manager ? "plan.coordinator" : "role." + role;
    const n = manager ? 2 : 1;
    const skill = add(
      "skill",
      "skill." + role + "-v" + n,
      "skill." + role,
      n + 1,
      (s) => {
        s.data.body = body + "\n若冻结的是旧流程，仅遵循该流程原有合同。";
      },
    );
    const cap = add(
      "capability",
      "cap." + suffix + "-v" + n,
      "cap." + suffix,
      n + 1,
      (s) => {
        s.skills = [skill];
      },
    );
    defaults.role_agent_bindings["domain-onboarding." + suffix + ":1"] = add(
      "agent",
      "agent." + suffix + "-v" + n,
      "agent." + suffix,
      n + 1,
      (s) => {
        s.capability_ref = cap;
      },
    );
  }
  const implementation = delivery(
    "onboarding_implementation",
    "implementation-v1",
    "候选来源与研发凭证",
    engineer,
    (d) => {
      d.content_schema.properties.model = object;
    },
  );
  const audit = delivery(
    "delivery_review",
    "implementation-v1",
    "工程交付独立复核",
    "核对合入提交、独立测试和制品来源。直装核对配方和公开接口。",
    (d) => {
      d.content_schema = check;
    },
  );
  const acceptance = delivery(
    "trial_acceptance",
    "acceptance-v1",
    "隔离试装与独立业务验收",
    tester,
    (d) => {
      d.content_schema.properties.checks = list(string);
      d.content_schema.properties.build_id = string;
      d.content_schema.required.push("build_id");
    },
  );
  const releaseInstructions =
    read("spec", "spec.release_plan-v1").data.body + " 原样复制候选 build_id。";
  const releaseRef = delivery(
    "publication",
    "release_plan-v1",
    "上线目标与回退方案",
    releaseInstructions,
    (d) => {
      d.content_schema.properties.build_id = string;
      d.content_schema.required.push("build_id");
    },
  );
  const handover = delivery(
    "first_review",
    "implementation-v1",
    "首单交接复核",
    "复制真实发布编号、首单执行编号和结果摘要，核对实际交付。",
    (d) => {
      d.content_schema = record({
        ...check.properties,
        release_id: string,
        execution_id: string,
        sha256: string,
      });
    },
  );
  const steps = read("workflow", "discovery-v2").data.steps;
  const expansion = read("workflow", "expansion-v1").data.steps;
  for (const [i, s] of steps.entries()) {
    const extra = expansion[i].task_instructions.slice(
      s.task_instructions.length,
    );
    s.task_instructions +=
      "\n仅在 brief.baseline 存在时应用下列增量要求。新建时省略 extension。" +
      extra;
    if (s.key !== "interview") s.task_instructions += "\n" + contract;
    if (outputs[s.key]) s.outputs.result.delivery_ref = outputs[s.key];
    if (s.key === "definition") {
      s.tags.push("decision-extension:when-present");
      s.name = "H1 需求确认";
    }
  }
  const ref = (step, pointer = "") => ({
    type: "source",
    source: { step, port: step === "$input" ? "request" : "result", pointer },
  });
  const old = Object.fromEntries(
    read("workflow", "intake-v1").data.steps.map((s) => [s.key, s]),
  );
  function agent(
    origin,
    key,
    name,
    depends,
    inputs,
    delivery,
    task,
    tags = [],
  ) {
    return {
      ...structuredClone(old[origin]),
      key,
      name,
      dependencies: [depends],
      inputs,
      tags,
      task_instructions: task,
      outputs: { result: { delivery_ref: delivery } },
    };
  }
  const definition = ref("definition"),
    candidate = ref("build");
  const implement = agent(
    "implement",
    "implement",
    "取得合格候选",
    "definition",
    { definition },
    implementation,
    engineer +
      "\n以下仅适用于委托路径。" +
      read("workflow", "engineering-v3").data.steps[0].task_instructions.split(
        "\n",
      )[1],
    [
      "decision-source:current-definition",
      "delegation-grant:domain-onboarding.authorization:1",
    ],
  );
  const review = agent(
    "audit",
    "verify_delivery",
    "独立核对实现依据",
    "implement",
    { definition, implementation: ref("implement") },
    audit,
    "按已签定义核对声明模型与实现依据。委托路径核查实际签收证据，由主管提供原委托回报。实现岗和验收岗不得互代。",
    ["delegation-join"],
  );
  const build = old.build;
  build.dependencies = ["verify_delivery"];
  build.executor.tool_ref = "builtin-tool-package-prepare:2";
  build.executor.arguments = {
    definition,
    implementation: ref("implement"),
    review: ref("verify_delivery"),
    title: ref("$input", "/title"),
  };
  const accept = agent(
    "acceptance",
    "acceptance",
    "H2 业务验收",
    "build",
    { definition, candidate },
    acceptance,
    tester,
    old.acceptance.tags.slice(0, 2),
  );
  const release = agent(
    "release",
    "release",
    "H3 上线确认",
    "acceptance",
    { definition, candidate, acceptance: ref("acceptance") },
    releaseRef,
    releaseInstructions,
    old.release.tags.slice(0, 2),
  );
  const first = agent(
    "acceptance",
    "handover",
    "独立核对上线与首单",
    "publish",
    { definition, candidate, publication: ref("publish") },
    handover,
    "收到发布登记只表示正在处理。等待主管提供 handed_over 回执，再核对目标及首单，填入原 release_id、first.root 作为 execution_id 和 first.sha256。",
    ["release-handover:verified"],
  );
  delete first.confirmation;
  const flow = add("workflow", "discovery-v2", "onboarding", 1, (s) => {
    s.name = "领域接入与首单交接";
    const data = s.data;
    data.inputs.request.delivery_ref = input;
    data.outputs.result.step = "handover";
    data.stages = [];
    data.steps = [];
    function phase(key, name, primary, review, operations) {
      const description = {
        define:
          "提交新领域或原包增量申请后启动。用户确认定义，研发授权单独办理。",
        develop: "定义签署后由主管组织直接装配，或由工程师委托软件项目。",
        trial: "工程证据通过后在隔离项目复跑，交业务方验收。",
        promote: "上线确认后激活试点，由独立验收岗复核实际首单。",
      }[key];
      data.stages.push({
        key,
        name,
        description,
        dispatch: { primary, reviews: [review] },
      });
      for (const op of operations) data.steps.push({ ...op, stage: key });
    }
    phase("define", "理解业务与确认定义", "outline", "review", steps);
    phase("develop", "实现与工程交付", "implement", "verify_delivery", [
      implement,
      review,
    ]);
    phase("trial", "隔离试装与业务验收", "build", "acceptance", [
      build,
      accept,
    ]);
    phase("promote", "上线与首单核验", "release", "handover", [
      release,
      old.publish,
      first,
    ]);
  });
  const types = files.get("configurations/entity-types/model.json");
  const owner = structuredClone(types["domain-onboarding.expansion:1"]);
  owner.name = "领域接入事项";
  owner.schema.required = ["title", "request", "materials"];
  owner.workflows = { [flow]: { input: "request", outputs: {} } };
  types[flow] = owner;
  types["domain-onboarding.authorization:1"] = {
    name: "独立研发授权",
    schema: record({
      root: string,
      confirmation: string,
      destination: string,
      environment: string,
      scope: { type: "string", enum: ["synthetic_only"] },
      kind: { type: "string", enum: ["workflow.delegation.authorization"] },
    }),
    relations: {},
    workflows: {},
  };
  defaults.workflow_ref = flow;
  defaults.standard_ref = add("standard", "standard-v6", "standard", 7, (s) => {
    s.name = "领域接入与交接";
    s.default_workflow_ref = flow;
    s.root_workflow_refs = [flow];
  });
}
