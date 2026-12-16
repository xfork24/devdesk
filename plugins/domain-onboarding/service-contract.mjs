// This publication is additive. Applications that chose the original standard,
// and v1 intake requests frozen on that project, keep their original contract.
const text = { type: "string", minLength: 1 };
const id = { ...text, pattern: "^[a-z][a-z0-9.-]{0,127}$" };
const integer = { type: "integer", minimum: 1 };
const digest = { ...text, pattern: "^[a-f0-9]{64}$" };
const array = (items) => ({ type: "array", minItems: 1, items });
const record = (properties, required = Object.keys(properties)) => ({
  type: "object",
  properties,
  required,
  additionalProperties: false,
});
const workflow = (target, binding, properties = {}) => ({
  target,
  kind: target.startsWith("query.") ? "query" : "command",
  effect: "workflow",
  fixed: { binding, ...properties },
});
const names = [
  "feasibility",
  "solution-design",
  "prototype",
  "verification",
  "package-delivery",
  "package-change",
  "package-repair",
];
export function lifecycleService(intake) {
  const input = record(
    {
      intent: { enum: ["create", "add", "modify"], type: "string" },
      title: intake.input_schema.properties.title,
      request: intake.input_schema.properties.request,
      frontend: intake.input_schema.properties.frontend,
      delivery_modes: intake.input_schema.properties.delivery_modes,
      previous_request_id: { ...text, maxLength: 128 },
      target: record({ business_id: id, baseline_ref: digest }),
    },
    ["intent", "title", "request", "frontend", "delivery_modes"],
  );
  input.if = { properties: { intent: { const: "create" } } };
  input.then = {
    not: {
      anyOf: [{ required: ["target"] }, { required: ["previous_request_id"] }],
    },
  };
  input.else = { required: ["target"] };
  return {
    id: "domain-onboarding.lifecycle",
    title: "领域接入与交接",
    version: 1,
    handler: "domain-onboarding.lifecycle",
    catalog: true,
    max_files: 24,
    modes: ["interactive"],
    input_schema: input,
    output_schema: record({
      business_id: id,
      package_version: text,
      package_digest: digest,
      services: array(record({ id, version: integer })),
      deployment_ref: text,
      first_use_ref: text,
      evidence_files: array(text),
      instructions: text,
    }),
    dependencies: names.map((name) => ({
      service: "software-development." + name,
      version: 1,
    })),
    operations: {
      receive: {
        ...intake.operations.receive,
        fixed: { type_ref: "domain-onboarding.onboarding:3" },
      },
      launch: {
        ...intake.operations.launch,
        fixed: {
          workflow_ref: "domain-onboarding.onboarding:3",
          standard_ref: "domain-onboarding.standard:9",
        },
      },
      link: intake.operations.link,
      inspectBaseline: intake.operations.inspectBaseline,
      snapshot: workflow("query.workflow_release", "snapshot"),
      tickets: workflow("query.workflow_delegation", "tickets"),
      answerStep: workflow("workflow.step.input", "respond", {
        internal_question_prefix: "@study",
      }),
      returnStep: workflow("workflow.step.rework", "rework", {
        return_inputs: { definition: "draft" },
      }),
      approveDefinition: workflow("workflow.step.confirm", "decide", {
        decision: "definition",
        role: "approver",
        include_resolutions: true,
      }),
      approveAcceptance: workflow("workflow.step.confirm", "decide", {
        decision: "acceptance",
        role: "approver",
      }),
      approveRelease: workflow("workflow.step.confirm", "decide", {
        decision: "release",
        role: "release_approver",
      }),
      authorize: workflow("domain.entity.put", "authorize", {
        decision: "definition",
        role: "developer_authorizer",
        type_ref: "domain-onboarding.authorization:1",
        services: {
          create: "software-development.package-delivery",
          add: "software-development.package-delivery",
          modify: "software-development.package-change",
        },
      }),
    },
  };
}

const ask = `只返回工作流要求的一份 JSON 封套。不得在封套外另写问题、试验、说明、围栏或其他 JSON。只对尚未核实的原件读取一次，成功后沿用该次凭据。先单独用普通 needs_input 请申请人补足指定业务事实，等待回答，不要在同一轮提及技术探索标记。访谈期间对业务歧义只通过 needs_input 请申请人确认。对于具备技术不确定性的问题，只允许在 needs_input 封套的 summary 字符串内填写一行 @study 后接 JSON 字符串（内部双引号要转义）。summary 必须以该标记开头，没有解释和尾注。不要在外层封套之外另写任何文本或结构。等待平台回送同一问题的凭据。结构 {question_id,model_revision,clauses:[受影响条款],question, constraints:[约束],capabilities:[能力],alternatives:[可选解释],examples:[合成编码原文],hypothesis, cases:[{input,expected}],transform,stop_after}。必填前四项。按实际需要填写其余项。仅交已获准公开的合成小样，不发原件、留验答案、仓库、内部材料编号或密钥。约束触发可行性检查，备选解释触发方案比较，假设和正反例触发原型和独立核对。transform 限 identity、trim、sum、group_sum，按键汇总时 input={rows:[{key:文本,value:数值}],key_type:'text'或'number',source_lost:是否已确定原编码丢失}，expected={groups:各键数量}或{status:'needs_input'}。同一试验只能提交一种 key_type，expected 是合规的业务期望，不是错误假设的预测。groups 按输入原文键给出 value 的求和结果，不得按行计数。examples 仅提供标识原文，不给整行。第一轮比较 2 至 8 个解释，同时提供 constraints、capabilities 核对可行性，只试风险解释。反例交由业务方确认；来源丢失时询问补件处置，复验时加入显式 source_lost 的独立样例。每轮只提交当前要验证的假设和案例，stop_after 不小于本轮案例数。下一轮保持同一 question_id、递增 model_revision、改变有影响的依据。不要重复同一实验。已证实的无关条款保留，不必固定调用全部服务。只有证据充分或已有人工处置才能交独立评审。`;
const envelope =
  "结果仅输出一个 JSON 封套，顶层 status、summary、outputs 同级，summary 须非空并描述实际工作。以当前 output_contract 允许的状态和字段为准。completed 交齐 outputs 各端口。调用 spec.lint 时只传 delivery_ref、value，前者取当前步骤的完整交付引用，后者为交付对象，不能传字符串或外层封套。\n" +
  "业务事实或决定缺失才用 needs_input，按规范区分 input_kind。仅当技术故障未解决时请求 needs_manager，必须另有顶层 recovery，含非空 diagnosis 和 attempted_actions（1 至 8 条实际已试操作），summary 给出具体下一步。若协议允许 self_repair，还须在 recovery 中给出未重复的 proposed_action。不得编造尝试、证据或接纳结果。";
