// Handlers of the software-development package. The kernel's worker bootstrap loads this
// module and calls a handler with (input, core); the module does no I/O of its own. A refusal
// is an Error that carries a code: the kernel answers the caller with it and the message.
const refuse = (code, message) => Object.assign(new Error(message), { code });

const discover = "software-development.tests.discover";
const planBranch = "software-development.branch.plan";
const connect = "software-development.project.connect";
const createPullRequest = "software-development.pull-request.create";
const branchesList = "software-development.branches.list";

function regression(runner, files, argv = null) {
  return {
    runner,
    files,
    timeout_seconds: 1800,
    command: argv && { argv, cwd: ".", environment: {} },
    preparation: [],
  };
}

export function discoverTests({ revision, files, paths, omitted, matches }) {
  const result = {
    revision,
    source: "unconfigured",
    files: [],
    notes: omitted.map((path) => `${path} 超出识别大小限制，使用默认测试入口。`),
    configuration: {
      language: "JavaScript / Node.js",
      independent_runner: "node_test",
      regression: null,
    },
  };
  function command(file, language, argv, note) {
    result.source = "repository";
    result.files = [file];
    result.notes = [note];
    result.configuration.language = language;
    result.configuration.regression = regression("command", [file], argv);
    return result;
  }
  if (files[".devdesk/tests.json"] !== undefined) {
    let configured;
    try {
      configured = JSON.parse(files[".devdesk/tests.json"]);
    } catch {
      throw refuse("tests_json_invalid", ".devdesk/tests.json 格式无效");
    }
    if (configured?.waiver) throw refuse("tests_waiver_invalid", "仓库不得代替用户选择回归豁免");
    if (configured?.regression?.image && !/^sha256:[0-9a-f]{64}$/.test(configured.regression.image)) {
      throw refuse("tests_image_invalid", ".devdesk/tests.json 的镜像标识无效");
    }
    if (configured?.regression) delete configured.regression.image;
    return {
      ...result,
      configuration: configured,
      source: "repository",
      files: [".devdesk/tests.json"],
      notes: [],
    };
  }
  if (files["package.json"] !== undefined) {
    try {
      const script = JSON.parse(files["package.json"])?.scripts?.test;
      if (typeof script === "string" && script.trim() && !script.includes("no test specified")) {
        return command("package.json", "JavaScript / TypeScript / Node.js", ["npm", "test"],
          "项目依赖需在运行环境中准备；识别过程不会执行仓库脚本。");
      }
    } catch {
      result.notes.push("package.json 格式无效，使用可识别的其他入口。");
    }
  }
  if (files["Cargo.toml"] !== undefined) {
    result.configuration.language = "Rust";
    if (matches.rust_tests || files["Cargo.toml"].includes("[[test]]")
      || paths.some((path) => path.endsWith(".rs") && path.split("/").includes("tests"))) {
      return command("Cargo.toml", "Rust", ["cargo", "test", "--workspace"],
        "运行环境需要 Rust 工具链与项目依赖。");
    }
    return result;
  }
  if (files["go.mod"] !== undefined) {
    result.configuration.language = "Go";
    return paths.some((path) => path.endsWith("_test.go"))
      ? command("go.mod", "Go", ["go", "test", "-v", "./..."], "运行环境需要 Go 工具链与项目依赖。")
      : result;
  }
  const pythonManifests = ["pytest.ini", "pyproject.toml", "setup.cfg"];
  if (pythonManifests.some((path) => files[path] !== undefined) || paths.some((path) => path.endsWith(".py"))) {
    result.configuration.language = "Python 3";
    result.configuration.independent_runner = "python_unittest";
    if (files["pytest.ini"] !== undefined || files["pyproject.toml"]?.includes("[tool.pytest.ini_options]")
      || files["setup.cfg"]?.includes("[tool:pytest]")) {
      return command(pythonManifests.find((path) => files[path] !== undefined), "Python 3",
        ["python3", "-m", "pytest"], "运行环境需要 pytest 与项目依赖。");
    }
    const unittest = paths.filter((path) => {
      const name = path.split("/").at(-1);
      return name.startsWith("test") && name.endsWith(".py") && (path.startsWith("tests/") || !path.includes("/"));
    }).slice(0, 100);
    if (unittest.length) {
      result.configuration.regression = regression("python_unittest", unittest);
      result.source = "repository";
      result.files = unittest;
      result.notes = ["自动发现 Python unittest 测试文件。"];
    }
  }
  return result;
}

