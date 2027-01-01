// 软件开发包的扩展钩子（不是领域服务）：测试入口识别、分支命名、仓库接入、PR 文案、
// 分支列表和交付证据判断。它们由内核的平台流程直接调用，没有服务契约，所以留在包级
// 模块 runtime/worker.mjs（runtime.entry）。各领域服务在 services/<服务>/ 下各自成模块。
//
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

const unittestFile = (path) => {
  const name = path.split("/").at(-1);
  return name.startsWith("test") && name.endsWith(".py") && (path.startsWith("tests/") || !path.includes("/"));
};

const npmTest = (manifest) => {
  const script = manifest?.scripts?.test;
  return typeof script === "string" && script.trim() && !script.includes("no test specified");
};

// Each language the independent tests of this repository may use. With more than one, every
// test file goes to the runner of its own language. The Host applies the same rule
// (crates/engineering-adapters/src/git/test_configuration.rs).
function testLanguages(files, paths) {
  let node = paths.some((path) => /\.test\.[cm]?[jt]s$/.test(path));
  try {
    node ||= npmTest(JSON.parse(files["package.json"] ?? "null"));
  } catch { /* an unreadable manifest is reported where the entry point is looked up */ }
  const python = files["pytest.ini"] !== undefined || files["pyproject.toml"]?.includes("[tool.pytest.ini_options]")
    || files["setup.cfg"]?.includes("[tool:pytest]") || paths.some(unittestFile);
  return [node, files["Cargo.toml"] !== undefined, python].filter(Boolean).length;
}

export function discoverTests(input) {
  const result = entryPoint(input);
  const repositoryFile = input.files[".devdesk/tests.json"] !== undefined;
  if (!repositoryFile && testLanguages(input.files, input.paths) > 1) result.configuration.independent_runner = "mixed";
  return result;
}