const rejectionRule =
  "每条 negative 的 expected 为空对象，reason 填对外错误消息中可逐字匹配的稳定短语或错误码。试装会核对实际错误消息是否包含完整 reason。委托研发时先在 contract.exceptions 逐项写明拒绝条件和对应的公开短语或错误码，reason 必须逐字取自其中。行号等动态值由服务据实补充。不得在错误契约或 reason 中写入内部编号、原件、样例值、留验内容或评审说明。";
const trialRules =
  "先核对 notes.model_revision，当前模型修订必须覆盖已确认的技术复验，不能从 1 重新编号。每个 service 案例用不同 input，input 传真实服务入参原文（如 CSV 字符串，不要写成 {$sha256}）。首单及非反例的 expected 逐项包含 result_fields 且仅做精确值机检：动态文件编号不得在 expected 中写自然语言描述或固定值；已知文件摘要用 {$sha256:已核实的内容摘要}；尚无预知文件摘要时，result_fields 与 expected 只写确定性结构字段（动态文件字段留在 output_schema 必填项中），省略 first.file_sha256，并在 cases 中放一条与 first.input 完全同输入、无上传附件的公开 positive 用例，由试装下载后自动采集并在 H2、H3 核对 first_files 真实摘要。不得编造摘要。只签无待决问题的版本。";
const contract = `接入意图为 create、add 或 modify，后两者使用已核实基线。extension.intent 为 extend 或 modify，修改必须说明原规则、变动、受影响场景、数据权限影响、原业务回归、兼容与回退。保留旧条款和反例，列出 model_revision、changes 以及逐个问题的依据和处置。contract 描述对外服务身份、真实基线提交、L3 形态、模式、输入输出、权限、交互、异常、过程文件、取消和首单。不得含私有仓库、凭据、留验内容或内部身份。delivery_route 为 direct 或 delegated，需要实现处理器必选 delegated。contract.service_schema 明列 input_schema 和 output_schema 及获准文件、材料和权限，不声明默认无权。contract.requires_rpc 列出准确平台 RPC，内置页面至少 query.workspace，没有则为空数组。contract.facts 只列可公开的已核实事实，每项 question、answer、reference 均为文本。verification.kind=service，列出 service、version、business_id、pilot 的 source、subject、ttl_seconds、first 的 input 和 expected、result_fields、cases，含 positive、negative、holdout，增设和修改还要 regression（可指定 entry 的 service、version、result_fields）。试验不替代受管试装、H2 或 H3。只有已签的定义可用于委托。`;
const engineering = [
  "当前步骤 implement 负责已签 H1 的实施。返工先按原输出引用读取上一版和评审依据，核对本次退回原因、缺陷与复测要求，保留已通过的工作，不得修订或重签 H1。交付 route 必须等于 inputs.definition.delivery_route。只有已签 direct 且为受管工具可构建的声明才直接装配，delegation_id 为空串。已签 delegated 必须走以下正式委托。",
  "先用 query.workflow_delegation({}) 查询原根 authorization 和 latest_by_key。核对 root、confirmation、destination、environment 和 scope，确认对应本次 H1。缺授权、范围不符、结果不明时交主管核对，不可猜测、代签或重新发起。",
  "request_key 必须取 inputs.definition.blueprint.domain 字段的实际领域 ID，不能传字面量 blueprint.domain。已有有效票时用 latest_by_key 的 id 调 query.workflow_delegation({delegation_id}) 核实原票和回报，不得重发。首次请求 revision=1，与模型或蓝图版本无关。变更重签或修复须核实上一票状态，保留键并按上一请求版本加一。不可用查询返回的账本修订替代请求版本。",
  "需新票时由本工程步骤调用 workflow.delegation.offer。顶层传 destination（授权目标）、entry（sdk.domain-package.v2）、request_key、revision、data。data.request_revision 与顶层 revision 同值。新建或增设的 data.service 为 software-development.package-delivery，修改用 software-development.package-change。原签署范围内修复用 software-development.package-repair，并附 data.repair_of 对象，含原 delegation_id、report_digest 和具体 defect。",
  "重试前读取 runtime_context.retry_instruction、repair_history 和最近一次回执，按错误字段纠正。对照 retry_instruction.latest_delegations 和实时 latest_by_key，查最新票及原签收票。委托已受理但封套失败时，只补本步骤交付并复用有效票。若中间修复票已取消，须逐票查明 service_stop=true、delivery 为 planning_cancelled 或 not_started 且无交付，核对 repair_of 指向的最近有效签收票与原 H1。确认仍在授权范围才可递增请求修订，引用原签收票及摘要，不能引用未交付的取消票。证据不足交主管，不得盲目重发。",
  "data 还须填 title、initial_requirement、objectives、scope、constraints、decisions、model_ref、examples、acceptance、deliverables 非空文本及 materials=[]。scope 与 constraints 中明确列出可复用的 L0/L1 平台能力（如模型/工作流/会话/Delivery/Spec/权限/服务注册、文档解析等 L1 扩展与 SDK 契约）以及 blueprint 中已复用的条目，将待开发范围限定在 blueprint.domain 领域增量，提示研发方优先复用平台能力而非在 L2 重复实现。data.implementation_context 含 package_path（取 extension.package_path，新建默认 .）和简短 instructions（不超过 500 字，为系统注入已签契约和平台能力清单预留空间）。禁止传 origin、repository_ref、target_branch 或自写 contract。只交获准说明及合成样例，不交原件、内部身份、留验输入或答案。",
  "受托方按系统附加的 contract.exceptions 为每种拒绝条件逐字返回约定短语或错误码，结合真实输入标出错误位置。禁止转交整份 verification、内部核验依据或留验材料。",
  "offer 成功后核实实际 delegation_id 和修订，交付 route=delegated、原票 delegation_id 及非空 evidence，写清待核事项。服务自动关联该票。禁止轮询、代替受托方开发或把发出委托当作完成研发。回报由主管核对并按原票签收。",
].join("\n");