export function worktreeBranch({ kind, owner }) {
  const directory = {
    primary: "features",
    child: "tasks",
    feature: "features",
    task: "tasks",
    candidate: "candidates",
  }[kind];
  if (!directory) throw refuse("worktree_kind_unknown", "unknown worktree kind");
  return { owner, kind, branch: `devdesk/${directory}/${owner}` };
}

export function connectProject(input) {
  let repository = input.repository.trim();
  if (repository.startsWith("https://github.com/")) {
    repository = repository.slice("https://github.com/".length);
  }
  repository = repository.replace(/\/$/, "").replace(/[.]git$/, "");
  if (!/^[A-Za-z0-9_.-]+\/[A-Za-z0-9_.-]+$/.test(repository)
      || repository.split("/").some((part) => part === "." || part === "..")) {
    throw refuse("repository_invalid", "Expected a GitHub owner/repository");
  }
  const mainline = (input.mainline ?? "main").trim();
  if (!mainline || mainline.startsWith("-") || /\s/.test(mainline)) {
    throw refuse("branch_invalid", "Invalid target branch");
  }
  if (input.branch_namespace !== undefined) {
    if (input.branch_namespace !== mainline) throw refuse("branch_invalid", "Namespace must equal the target branch");
    return { repository, mainline, branch_namespace: mainline };
  }
  return { repository, mainline };
}

export function pullRequestCreation({ request, marker }) {
  const projection = request.projection;
  const source = projection?.source_revision ?? request.candidate;
  const publication = projection
    ? "A code-only Feature delivery is used. Workflow validation changes are excluded at: "
      + projection.validation_paths.join(", ")
      + ". The original Feature and Task branches retain their materials."
    : "The Task source branch is used directly; its exact PR test-merge commit is retained in the owning DevDesk workflow.";
  return {
    title: "DevDesk delivery " + request.merge,
    head: request.head_branch,
    base: request.base_branch,
    body: [
      marker,
      "Source revision: `" + source + "`\nDelivery revision: `" + request.candidate
        + "`\nValidated target: `" + request.expected_target + "`",
      publication,
      "Reviews, exact test receipts and the final Human decision remain bound to these versions. Existing repository merge requirements apply.",
    ].join("\n\n"),
  };
}

function entityWorkflowStatus(entity) {
  if (entity?.workflow?.active) return entity.workflow.last?.status || "running";
  return entity?.workflow?.last?.status || "draft";
}

export function listBranches({ feature_id }, core) {
  const feature = core?.target;
  const reject = () => { throw refuse("evidence_incomplete", "分支证据不完整，请重新获取"); };
  if (!feature || feature.id !== feature_id || feature.type_ref !== "software-development.feature:1"
      || !Array.isArray(core.entities) || core.truncated !== Boolean(core.next_after)
      || (core.truncated && core.entities.length === 0)) reject();
  function delivery(entity) {
    const { last, delivery } = entity.workflow ?? {};
    return last && delivery?.instance_id === last.id && delivery.owner_id === entity.id
      ? delivery : null;
  }
  const receipt = delivery(feature);
  const tasks = core.entities.map((task) => {
    if (task.type_ref !== "software-development.task:1"
        || !Array.isArray(task.relations?.feature)
        || !task.relations.feature.includes(feature_id)) reject();
    const result = delivery(task);
    return {
      id: task.id, title: String(task.data?.title || task.data?.key || task.id),
      status: entityWorkflowStatus(task), branch: result?.source_branch ?? null,
      pull_request_number: result?.pull_request_number ?? null,
      pull_request_url: result?.pull_request_url ?? null,
      revision: result?.candidate_revision ?? null,
    };
  });
  return {
    candidate: receipt ? {
      branch: receipt.head_branch, revision: receipt.candidate_revision,
      status: receipt.merged ? "merged" : "published",
      pull_request_number: receipt.pull_request_number, pull_request_url: receipt.pull_request_url,
    } : null,
    unavailable: feature.workflow?.last && !receipt ? "当前工作流尚无可核对的发布回执" : null,
    feature_branch: receipt?.source_branch ?? null,
    tasks, next_after: core.next_after ?? null,
  };
}

