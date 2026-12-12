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
      ? command("go.mod", "Go", ["go", "test", "./..."], "运行环境需要 Go 工具链与项目依赖。")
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
export function authorizeDelivery({ contract, operation, context, facts }) {
  if (operation === "$completion") {
    // The kernel witnessed the delivery receipt of a real merged delivery before asking.
    return { allowed: true };
  }
  const { source_revision, source_branch, destination, candidate_revision,
    test_configuration } = context;
  const regression_configured = test_configuration == null || test_configuration.regression !== null;
  const result = (name) => facts[name]?.result;
  const deny = (reason) => ({ allowed: false, reason });
  const tested = (name, revision, projectRegression) => {
    const fact = facts[name];
    const value = fact?.result;
    return fact?.platform_operation === (projectRegression ? "tests.project" : "tests.run")
      && value?.status === "succeeded" && value.candidate === revision
      && value.expected_failure === false && value.writer_revoked === true
      && (value.skipped !== true
        || (projectRegression && !regression_configured && value.reason === "no_regression_configured"));
  };
  if (!result("review") || facts.review.workspace_revision !== source_revision) {
    return deny("独立代码评审必须绑定确切源版本");
  }
  if (operation === "workspace.target") return { allowed: true };
  if (!["git.source.publish", "git.delivery.open", "git.delivery.merge"].includes(operation)) {
    return deny("未知交付操作");
  }
  if (!tested("source_regression", source_revision, true)) {
    return deny("源版本需要真实、已停止的项目回归");
  }
  if (operation === "git.source.publish") return { allowed: true };
  const publication = result("source_publication");
  if (facts.source_publication?.platform_operation !== "git.source.publish"
      || publication?.branch !== source_branch || publication.revision !== source_revision) {
    return deny("候选必须来自已推送的确切源分支");
  }
  if (!["mainline", "parent_work"].includes(destination)) return deny("未知交付上级");
  if (destination === "mainline" && !result("children")) {
    return deny("正式交付需要已接纳并同步的 Task 汇合");
  }
  if (operation === "git.delivery.open") return { allowed: true };
  if (!tested("candidate_regression", candidate_revision, true)) {
    return deny("合入需要确切候选版本的真实、已停止回归");
  }
  if (destination === "mainline") {
    if (!facts.approval?.human_confirmation) return deny("正式合入需要确切候选的真实人工批准");
  } else if (!tested("green", source_revision, false)) {
    return deny("Task 自动合入需要同一源版本的独立 Green");
  }
  return { allowed: true };
}