function enforceCompletion(step, source, fields) {
  const rules = fields.map(([from, to = from]) => ({
    op: "same",
    left: { step: source, port: "result", pointer: "/" + from },
    right: { step: step.key, port: "result", pointer: "/" + to },
  }));
  if (step.completion) rules.unshift(step.completion);
  step.completion = rules.length === 1 ? rules[0] : { op: "all", rules };
}

export function publishServiceFlow(files, defaults) {
  const catalog = files.get("catalog/manifest.json").types;
  function append(type, key, from, revision, update) {
    const path = type + "/" + key + "-v" + revision + ".json";
    const row = structuredClone(
      files.get("catalog/" + type + "/" + key + "-v" + from + ".json"),
    );
    row.revision = revision;
    update(row);
    files.set("catalog/" + path, row);
    catalog[type].push(path);
    return row.identity + ":" + revision;
  }
  const coordinator = append("skill", "skill.coordinator", 3, 4, (row) => {
    row.data.body +=
      "\n" +
      [
        "以 Host 事件驱动当前根。每次投递只处理新增事实和当前能做的工作。没有新依据，不重复读取相同数据，不用 shell、计时或循环轮询。",
        "派发后或等待业务方、受托方答复时，对本次 delivery_id 调用一次 workflow.controller.wait，省略 waiting_for 或只传本根真实执行记录编号，不填步骤名。",
        "收到 waiting 或 pending_events 即记录摘要并结束本轮，让 Host 负责下次通知。pending_events 表示已有新事件，不能在同一轮反复 wait。pending_dispatch 时仅处理明确列出的可执行项。",
        "仅在当前计划实际声明 review 及 definition_review 策略且原 review 产物触发 review_rework 时，按本次拒绝报告预演。target 仅 producer_step，指向需修订的原 outline 输出，缺少业务依据则指向原 interview 输出并由分析师询问。使用原 review_execution_id、report_output_id、producer_output_id，经 workflow.rework.preview 核对后，以同一 rework、preview_hash 提交 workflow.step.rework。修订后必须重新独立复核。无剩余额度即交人处置，不自动跳过。",
        "按共用 technical_recovery 和 review_and_input_recovery 处理最深故障。needs_manager 不是已提交的报告。用 workflow.inspect 核对原执行、错误码、影响、修复历史与剩余额度。先核实已生效或结果不明的委托、构建和发布回执。技术修复保留业务输出，禁止以返工重置额度。",
        "以当前 recovery.status、operation 和 continue_operation 为准。有证据且允许 workflow.step.input 才向原执行补交。仅允许 workflow.step.retry 时给出针对上次失败的不同动作及验证方法，检查 dispatch_required 并按新执行派发。若仅封套无效，说明具体字段或解析位置，要求保留原工作并补全 summary，不重发委托。无新措施、额度耗尽或授权不足时按平台指引报告已试动作和阻塞原因，停止自动重试。",
        "接入服务型定义使用 sdk.domain-package.v2 与原委托签收流程。业务、研发授权、验收、上线均交给原专责人。只传达正式决定，未获批不得替人确认。",
        "核对已签 delivery_route 与 implement.route。delegated 必须见到同一请求键、当前请求修订及目标的真实原票。回报后核实 report 的合入、独立测试与受管构建依据，通过 workflow.delegation.adopt 传 delegation_id、expected_revision（原票当前账本修订）及 report_digest 签收。证据不足先请求受托方补证。",
        "委托路径先签收本次回报，再派发 verify_delivery。implement 记录发单时的状态，不能据此判断当前签收状态。复核岗请求 needs_manager 时核实同一根和同一修订，按上述恢复规则补充已核实的 report_digest、合入提交、独立测试和受管制品凭证。补交动作不超过 2048 字符，优先提供原票引用。不得因旧快照重复发单或替复核岗作结论。",
        "H2 退回先区分报告问题、交付缺陷和需求变更。已核实的交付缺陷若在原 H1 内，按正式返工流程预演退回 implement，保留 H1 和授权，写明可公开复现样例与不符合项。工程岗按原键递增修订，引用原票和回报摘要申请 package-repair。新候选重新独立核验、试装和签署，不得沿用旧候选的批准。变更需求须另行确认，不能假借修复。",
        "发布登记后看 workflow.inspect 的 service_status。试点首单及目录发现期间登记等待。只有同一 release_id 的状态为 handed_over 才派发 handover，向复核岗提供该回执的 first.root 和 first.sha256。已回退时告知申请人并等待处置，不得重复派发交接或复用旧签署。",
      ].join("\n");
  });
  const cap = append("capability", "cap.plan.coordinator", 3, 4, (row) => {
    row.skills = [coordinator];
  });
  defaults.role_agent_bindings["domain-onboarding.plan.coordinator:1"] = append(
    "agent",
    "agent.plan.coordinator",
    3,
    4,
    (row) => {
      row.capability_ref = cap;
    },
  );
  // Keep prior bindings immutable. Reviewers may inspect the current root's
  // ledger independently, without authority to offer or adopt work.
  const reviewCapability = append(
    "capability",
    "cap.role.reviewer",
    2,
    3,
    (row) => {
      row.tools.push("builtin-tool-workflow-delegation-inspect:1");
    },
  );
  defaults.role_agent_bindings["domain-onboarding.role.reviewer:1"] = append(
    "agent",
    "agent.role.reviewer",
    2,
    3,
    (row) => {
      row.capability_ref = reviewCapability;
    },
  );
  const shape = record({
    business_id: id,
    service: id,
    version: integer,
    baseline_commit: { ...text, pattern: "^[a-f0-9]{40}$" },
    frontend: {
      type: "string",
      enum: ["external", "internal", "workbench", "headless"],
    },
    delivery_modes: array({ type: "string", enum: ["none", "interactive"] }),
    inputs: text,
    outputs: text,
    permissions: text,
    interactions: text,
    exceptions: text,
    files: text,
    cancellation: text,
    first_use: text,
  });
  shape.properties.service_schema = record(
    {
      input_schema: { type: "object" },
      output_schema: { type: "object" },
      min_files: { type: "integer", minimum: 0 },
      max_files: { type: "integer", minimum: 0 },
      materials: { type: "array", items: text },
      operations: { type: "object" },
      dependencies: { type: "array", items: { type: "object" } },
      resources: { type: "object" },
    },
    ["input_schema", "output_schema"],
  );
  shape.properties.requires_rpc = { type: "array", items: text };
  shape.properties.facts = {
    type: "array",
    items: record({ question: text, answer: text, reference: text }),
  };
  const example = record(
    {
      kind: {
        type: "string",
        enum: ["positive", "negative", "holdout", "regression"],
      },
      input: { type: "object" },
      expected: { type: "object" },
      reason: { type: "string" },
      entry: record({
        service: id,
        version: integer,
        result_fields: array(text),
      }),
    },
    ["kind", "input", "expected"],
  );
  const verification = record({
    kind: { type: "string", enum: ["service"] },
    business_id: id,
    service: id,
    version: integer,
    pilot: record({
      source: text,
      subject: text,
      ttl_seconds: { ...integer, maximum: 86400 },
    }),
    first: record({ input: { type: "object" }, expected: { type: "object" } }),
    result_fields: array(text),
    cases: array(example),
  });
  example.properties.files = array(
    record({ name: text, content_base64: text, sha256: digest }),
  );
  verification.properties.first.properties.file_sha256 = array(digest);
  verification.properties.pilot.properties.organization = text;
  verification.properties.pilot.properties.ttl_seconds.minimum = 60;
  verification.properties.rollback_on_failure = { type: "boolean" };
  const additions = {
    intent: { type: "string", enum: ["create", "add", "modify"] },
    frontend: shape.properties.frontend,
    delivery_modes: shape.properties.delivery_modes,
  };
  const reviseInput = (schema) => {
    Object.assign(schema.properties, additions);
    schema.required.push(...Object.keys(additions));
  };
  const refs = {};
  const discovery = files.get("catalog/workflow/discovery-v2.json").data.steps;
  const expansion = files.get("catalog/workflow/expansion-v1.json").data.steps;
  const inherited = (key) => {
    const original = discovery.find(
      (step) => step.key === key,
    ).task_instructions;
    const additional = expansion.find(
      (step) => step.key === key,
    ).task_instructions;
    if (!additional.startsWith(original))
      throw new Error("无法核对增量业务步骤 " + key);
    return (
      original +
      "\n仅在 brief.baseline 存在时补充如下增量要求。新建省略 extension。无工作流的服务 workflows=[]。" +
      additional.slice(original.length)
    );
  };
  const notesSpec = append("spec", "spec.interview_notes", 1, 2, (s) => {
    s.data.body += "\n" + ask;
    s.data.checks[0].instructions = s.data.body;
  });
  const notes = append("delivery_type", "interview_notes", 1, 2, (s) => {
    s.spec_refs = [notesSpec];
    s.data.content_schema.properties.model_revision = integer;
    s.data.content_schema.required.push("model_revision");
  });
  for (const name of ["input", "outline", "definition", "implementation"]) {
    const key = "onboarding_" + name;
    const instructions =
      name === "implementation"
        ? engineering
        : name === "input"
          ? ask
          : contract + "\n" + rejectionRule;
    const spec = append("spec", "spec." + key, 1, 2, (row) => {
      row.data.body = instructions;
      row.data.checks[0].instructions = instructions;
    });
    refs[name] = append("delivery_type", key, 1, 2, (row) => {
      row.spec_refs = [spec];
      const schema = row.data.content_schema;
      if (name === "input") reviseInput(schema);
      else if (name !== "implementation") {
        const { extension } = schema.properties;
        extension.properties.intent = {
          type: "string",
          enum: ["extend", "modify"],
        };
        extension.required.push("intent");
        delete extension.properties.workflows.minItems;
        delete extension.properties.added.minItems;
        Object.assign(schema.properties, {
          contract: shape,
          verification,
          delivery_route: { type: "string", enum: ["direct", "delegated"] },
          model_revision: integer,
          changes: { type: "array", items: text },
        });
        schema.required.push(
          "delivery_route",
          "model_revision",
          "contract",
          "changes",
        );
        // A delegated package needs a concrete domain implementation in
        // the reviewed blueprint. Verify this before the first signature.
        schema.if = { properties: { delivery_route: { const: "delegated" } } };
        schema.then = {
          properties: {
            blueprint: {
              properties: {
                items: {
                  contains: {
                    required: ["method"],
                    properties: { method: { const: "domain" } },
                  },
                },
              },
            },
          },
        };
      }
    });
  }
  const flow = append("workflow", "onboarding", 1, 2, (row) => {
    row.name = "领域服务接入与首单交接";
    row.data.inputs.request.delivery_ref = refs.input;
    // The current immutable review is the authority for both acceptance
    // and repair. Anything in "missing" needs an upstream correction.
    row.data.rework_policies = {
      definition_review: {
        entry_step: "interview",
        allowed_targets: ["producer_step"],
        max_reworks: 5,
      },
    };
    row.data.review_policies = {
      review: {
        review_step: "review",
        rejected_when: {
          op: "exists",
          source: { step: "review", port: "result", pointer: "/missing/0" },
        },
        rework_policy: "definition_review",
        allow_human_approval: false,
      },
    };
    for (const step of row.data.steps) {
      if (step.executor?.type === "agent")
        step.task_instructions += "\n" + envelope;
      if (step.key === "interview") {
        step.outputs.result.delivery_ref = notes;
        step.task_instructions +=
          "\n" +
          ask +
          "\n在访谈交付记录 model_revision 为当前各项技术结论的最大模型修订，未实验从 1 开始。sources 保留问题编号、修订和已核实的依据。";
      }
      if (["outline", "review", "definition"].includes(step.key))
        step.task_instructions = [
          inherited(step.key),
          envelope,
          contract,
          rejectionRule,
          trialRules,
          "仅用 D01–D12 这十二组，每组至少一个完整 id（如 D01.scope），增加条目在原组内换后缀。无团队的轻量服务可用 light。method 为 open 的条目不得送签。na 项说明理由，links 和 refs 为空数组，其他条目不能引用它。",
          "需要研发实现的处理器或服务规则必须在 blueprint.items 标明实际待开发项，method 为 domain，delivery_route 为 delegated。仅配置工作流才用 workflow。增设或修改时至少一项真实 domain 工作必须在 extension.added 或 extension.changed 的编号清单中。不得虚构工作以满足校验。",
          "service_schema.materials 是运行时材料操作授权，不能写入样例文件名或输入材料。服务未获准的权限省略。验收时按已确认的公开样例逐字核对，holdout 另设独立输入。",
          "复核发现不合格应明确退回原草稿重新设计。签署稿中 verification、extension、contract、model_revision、changes、delivery_route 必须与通过独立复核的 draft 原样一致。",
        ].join("\n");
      if (step.key === "review") {
        step.completion = {
          op: "equals",
          source: { step: "review", port: "result", pointer: "/missing" },
          value: [],
        };
        step.task_instructions +=
          "\n独立复算首单、正例和留验的预期值，按对应服务的输出契约核对字段、类型和含义。逐个反查委托研发的 negative.reason 是否可由公开的 contract.exceptions 逐字实现。若含私有内容或无法据此复现，应列入缺口。" +
          "\n独立核对已完成时用 completed 交付复核结果。存在业务缺口也据实列入 outputs.result.missing，写明影响和退回理由，由主管按正式流程安排修订。交付复核结果不代表同意草稿。";
      }
      if (step.key === "definition")
        step.task_instructions +=
          "\n以冻结的 draft 为原文准备 outputs.result，保留其中的 summary。封套顶层 summary 仅描述本轮工作。另在 result 内逐项交付 coverage、resolutions、complete 和 open。resolutions 逐条沿用 findings.missing 的原 id 和 topic，无缺项时交空数组。resolution 写对签署人可见的业务处置，不含内部引用、路径、敏感信息或留验答案，内部依据放在 evidence。若确需改变原约定，交回主管安排修订和独立复核，禁止在签署稿直接改写 blueprint、contract、verification 或试装样例。";
      if (["outline", "definition"].includes(step.key))
        step.outputs.result.delivery_ref = refs[step.key];
      if (step.key === "definition") {
        step.task_instructions +=
          "\n顶层 summary 和 outputs.result.summary 均必填。resolutions 只逐项对应本轮 findings.missing，沿用原 id 与 topic。签署摘要中记录澄清及真实来源，不可在已复核的冻结字段中追加签署说明。";
        enforceCompletion(step, "outline", [
          ["blueprint"],
          ["contract"],
          ["model_revision"],
          ["changes"],
          ["delivery_route"],
          ["verification"],
        ]);
      }
      if (step.key === "implement") {
        step.task_instructions = engineering + "\n" + envelope;
        step.outputs.result.delivery_ref = refs.implementation;
        enforceCompletion(step, "definition", [["delivery_route", "route"]]);
      }
      if (step.key === "verify_delivery")
        step.task_instructions = [
          "独立核对已签定义。direct 路径只核对配方和公开接口，不查委托。",
          "delegated 路径的 inputs.implementation 是发单时的快照，offered 不能说明当前仍未交付。每次复核都要用 query.workflow_delegation({}) 查本根 latest_by_key，核对 inputs.definition.blueprint.domain 对应的最新票与 inputs.implementation.delegation_id 一致，再用 query.workflow_delegation({delegation_id}) 读取该票真实回报。",
          "核对 request_key、request_revision、status=accepted、report_digest、report.status=completed。检查 report.package 的合入提交、源和候选回归、受管制品与签名，结合独立测试依据复核。修复须查 repair_of 对应的原签收证据，原包通过不能证明本次修复通过。逐项在 checks 中记录真实证据。",
          "缺工具、票据不符或证据不足时，向主管报告具体缺项和已查凭证，请求补充原票依据。不得猜测、代签、重发委托或仅因发单时的状态退回实现。",
          envelope,
        ].join("\n");
      if (["verify_delivery", "acceptance", "handover"].includes(step.key))
        step.task_instructions +=
          "\n完成时分别填写顶层 summary（执行摘要）和 outputs.result.summary（独立核验结论）。outputs 仅含 result，不能放 outputs.summary。outputs.result.checks 逐项写简短的证据字符串，其他必填字段遵循当前冻结契约。";
      if (step.key === "acceptance")
        step.task_instructions +=
          "\n退回补测须核实具体反例。原案例通过不能证明新反例通过。若确认实现违反已签口径或没有可核验的复测凭据，按契约向主管报告实际证据与待修复项，不提交通过报告。";
    }
  });
  const owners = files.get("configurations/entity-types/model.json");
  const owner = structuredClone(owners["domain-onboarding.onboarding:1"]);
  reviseInput(owner.schema);
  owner.workflows = { [flow]: { input: "request", outputs: {} } };
  owners[flow] = owner;
  append("standard", "standard", 7, 8, (s) => {
    s.default_workflow_ref = flow;
    s.root_workflow_refs = [flow];
    s.name = "领域服务接入与交接";
  });
  const blueprintRules = [
    "仅用 D01–D12 这十二组，每组至少一个完整 id（如 D01.scope），增加条目在原组内换后缀。无多岗位团队的轻量处理器服务使用 mode=light；使用 mode=team 时须满足入边绑定（每个 D05 条目在 links 引用 D04，D08 在 links 引用全部 D05 及 D09，D10/D11/D12 引用 D08）。method 为 open 的条目不得送签。na 项说明理由，links 和 refs 为空数组，其他条目不能引用它。",
    "需要研发实现的处理器或服务规则必须在 blueprint.items 标明实际待开发项，method 为 domain，delivery_route 为 delegated。优先复用 L0/L1 平台与目录能力（reference、configuration、skill、workflow），仅配置工作流用 workflow。增设或修改时至少一项真实 domain 工作必须在 extension.added 或 extension.changed 的编号清单中。不得虚构工作以满足校验。",
    "设计与定义中的顶层 workflows 至少填写一条业务流程说明，描述如何发起、处理、交付或退回。即使直接调用服务也有业务流程。仅在增设或修改时，extension.workflows 列新业务可启动的工作流修订，无此类修订的服务填写 extension.workflows=[]，无需虚构工作流。",
    "service_schema.materials 是运行时材料操作授权，min_files/max_files 是客户端上传输入附件的数量限制；无上传输入附件与无额外权限的纯文本入参服务，service_schema 仅保留 input_schema 与 output_schema，省略 materials、min_files 与 max_files。验收时按已确认的公开样例逐字核对，holdout 另设独立输入。",
    "复核发现不合格应明确退回原草稿重新设计。签署稿中 verification、extension、contract、model_revision、changes、delivery_route 必须与通过独立复核的 draft 原样一致。",
  ].join("\n");
  const verifyDeliveryRules = [
    "独立核对已签定义。direct 路径只核对配方和公开接口，不查委托。",
    "delegated 路径先读 runtime_context.delegation_receipts；inputs.implementation 是发单时的快照，offered 不能说明当前仍未交付。每次复核都要用 query.workflow_delegation({}) 查本根 latest_by_key，核对 inputs.definition.blueprint.domain 对应的最新票与 inputs.implementation.delegation_id 一致，再用 query.workflow_delegation({delegation_id}) 读取该票真实回报。",
    "核对 request_key、request_revision、status=accepted、report_digest、report.status=completed。检查 report.package 的合入提交、源和候选回归、受管制品与签名，结合独立测试依据复核。修复须查 repair_of 对应的原签收证据，原包通过不能证明本次修复通过。逐项在 checks 中记录真实证据。",
    "缺工具、票据不符或证据不足时，向主管报告具体缺项和已查凭证，请求补充原票依据。不得猜测、代签、重发委托或仅因发单时的状态退回实现。",
    "完成时分别填写顶层 summary（执行摘要）和 outputs.result.summary（独立核验结论）。outputs 仅含 result，不能放 outputs.summary。outputs.result.checks 逐项写简短的证据字符串，其他必填字段遵循当前冻结契约。",
  ].join("\n");
  const roleSkillAdditions = {
    analyst: [
      envelope,
      ask,
      '每次 needs_input 都要填写顶层 input_kind。请人提供事实用 human_fact，在 summary 逐项问出问题。须先验证备选方案再请业务方取舍时，按访谈规范提交 {"status":"needs_input","input_kind":"business_decision","outputs":{},"summary":"@study <技术问题 JSON 字符串>"}，将占位部分换成实际内容并转义。等待服务返回结果，未收到独立回报前不得把推算称为已完成技术验证。',
      contract,
      rejectionRule,
      trialRules,
      blueprintRules,
      "签署定义以冻结 draft 为原文保留 summary 及已复核字段，在 result 内交付 coverage、resolutions、complete 和 open；resolutions 逐条沿用 findings.missing 的原 id 和 topic，不含内部引用、路径、敏感信息或留验答案。",
    ].join("\n"),
    architect: [
      envelope,
      contract,
      rejectionRule,
      trialRules,
      blueprintRules,
    ].join("\n"),
    reviewer: [
      envelope,
      contract,
      rejectionRule,
      trialRules,
      blueprintRules,
      "设计复核须独立复算首单、正例和留验预期值，反查委托研发的 negative.reason 是否可由公开 contract.exceptions 逐字实现；独立核对完成用 completed 交付复核结果，存在缺口据实写入 outputs.result.missing。",
      verifyDeliveryRules,
    ].join("\n"),
    engineer: [
      envelope,
      engineering.replace(
        "并附 data.repair_of 对象，含原 delegation_id、report_digest 和具体 defect。",
        "只需填写 data.defect 说明具体缺陷、已签条款和复测要求，Host 自动核对并填入 data.repair_of 的 delegation_id、report_digest 和 defect。",
      ),
    ].join("\n"),
    tester: [
      envelope,
      "完成时分别填写顶层 summary（执行摘要）和 outputs.result.summary（独立核验结论）。outputs 仅含 result，不能放 outputs.summary。outputs.result.checks 逐项写简短的证据字符串，其他必填字段遵循当前冻结契约。",
      "试装退回补测须核实具体反例与 candidate.trial.retests 逐项实际结果、原条款和本次修复，缺一不得通过。若确认实现违反已签口径或缺少可核验复测凭据，向主管报告实际证据与待修复项，不提交通过报告。",
      "首单交接复核必须核对 runtime_context.service_status 与 publication.release_id 相符、状态为 handed_over 且 first 含首单标识、摘要与核验时间。publication 的 approved 不能替代首单凭据。",
    ].join("\n"),
    operations: [
      envelope,
      "H3 上线方案核对已通过 H2 的试装候选、目标领域、试点身份与权限、影响范围及回退策略，提交人工确认；发布意图、实际激活与首单核验分别留证。",
    ].join("\n"),
  };
  for (const [role, extra] of Object.entries(roleSkillAdditions)) {
    const skill = files.get("catalog/skill/skill." + role + "-v2.json");
    if (skill) skill.data.body += "\n" + extra;
  }
  const stepSkillByRole = {
    "domain-onboarding.role.analyst:1": "domain-onboarding.skill.analyst:2",
    "domain-onboarding.role.architect:1": "domain-onboarding.skill.architect:2",
    "domain-onboarding.role.reviewer:1": "domain-onboarding.skill.reviewer:2",
    "domain-onboarding.role.engineer:1": "domain-onboarding.skill.engineer:2",
    "domain-onboarding.role.tester:1": "domain-onboarding.skill.tester:2",
    "domain-onboarding.role.operations:1":
      "domain-onboarding.skill.operations:2",
  };
  const stepSpecByKey = {
    interview: notesSpec,
    outline: "domain-onboarding.spec.onboarding_outline:2",
    review: "domain-onboarding.spec.findings:1",
    definition: "domain-onboarding.spec.onboarding_definition:2",
    implement: "domain-onboarding.spec.onboarding_implementation:2",
    verify_delivery: "domain-onboarding.spec.delivery_review:1",
    acceptance: "domain-onboarding.spec.trial_acceptance:1",
    release: "domain-onboarding.spec.publication:1",
    handover: "domain-onboarding.spec.first_review:1",
  };
  const verified = append("workflow", "onboarding", 2, 3, (row) => {
    row.name = "领域服务接入、复测与首单交接";
    for (const step of row.data.steps) {
      if (step.executor?.type === "agent") {
        const skillRef = stepSkillByRole[step.executor.role_ref];
        if (skillRef) step.required_skill_refs = [skillRef];
        const specRef = stepSpecByKey[step.key];
        if (specRef) step.spec_refs = [specRef];
      }
      if (step.key === "interview") {
        step.task_instructions =
          "按已绑定分析师 Skill 与访谈规范核对原件、补足指定业务事实并经 @study 完成技术探索与独立复验。model_revision 记录当前各项技术结论的最大模型修订（未实验从 1 开始），sources 保留问题编号、修订与已核实依据。needs_input 必须填写顶层 input_kind（human_fact 或 business_decision）。";
      }
      if (step.key === "outline") {
        step.task_instructions =
          "按已绑定架构师 Skill、设计规范与已确认访谈 notes 产出业务设计与验收约定（blueprint D01–D12、contract、verification、workflows、delivery_route、model_revision、changes）。优先复用 L0/L1 平台与目录能力，需领域代码实现的条目在 blueprint.items 标明 method=domain 与 delivery_route=delegated。仅在 brief.baseline 存在时附 extension（新建省略）。";
      }
      if (step.key === "review") {
        step.task_instructions =
          "按已绑定复核岗 Skill 与复核规范独立审查 draft 的 blueprint、contract、verification、正反例与留验预期，反查 negative.reason 与 contract.exceptions 一致性。核对完成用 completed 交付复核报告；存在缺口据实列入 outputs.result.missing 退回修订，交付复核结果不代表批准草稿。";
      }
      if (step.key === "definition") {
        step.task_instructions =
          "按已绑定分析师 Skill 与定义规范，以通过独立复核的 draft 为原文准备 H1 签署稿。原样保留 draft 的 summary、blueprint、contract、verification、model_revision、changes、delivery_route 及已有 extension；在 result 内补齐 coverage、resolutions（逐条沿用 findings.missing 原 id/topic）、complete、open，顶层 summary 与 outputs.result.summary 均必填。";
      }
      if (step.key === "implement") {
        step.task_instructions =
          "按已绑定工程岗 Skill 与实现规范执行已签 H1（route=direct 直装或 route=delegated 经 sdk.domain-package.v2 委托研发）。核对 authorization、latest_by_key、retry_instruction.latest_delegations 与 repair_history；在 scope/constraints 中明确可复用的 L0/L1 平台能力及 blueprint.domain 增量范围。修复填 data.defect 由 Host 自动核对并生成 data.repair_of（含原 delegation_id、report_digest、defect）。";
      }
      if (step.key === "verify_delivery") {
        step.tags.push("delegation-accepted");
        step.task_instructions =
          "按已绑定复核岗 Skill 与工程复核规范独立核验交付。delegated 路径先读 runtime_context.delegation_receipts，经 query.workflow_delegation 核对 latest_by_key、inputs.implementation.delegation_id、request_revision、status=accepted、report_digest 与 report.package（含合入、回归、制品签名及 repair_of 原签收），逐项记录真实证据。";
      }
      if (step.key === "acceptance") {
        step.task_instructions =
          "按已绑定测试岗 Skill 与试装验收规范独立核对隔离试装结果、正反例、留验、回归及 candidate.trial.retests（逐项核对原退回凭据、条款与本次修复，缺一不得通过），逐字复制 build_id、archive.sha256 与 sample.sha256。";
      }
      if (step.key === "release") {
        step.task_instructions =
          "按已绑定运维岗 Skill 与上线规范，基于 H2 试装候选核对目标领域、试点授权、影响范围、兼容与回退策略，提交 H3 人工审批。";
      }
      if (step.key === "handover") {
        step.tags.push("service-status:receipt");
        step.task_instructions =
          "按已绑定测试岗 Skill 与首单复核规范，核对 runtime_context.service_status 与 publication.release_id 一致、状态为 handed_over 且 first 含首单标识、摘要与核验时间（publication.approved 不能替代首单凭据），输出最终交接复核结论。";
      }
    }
  });
  owners[verified] = {
    ...structuredClone(owner),
    workflows: { [verified]: { input: "request", outputs: {} } },
  };
  append("standard", "standard", 8, 9, (s) => {
    s.default_workflow_ref = verified;
    s.root_workflow_refs = [verified];
    s.name = "领域服务接入、复测与交接";
  });
}