export const handlers = {
  "software-development.intake": intake,
  "software-development.feasibility": technicalTask("software-development.feasibility"),
  "software-development.solution-design": technicalTask("software-development.solution-design"),
  "software-development.prototype": technicalTask("software-development.prototype"),
  "software-development.verification": technicalTask("software-development.verification"),
  "software-development.package-delivery": observeDelivery("software-development.package-delivery"),
  "software-development.package-change": observeDelivery("software-development.package-change"),
  "software-development.package-repair": observeDelivery("software-development.package-repair"),

  [planBranch]: (input) => worktreeBranch(input),
  ["software-development.delivery.authorize"]: (input) => authorizeDelivery(input),
  [connect]: (input) => connectProject(input),
  [createPullRequest]: (input) => pullRequestCreation(input),
  [discover]: (_input, core) => discoverTests(core),
  [branchesList]: (input, core) => listBranches(input, core),
};

// A verifier receives what the kernel sealed for a guarded operation: the contract, the
// operation, the fields the contract declares (operation_evidence.context of the workflow)
// and the facts. The repository delivery contract asks for the source and candidate
// revisions, the source branch, the destination and the project's test configuration.
// Regression absence is never a passing test. Only the signed, frozen exploration
// choice permits an unexecuted project regression. Independent checks always run.
const present = (value) => typeof value === "string" && value.trim().length > 0;
const same = (a, b) => JSON.stringify(a) === JSON.stringify(b);
const command = item => item ? [item.argv, item.cwd ?? ".", item.environment ?? {}] : null;

function tested(fact, revision, project, config, red = false) {
  const value = fact?.result;
  if (!present(revision) || fact?.platform_operation !== (project ? "tests.project" : "tests.run")
    || value?.status !== "succeeded" || value.candidate !== revision || !present(value.operation_id)
    || value.expected_failure !== red || value.assertion_failed !== red || value.writer_revoked !== true) return false;
  if (project && config?.regression === null) {
    const waiver = config.waiver;
    const signer = waiver?.authorization;
    return waiver?.mode === "exploration" && present(waiver.reason)
      && present(signer?.subject_id) && present(signer.project_id) && present(signer.command_id)
      && value.skipped === true && value.waived === true && value.reason === "exploration"
      && value.execution === null && value.exit_code === null && value.counts?.tests === 0
      && same(value.waiver, waiver);
  }
  const execution = value.execution;
  const counts = value.counts;
  if (value.skipped || value.waived || value.failure_type || value.origin !== "external"
    || !Number.isSafeInteger(counts?.tests) || counts.tests < 1
    || ![counts.passed, counts.failed].every(n => Number.isSafeInteger(n) && n >= 0)
    || counts.tests !== counts.passed + counts.failed
    || counts.skipped || counts.cancelled || counts.todo
    || !Number.isInteger(value.exit_code) || execution?.exit_code !== value.exit_code
    || execution.termination?.writer_revoked !== true || execution.termination.timed_out !== false
    || execution.termination.cancelled !== false || !/^[0-9a-f]{64}$/.test(execution.recipe_digest)
    || !present(value.image_digest) || value.recipe?.image !== value.image_digest
    || !present(value.container_id)) return false;
  if (!project && (!Array.isArray(execution.files) || !execution.files.length
    || execution.files.some(file => !present(file?.path) || !/^[0-9a-f]{64}$/.test(file.sha256)))) return false;
  if (red) return value.exit_code !== 0 && counts.failed > 0;
  if (value.exit_code !== 0 || counts.failed !== 0) return false;
  if (!project) return config?.independent_runner === value.recipe.runner;
  const selected = config?.regression;
  return selected && !config.waiver && selected.runner === value.recipe.runner
    && same(selected.files, value.recipe.files) && selected.timeout_seconds === value.recipe.timeout_seconds
    && same((selected.preparation ?? []).map(command), (value.recipe.preparation ?? []).map(command))
    && same(command(selected.command), command(value.recipe.command))
    && (!selected.image || selected.image === value.image_digest);
}