function entryPoint({ revision, files, paths, matches }) {
  const result = {
    revision,
    source: "unconfigured",
    files: [],
    notes: [],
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
      const manifest = JSON.parse(files["package.json"]);
      if (npmTest(manifest)) {
        const field = manifest?.packageManager;
        const tool = typeof field === "string" && field.indexOf("@") > 0 ? field.slice(0, field.indexOf("@")) : "";
        if (tool === "pnpm") {
          return command("package.json", "JavaScript / TypeScript / Node.js", ["pnpm", "test"],
            "运行环境需要 pnpm 包管理器与项目依赖；识别过程不会执行仓库脚本。");
        }
        if (tool === "yarn") {
          return command("package.json", "JavaScript / TypeScript / Node.js", ["yarn", "test"],
            "运行环境需要 yarn 包管理器与项目依赖；识别过程不会执行仓库脚本。");
        }
        return command("package.json", "JavaScript / TypeScript / Node.js", ["npm", "test"],
          "项目依赖需在运行环境中准备；识别过程不会执行仓库脚本。");
      }
    } catch {
      result.notes.push("package.json 格式无效，使用可识别的其他入口。");
    }
  }
  if (files["Cargo.toml"] !== undefined) {
    result.configuration.language = "Rust";
    result.configuration.independent_runner = "cargo_test";
    if (matches.rust_tests || files["Cargo.toml"].includes("[[test]]")
      || paths.some((path) => path.endsWith(".rs") && path.split("/").includes("tests"))) {
      return command("Cargo.toml", "Rust", ["cargo", "test", "--workspace"],
        "请在项目设置中选用带 Rust 的 Sandbox（engineering-sandbox-docker-rust），并按 Cargo.lock 准备离线依赖。");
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
    const unittest = paths.filter(unittestFile);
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
// When project regression is not configured (null), the regression step is skipped
// without blocking delivery. Independent checks always run.
const present = (value) => typeof value === "string" && value.trim().length > 0;
const same = (a, b) => JSON.stringify(a) === JSON.stringify(b);
const command = item => item ? [item.argv, item.cwd ?? ".", item.environment ?? {}] : null;

function tested(fact, revision, project, config, red = false) {
  const value = fact?.result;
  if (!present(revision) || fact?.platform_operation !== (project ? "tests.project" : "tests.run")
    || value?.status !== "succeeded" || value.candidate !== revision || !present(value.operation_id)
    || value.expected_failure !== red || value.assertion_failed !== red || value.writer_revoked !== true) return false;
  if (project && config?.regression == null) {
    return value.skipped === true && value.reason === "no_regression_configured"
      && value.execution === null && value.exit_code === null && value.counts?.tests === 0;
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
  // Tests in several languages are one receipt: a part that ran nothing voids all of it.
  if (!project && value.recipe.runner === "mixed") {
    const parts = Array.isArray(value.parts) ? value.parts : [];
    if (!parts.length || parts.some(part => !(part?.counts?.tests > 0))
      || !same(parts.flatMap(part => part.files).sort(), [...value.recipe.files].sort())) return false;
  }
  if (red) return value.exit_code !== 0 && counts.failed > 0;
  if (value.exit_code !== 0 || counts.failed !== 0) return false;
  if (!project) return config?.independent_runner === value.recipe.runner;
  const selected = config?.regression;
  return selected && selected.runner === value.recipe.runner
    && same(selected.files, value.recipe.files) && selected.timeout_seconds === value.recipe.timeout_seconds
    && same((selected.preparation ?? []).map(command), (value.recipe.preparation ?? []).map(command))
    && same(command(selected.command), command(value.recipe.command))
    && (!selected.image || selected.image === value.image_digest);
}

const treeId = (value) => /^([0-9a-f]{40}|[0-9a-f]{64})$/.test(value ?? "");
// The operation that physically ran the tests of a receipt.
const executing = (receipt) => receipt.reuse ? receipt.reuse.operation_id : receipt.operation_id;

// A reuse record is only valid with its proof: the execution it names and the equal trees of
// the executed and the requested commit.
function reuseProven(receipt) {
  const reuse = receipt.reuse;
  if (reuse === undefined) return true;
  return reuse?.version === 1 && present(reuse.operation_id) && reuse.operation_id !== receipt.operation_id
    && present(reuse.executed?.revision) && reuse.requested?.revision === receipt.candidate
    && treeId(receipt.tree) && reuse.executed.tree === receipt.tree && reuse.requested.tree === receipt.tree;
}

// Whether the source and candidate regressions stand together. Equal trees may share one
// execution; different trees need one each; receipts without a tree need two. The Host applies
// the same rule (crates/engineering/src/testing/regression.rs), with the same case table.
export function regressionPair(source, candidate) {
  if (!source || !candidate || Boolean(source.skipped) !== Boolean(candidate.skipped)
    || source.execution?.recipe_digest !== candidate.execution?.recipe_digest
    || source.image_digest !== candidate.image_digest
    || !reuseProven(source) || !reuseProven(candidate)) return false;
  const separate = source.operation_id !== candidate.operation_id;
  if (!treeId(source.tree) || !treeId(candidate.tree)) {
    return separate && source.reuse === undefined && candidate.reuse === undefined;
  }
  if (source.environment_digest !== candidate.environment_digest) return false;
  const shared = executing(source) === executing(candidate);
  if (source.tree !== candidate.tree) {
    return separate && !shared && source.container_id !== candidate.container_id;
  }
  if (source.candidate === candidate.candidate && same(source, candidate)) return true;
  return separate && (!shared || Boolean(source.reuse) || Boolean(candidate.reuse))
    && (source.container_id === candidate.container_id) === shared;
}

// A person's signature, or a manager's decision under a silent grant with an accepting
// opinion. Never both, and never a decision the opinion did not support.
function signedOff(approval) {
  if (present(approval?.human_confirmation)) return !approval.delegate_confirmation;
  return present(approval?.delegate_confirmation)
    && approval.delegate_decision?.conclusion === "accept"
    && present(approval.delegate_decision.on_behalf_of);
}

// The code review passed, or a person signed an exception to exactly this refused review.
// The exception covers the review alone: every receipt is still checked.
function reviewAccepted(fact, result) {
  const signed = fact?.human_exceptions?.review;
  return result?.approve === true
    || result?.approve === false && present(signed?.confirmation_ref) && present(signed.subject_id) && present(signed.reason);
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
  if (!reviewAccepted(approval, packet?.review) || !regression(original, packet?.publication?.source_revision)
    || !regression(merged, candidate) || !regressionPair(original, merged)) {
    return deny("签署材料缺少当前候选的评审，或源版本与合入候选的回归证据不成立");
  }
  const risks = opinion?.open_issues;
  if (!Array.isArray(risks) || !["ready", "needs_attention"].includes(opinion?.recommendation)) {
    return deny("产品意见缺失或要求暂停。请先处理问题并重新评估");
  }
  if (opinion.recommendation === "needs_attention" || risks.length) {
    // A manager deciding on a person's behalf accepts no risk. Each open item has to be
    // handed to a later step that checks it.
    const delegated = approval.delegate_decision;
    if (delegated) {
      const later = Array.isArray(delegated.deferred) ? delegated.deferred : [];
      return risks.length && risks.every((risk) => present(risk)
        && later.some((row) => row?.item === risk && present(row.owner_step)))
        ? { allowed: true }
        : deny("受托决定不能接受产品风险。每个待关注事项都须由后续步骤核对");
    }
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
  if (!reviewAccepted(facts.review, facts.review?.result) || facts.review.workspace_revision !== source) {
    return deny("独立代码评审必须通过并绑定确切源版本");
  }
  if (operation === "workspace.target") return { allowed: true };
  if (!["git.source.publish", "git.delivery.open", "git.delivery.merge"].includes(operation)
    || !["mainline", "parent_work"].includes(destination)) return deny("未知交付操作或目标");
  const original = facts.source_regression?.result;
  if (!tested(facts.source_regression, source, true, config)) return deny("源版本缺少有效项目回归回执");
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
    || !regressionPair(original, merged)) {
    return deny("合入候选需要同一冻结配方的回归回执。源码树与源版本相同时可复用源回归，须附复用记录；不同时须单独执行");
  }
  if (destination === "parent_work" && Object.hasOwn(facts, "candidate_advisory")
      && facts.candidate_advisory?.result?.approve !== true) {
    return deny("本次 Task 合入候选尚未通过独立验收");
  }
  if (destination === "mainline") {
    const approval = facts.approval;
    const packet = approval?.result?.inputs;
    const opinion = facts.candidate_advisory?.result;
    if (!signedOff(approval) || packet?.publication?.revision !== candidate
      || packet.publication.source_revision !== source || !same(packet.source_regression, original)
      || !same(packet.merge_regression, merged) || !same(packet.product_acceptance, opinion)
      || !same(packet.review, facts.review.result)) return deny("正式合入需要对本次候选和全部材料的人工签署，或静默授权下的受托决定");
    return approvalDecision(approval, config);
  }
  return { allowed: true };
}