// Alternative model bindings are immutable definitions. A project selects
// them explicitly, without rewriting any earlier Agent or runtime snapshot.
export function publishGlmAlternatives(files, defaults) {
  const manifest = files.get("catalog/manifest.json").types;
  function alternative(type, ref, tool, modify) {
    const [identity, revision] = ref.split(":");
    const name = identity.slice("domain-onboarding.".length);
    const item = structuredClone(
      files.get("catalog/" + type + "/" + name + "-v" + revision + ".json"),
    );
    item.identity += "." + tool;
    item.revision = 1;
    item.name += (tool === "dsh" ? " · DSH" : " · Pi") + " · GLM 5.3 Flash";
    modify(item);
    const path = type + "/" + name + "." + tool + "-v1.json";
    files.set("catalog/" + path, item);
    manifest[type].push(path);
    return item.identity + ":1";
  }
  for (const agent of Object.values(defaults.role_agent_bindings)) {
    // Read-only confined and workspace steps require a harness that
    // enforces network isolation independently of its model connection.
    const offline = /[.](analyst|architect|engineer):/.test(agent);
    const tool = offline ? "dsh" : "pi";
    alternative("agent", agent, tool, (row) => {
      row.capability_ref = alternative(
        "capability",
        row.capability_ref,
        tool,
        (cap) => {
          cap.model_ref = "builtin-model-glm-5-3-flash:1";
          cap.harness_ref = offline
            ? "builtin-harness-dsh-multi-provider:3"
            : "builtin-harness-pi-managed:2";
        },
      );
    });
  }
}