function approvalDecision(approval, config) {
  const packet = approval?.result?.inputs;
  const candidate = packet?.publication?.revision;
  const original = packet?.source_regression, merged = packet?.merge_regression;
  const opinion = packet?.product_acceptance;
  const deny = reason => ({ allowed: false, reason });
  // Validate the captured packet before its one signature is consumed.
  // The merge path separately witnesses both platform operations and the signature.
  const regression = (result, sha) => tested({platform_operation:"tests.project", result}, sha, true, config);
  if (packet?.review?.approve !== true || !regression(original, packet?.publication?.source_revision)
    || !regression(merged, candidate) || merged.operation_id === original.operation_id
    || merged.execution?.recipe_digest !== original.execution?.recipe_digest) {
    return deny("签署材料缺少当前候选的评审或两份独立回归证据");
  }
  const risks = opinion?.open_issues;
  if (!Array.isArray(risks) || !["ready", "needs_attention"].includes(opinion?.recommendation)) {
    return deny("产品意见缺失或要求暂停。请先处理问题并重新评估");
  }
  if (opinion.recommendation === "needs_attention" || risks.length) {
    const signed = approval.human_acknowledgements;
    if (!risks.length || !present(signed?.subject_id) || !present(signed.reason)
      || signed.items?.length !== risks.length || risks.some((risk, i) => {
        const item = signed.items[i];
        return !present(risk) || item?.issue !== risk || item.candidate !== candidate
          || item.decision !== "accept_risk" || !present(item.reason);
      })) return deny("需逐项签署本次候选的产品风险及理由，普通批准无法代替");
  }
  return { allowed:true };
}

export function authorizeDelivery({ operation, context, facts }) {
  if (operation === "$confirmation") return approvalDecision(facts?.approval, context?.test_configuration);
  // The kernel only requests completion after witnessing the guarded merge.
  if (operation === "$completion") return { allowed: true };
  const { source_revision: source, source_branch: branch, destination,
    candidate_revision: candidate, test_configuration: config } = context;
  const deny = reason => ({ allowed: false, reason });
  if (facts.review?.result?.approve !== true || facts.review.workspace_revision !== source) {
    return deny("独立代码评审必须通过并绑定确切源版本");
  }
  if (operation === "workspace.target") return { allowed: true };
  if (!["git.source.publish", "git.delivery.open", "git.delivery.merge"].includes(operation)
    || !["mainline", "parent_work"].includes(destination)) return deny("未知交付操作或目标");
  const original = facts.source_regression?.result;
  if (!tested(facts.source_regression, source, true, config)) return deny("源版本缺少有效项目回归或探索授权");
  if (destination === "parent_work") {
    const red = facts.red?.result, green = facts.green?.result;
    if (!tested(facts.red, red?.candidate, false, config, true)
      || !tested(facts.green, source, false, config) || red.operation_id === green.operation_id
      || red.candidate === source || red.execution.recipe_digest !== green.execution.recipe_digest
      || !same(red.recipe, green.recipe) || !same(red.execution.files, green.execution.files)) {
      return deny("Task 需要同一独立测试配方和文件先发生预期断言失败，再在源版本通过");
    }
  }
  if (operation === "git.source.publish") return { allowed: true };
  const publication = facts.source_publication;
  if (publication?.platform_operation !== "git.source.publish"
      || publication.result?.branch !== branch || publication.result?.revision !== source) {
    return deny("候选必须来自已推送的确切源分支");
  }
  const children = facts.children?.result;
  if (destination === "mainline" && (!Array.isArray(children) || !children.length
    || children.some(child => child.synchronized !== true || child.pull_request?.merged !== true))) {
    return deny("正式交付需要已接纳并同步的 Task 汇合");
  }
  if (operation === "git.delivery.open") return { allowed: true };
  const merged = facts.candidate_regression?.result;
  if (!tested(facts.candidate_regression, candidate, true, config)
    || merged.operation_id === original.operation_id
    || merged.execution?.recipe_digest !== original.execution?.recipe_digest) {
    return deny("合入候选需要同一冻结配方的独立回归回执或探索授权");
  }
  if (destination === "parent_work" && Object.hasOwn(facts, "candidate_advisory")
      && facts.candidate_advisory?.result?.approve !== true) {
    return deny("本次 Task 合入候选尚未通过独立验收");
  }
  if (destination === "mainline") {
    const approval = facts.approval;
    const packet = approval?.result?.inputs;
    const opinion = facts.candidate_advisory?.result;
    if (!present(approval?.human_confirmation) || packet?.publication?.revision !== candidate
      || packet.publication.source_revision !== source || !same(packet.source_regression, original)
      || !same(packet.merge_regression, merged) || !same(packet.product_acceptance, opinion)
      || !same(packet.review, facts.review.result)) return deny("正式合入需要本次候选和全部材料的真实人工签署");
    return approvalDecision(approval, config);
  }
  return { allowed: true };
}

// Service callbacks run without a page or a browser session. This receipt
// describes one approved milestone. Other decisions stay with their workflow.
function intake({ input, files, receipt, state, request_id }) {
  const business = (operation, fields = {}) => ({ kind:"business",operation,...fields });
  const advance = (phase, effect, stage) => ({ state:{phase}, effect,progress:{stage,title:input.title} });
  if (!state) {
    const question = "请明确本次研发范围与可验证的验收条件。";
    return advance("create", {
      kind:"interaction",role:"reviewer",actions:["confirm"],
      data:{title:input.title,request:input.request,question},
      schema:{type:"object",required:["clarification"],additionalProperties:false,
        properties:{clarification:{type:"string",pattern:"\\S",maxLength:1600}}},
    },"核对范围");
  }
  if (state.phase === "create") {
    const materials = files.map(({file_id,...ref})=>ref);
    const clarification=receipt.answer.clarification;
    const data={title:input.title,initial_requirement:input.request,summary:clarification,materials,request_revision:1};
    return advance("launch",business("receive",{data}),"进入研发需求队列");
  }
  if (state.phase === "launch") {
    if(receipt.entity_id !== request_id || receipt.revision!==1) throw Error("接单回执不一致");
    return advance("started",business("launch"),"按项目配置启动");
  }
  if (state.phase === "started") {
    const execution_id = receipt.execution_id;
    if (!execution_id || receipt.entity_id !== request_id) throw Error("启动回执不一致");
    return {state:{phase:"inspect",execution_id},effect:business("evidence",{execution_id})};
  }
  const poll=()=>({state:{phase:"inspect",execution_id:state.execution_id},
    effect:business("evidence",{execution_id:state.execution_id})});
  if (state.phase === "inspect") {
    if (receipt.delivery && receipt.approval_digest) {
      return {state:{phase:"file",approval_digest:receipt.approval_digest,output_digest:receipt.output_digest},
        progress:{stage:"封存已确认的交付"},effect:{kind:"file",name:typeof receipt.delivery==="string"?"design.md":"design.json",content:receipt.delivery}};
    }
    if (["failed","cancelled","completed"].includes(receipt.status))
      return advance("end",{kind:"fail",message:"本次执行已结束，未取得有效签署和交付"},"研发中断");
    return {state:{...state,phase:"poll"},effect:{kind:"wait",seconds:15},
      progress:{stage:"等待真实设计评审",title:input.title,workflow_status:receipt.status}};
  }
  if(state.phase==="poll")return poll();
  if(state.phase!=="file" || !receipt.file_id)throw Error("缺少交付回执");
  return advance("delivered",{kind:"complete",files:[receipt.file_id],result:{
    stage:"design_approved",file_id:receipt.file_id,sha256:receipt.sha256,output_digest:state.output_digest,approval_digest:state.approval_digest,
  }},"设计文档已确认，工程交付另行核对");
}

// Internal research is deterministic work inside the read-only Worker. A task
// has no repository, production tools, mutable module state or filesystem.
const technicalFailure = (message) => {
  throw refuse("invalid_experiment", message);
};
function canonical(value) {
  if (Array.isArray(value)) return "[" + value.map(canonical).join(",") + "]";
  if (!value || typeof value !== "object") return JSON.stringify(value);
  return (
    "{" +
    Object.keys(value)
      .sort()
      .map((key) => JSON.stringify(key) + ":" + canonical(value[key]))
      .join(",") +
    "}"
  );
}
async function digest(value) {
  const bytes = new TextEncoder().encode(canonical(value));
  const hash = await globalThis.crypto.subtle.digest("SHA-256", bytes);
  return [...new Uint8Array(hash)]
    .map((byte) => byte.toString(16).padStart(2, "0"))
    .join("");
}
function technicalTask(service) {
  return async ({ request_id, input, files, state }) => {
    if (files.length) technicalFailure("技术任务仅接收获准的结构化样例");
    const { question_id, model_revision, clauses, question } = input;
    const scope = { question_id, model_revision, clauses };
    if (!state)
      return {
        state: { phase: "run" },
        effect: { kind: "continue" },
        progress: { stage: "核对技术问题", question_id, model_revision },
      };
    const common = {
      service,
      ...scope,
      question,
      execution: request_id,
      limitations: [],
      unknowns: [],
    };
    const experiment =
      service.endsWith(".prototype") || service.endsWith(".verification");
    const result = experiment
      ? await runExperiment(service, input, scope)
      : investigate(service, input);
    return {
      state: { phase: "reported" },
      progress: {
        stage: "技术回报已封存",
        question_id,
        model_revision,
        conclusion: result.conclusion,
      },
      effect: { kind: "complete", files: [], result: { ...common, ...result } },
    };
  };
}
function investigate(service, input) {
  const samples = input.examples ?? [];
  const collisions = [];
  const numericKeys = new Map();
  for (const key of samples) {
    if (key.trim() === "" || !Number.isFinite(Number(key))) continue;
    const normalized = String(Number(key));
    if (numericKeys.has(normalized) && numericKeys.get(normalized) !== key)
      collisions.push({ keys: [numericKeys.get(normalized), key], normalized });
    else numericKeys.set(normalized, key);
  }
  const limitations = [
    "只核对声明的能力和获准样例，未执行正式研发或业务验收。",
  ];
  const explanation = collisions.length
    ? [
        "数值解释会合并不同原文。已丢失的编码不能由数值唯一还原，须补充可信文本来源。",
      ]
    : [];
  if (service.endsWith(".feasibility")) {
    const evidence = input.constraints.map((constraint) => ({
      constraint,
      available: input.capabilities.includes(constraint),
      layer: /^(?:L[0-3])\b/.exec(constraint)?.[0] ?? "unknown",
      verify: "使用正反例单独验证该约束",
    }));
    const unknowns = evidence
      .filter((item) => !item.available)
      .map((item) => item.constraint);
    return {
      conclusion: !input.capabilities.length
        ? "insufficient"
        : unknowns.length || collisions.length
          ? "conditional"
          : "supported",
      evidence,
      collisions,
      findings: explanation,
      unknowns,
      limitations,
    };
  }
  const evidence = input.alternatives.map((option) => ({
    option,
    constraints: input.constraints,
    compatibility: "保留原样例，按原版和新版分别核对识别结果",
    impact: "输入校验、标识归一与已有记录的可追溯性",
  }));
  return {
    conclusion: "conditional",
    evidence,
    collisions,
    findings: explanation,
    interface: {
      input: "保留原始标识的记录",
      output: "按已确认规则返回结果或提出补件",
    },
    unknowns: [input.question],
    limitations,
    decisions: input.alternatives,
  };
}

function groupRows(input) {
  if (input?.source_lost === true) return null;
  if (
    !["number", "text"].includes(input?.key_type) ||
    !Array.isArray(input.rows) ||
    !input.rows.length ||
    input.rows.length > 512
  )
    technicalFailure("请提供有界记录及明确键类型");
  return input.rows.map(({ key, value }) => {
    if (typeof key !== "string" || !key.trim() || !Number.isFinite(value))
      technicalFailure("记录须含非空原始键和有限数值");
    if (input.key_type === "number" && !Number.isFinite(Number(key)))
      technicalFailure("键不是有效数值");
    return [input.key_type === "number" ? String(Number(key)) : key, value];
  });
}
function sum(items) {
  if (
    !Array.isArray(items) ||
    items.length > 512 ||
    !items.every(Number.isFinite)
  )
    technicalFailure("需要有界的数值样本");
  const total = items.reduce((n, v) => n + v, 0);
  if (!Number.isFinite(total)) technicalFailure("总和超出数值范围");
  return total;
}
function evaluate(transform, input) {
  if (transform === "identity") return input;
  if (transform === "trim" && typeof input === "string") return input.trim();
  if (transform === "sum") return sum(input);
  if (transform !== "group_sum") technicalFailure("不支持的实验方法或输入");
  const rows = groupRows(input);
  if (!rows) return { status: "needs_input" };
  const totals = new Map();
  for (const [key, value] of rows)
    totals.set(key, sum([totals.get(key) ?? 0, value]));
  return { groups: Object.fromEntries(totals) };
}
// A separate reference calculation never reads the prototype's output or
// trusts a supplied "actual"/"passed" value. The verification service repeats
// the candidate calculation and compares both with the frozen expectation.
function reference(transform, input) {
  if (transform === "trim") return input.replace(/^\s+|\s+$/gu, "");
  if (transform === "sum") return input.reduceRight((a, b) => a + b, 0);
  if (transform === "identity") return input;
  const rows = groupRows(input);
  if (!rows) return { status: "needs_input" };
  const keys = [...new Set(rows.map((row) => row[0]))];
  return {
    groups: Object.fromEntries(
      keys.map((key) => [
        key,
        sum(rows.filter((row) => row[0] === key).map((row) => row[1])),
      ]),
    ),
  };
}
async function runExperiment(service, input, scope) {
  const { transform = "identity", stop_after, cases } = input;
  const verification = service.endsWith(".verification");
  if (
    canonical(cases).length > 65536 ||
    !cases.length ||
    stop_after < 1 ||
    stop_after > 32
  )
    technicalFailure("样例或停止条件超出试验预算");
  const modes =
    transform === "group_sum"
      ? [
          ...new Set(
            cases
              .filter((row) => !row.input?.source_lost)
              .map((row) => row.input.key_type),
          ),
        ]
      : [];
  if (modes.length > 1) technicalFailure("同一试验不能混用多种键解释");
  const recipe = {
    runtime: "isolated-js-v1",
    transform,
    key_type: modes[0] ?? null,
    ...scope,
  };
  const candidate_sha256 = await digest({
    recipe,
    implementation: [evaluate, groupRows, sum].map(String),
  });
  if (verification && input.candidate_sha256 !== candidate_sha256)
    technicalFailure("独立验证须绑定相同问题、模型、依赖和实验方法");
  const outcomes = [];
  for (const [index, item] of cases.slice(0, stop_after).entries()) {
    const actual = evaluate(transform, item.input);
    const expected = item.expected;
    const verified =
      !verification ||
      canonical(actual) === canonical(reference(transform, item.input));
    outcomes.push({
      index,
      expected,
      actual,
      passed: verified && canonical(actual) === canonical(expected),
    });
  }
  const unexpected = outcomes.filter((row) => !row.passed);
  const unverified = cases.length - outcomes.length;
  const conclusion = unexpected.length
    ? "refuted"
    : unverified
      ? "insufficient"
      : "supported";
  const findings = unexpected.map(
    (row) => "样例 " + (row.index + 1) + " 的实际结果与预期不一致。",
  );
  if (modes.length || transform === "group_sum")
    findings.push("原始键缺失时无法可靠还原，须要求提供可信来源。");
  return {
    verdict: conclusion,
    conclusion,
    status: "completed",
    candidate_sha256,
    evidence: [
      {
        recipe,
        algorithm: verification ? "independent_replay" : "prototype",
        input_sha256: await digest(cases),
        stop_after,
        executed: outcomes.length,
        unverified,
        hypothesis: input.hypothesis ?? null,
      },
    ],
    cases: outcomes,
    findings,
    unknowns: unverified ? ["额度内未验证全部样例"] : [],
    limitations: ["只适用于绑定版本和获准样例，技术结论不授予验收或上线权限。"],
    cleanup: { status: "released", scope: "worker-local", retained_files: 0 },
  };
}

// The Host supplies the authoritative, freshly checked original ticket.
// No child service is allowed to create, sign for or merge a Feature itself.
function observeDelivery(service) {
  return ({ delegation, mode }) => {
    if (
      !delegation ||
      delegation.service !== service ||
      !delegation.delegation_id
    )
      throw refuse("invalid_delegation", "缺少本次服务的正式委托");
    const {
      delegation_id,
      status,
      report_digest,
      target_owner,
      target_root,
      report,
      question,
    } = delegation;
    const state = { delegation_id, status, revision: delegation.revision };
    const progress = { stage: "研发受理", status, ...delegation.progress };
    if (status === "waiting_input" && question?.id && mode === "interactive")
      return {
        state,
        progress: { stage: "研发需要补充事实" },
        effect: {
          kind: "interaction",
          relay: true,
          allow_supervisor: question.allow_supervisor === true,
          role: "requester",
          actions: ["answer"],
          data: { question_id: question.id, question: question.text },
          schema: {
            type: "object",
            additionalProperties: false,
            required: ["input"],
            properties: {
              input: { type: "string", pattern: "\\S", maxLength: 8192 },
              intent: { enum: ["supplement", "change_requirements"] },
            },
          },
        },
      };
    if (["cancelled", "rejected", "failed", "expired"].includes(status))
      return {
        state,
        progress,
        effect: {
          kind: "fail",
          message: "本次研发委托未完成，请重试或重新授权",
        },
      };
    if (status === "reported")
      return {
        state,
        progress: { stage: "等待主管核对并签收", status, report_digest },
        effect: { kind: "wait", seconds: 5 },
      };
    if (status !== "accepted")
      return {
        state,
        progress: {
          ...progress,
          stage:
            progress.status === "needs_reconciliation"
              ? "研发步骤中断，可在工作流程中重试"
              : status === "blocked" || progress.status === "failed" || progress.waiting_recovery
                ? "等待研发恢复"
                : progress.status === "planning"
                  ? "研发规划中"
                  : target_root
                    ? "研发执行中"
                    : "等待研发受理",
        },
        effect: { kind: "wait", seconds: 5 },
      };
    const pkg = report?.package;
    if (
      !target_owner ||
      !target_root ||
      !report_digest ||
      !pkg?.candidate ||
      pkg.archive?.sha256 !== pkg.archive_sha256 ||
      pkg.candidate.commit !== pkg.commit
    )
      throw refuse("candidate_missing", "受托回报缺少受管候选及其来源");
    return {
      state,
      progress: { stage: "研发交付已回报" },
      effect: {
        kind: "complete",
        files: [],
        result: {
          service,
          delegation_id,
          status,
          feature_id: target_owner,
          workflow_id: target_root,
          report_digest,
          request_key: delegation.request_key,
          request_revision: pkg.request_revision,
          candidate: { ...pkg.candidate, archive_sha256: pkg.archive_sha256 },
        },
      },
    };
  };
}
