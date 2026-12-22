import type { AcceptanceOpinion } from "@devdesk/web-kit";
import type { Row } from "@devdesk/web-sdk";

function check(label: string, revision: string, receipt?: Row) {
  function row(text: string, valid = false) {
    return { label, revision, text, valid };
  }
  if (!receipt || !revision || revision !== receipt.candidate)
    return row("缺少本版本回执");
  if (
    receipt.status !== "succeeded" ||
    receipt.writer_revoked !== true ||
    !receipt.operation_id ||
    receipt.expected_failure !== false ||
    receipt.assertion_failed !== false
  )
    return row("未取得完整通过回执");
  if (receipt.skipped) {
    return receipt.reason === "no_regression_configured" &&
      receipt.counts?.tests === 0 &&
      receipt.exit_code === null &&
      receipt.execution === null
      ? row("已跳过 · 项目未配置回归", true)
      : row("已跳过，回执无效");
  }
  const counts = receipt.counts;
  const execution = receipt.execution;
  return !receipt.waived &&
    !receipt.failure_type &&
    receipt.origin === "external" &&
    Boolean(
      receipt.container_id &&
      receipt.image_digest &&
      receipt.recipe?.image === receipt.image_digest,
    ) &&
    /^[0-9a-f]{64}$/.test(execution?.recipe_digest) &&
    receipt.exit_code === 0 &&
    Number.isSafeInteger(counts?.tests) &&
    counts.tests > 0 &&
    counts.tests === counts.passed &&
    counts.failed === 0 &&
    !counts.skipped &&
    !counts.cancelled &&
    !counts.todo &&
    execution?.exit_code === 0 &&
    execution.termination?.writer_revoked === true &&
    execution.termination.timed_out === false &&
    execution.termination.cancelled === false
    ? row(`已执行 · ${counts.passed}/${counts.tests} 通过`, true)
    : row("未取得完整通过回执");
}

// Equal trees may share one execution, with its reuse record; anything else ran
// twice. The Host and the package apply the full rule before the merge.
function pairedRegressions(source: Row, merge: Row) {
  const reuse = merge.reuse ?? source.reuse;
  return reuse
    ? Boolean(source.tree) && source.tree === merge.tree
    : source.operation_id !== merge.operation_id;
}

/** The same opinion the Host forms for this packet, for a decision whose record
 * does not carry one yet. */
export function packetOpinion(
  review: ReturnType<typeof deliveryReview>,
  packet: Row | undefined,
): AcceptanceOpinion | undefined {
  if (!packet) return undefined;
  const opinion = packet.product_acceptance;
  const approved = packet.review?.approve === true;
  const product =
    opinion?.recommendation === "ready" ||
    opinion?.recommendation === "needs_attention";
  const criteria: AcceptanceOpinion["criteria"] = [
    {
      id: "review",
      title: "独立代码评审",
      verdict: approved ? "passed" : "failed",
      evidence: [packet.review?.summary ?? ""],
    },
    ...review.rows.map((row, index) => ({
      id: index ? "merge_regression" : "source_regression",
      title: row.label + "回归",
      verdict: row.valid ? ("passed" as const) : ("failed" as const),
      evidence: [row.text],
    })),
    {
      id: "product_acceptance",
      title: "产品验收意见",
      verdict: product ? "passed" : "failed",
      evidence: [opinion?.summary ?? "缺少产品意见"],
    },
  ];
  const blocking = criteria
    .filter((row) => row.verdict !== "passed")
    .map((row) => ({
      id: row.id,
      reason: row.title + "：" + row.evidence.join("；"),
    }));
  const conclusion = blocking.length
    ? "reject"
    : review.issues.length
      ? "needs_decision"
      : "accept";
  return {
    decision_point: "approval",
    conclusion,
    criteria,
    blocking,
    deferred: [],
    reasons: blocking.length
      ? blocking.map((row) => row.reason)
      : review.issues.length
        ? review.issues.map((issue) => "产品意见待关注：" + issue)
        : ["代码评审和两份回归均通过"],
  };
}

export function deliveryReview(
  outputId: string,
  detail: Row | undefined,
  pending: boolean,
  reasons: string[] = [],
) {
  const packet =
    outputId && detail?.record?.id === outputId && !detail.record.historical
      ? detail.output?.value?.inputs
      : undefined;
  const candidate = packet?.publication?.revision;
  const opinion = packet?.product_acceptance;
  const issues: string[] = Array.isArray(opinion?.open_issues)
    ? opinion.open_issues.filter(
        (risk: unknown) => typeof risk === "string" && risk.trim(),
      )
    : [];
  const rows = [
    check(
      "源分支",
      packet?.publication?.source_revision,
      packet?.source_regression,
    ),
    check("合入候选", candidate, packet?.merge_regression),
  ];
  const valid =
    pending &&
    rows.every((row) => row.valid) &&
    packet.review?.approve === true &&
    pairedRegressions(packet.source_regression, packet.merge_regression) &&
    packet.source_regression.execution?.recipe_digest ===
      packet.merge_regression.execution?.recipe_digest &&
    Boolean(packet.source_regression.skipped) ===
      Boolean(packet.merge_regression.skipped) &&
    issues.length === opinion?.open_issues?.length &&
    (opinion?.recommendation === "ready" ||
      (opinion?.recommendation === "needs_attention" && issues.length > 0)) &&
    issues.every((_, index) => reasons[index]?.trim());
  const signed =
    valid && issues.length
      ? issues.map((issue, index) => ({
          candidate,
          issue,
          decision: "accept_risk",
          reason: reasons[index].trim(),
        }))
      : undefined;
  return {
    rows,
    issues,
    valid,
    signed,
    recommendation: opinion?.recommendation,
  };
}

export const preflightWorkflow =
  "software-development.project-test-preflight:2";

export function preflightReview(
  view: Row,
  tests: Row,
  revision: string,
  installations: Row[] = [],
) {
  const run = view.record.data;
  if (run.status === "cancelled") return "本次预检已结束，未取得通过回执。";
  if (
    run.workflow_ref !== preflightWorkflow ||
    run.inputs?.repository?.revision !== revision ||
    !tests.regression ||
    JSON.stringify(run.inputs?.test_configuration) !== JSON.stringify(tests)
  )
    return "提交或测试配方不匹配，请刷新项目设置并重新预检。";
  const step = run.steps.find((row: Row) => row.step === "regression");
  const output = view.outputs?.[step?.outputs?.result];
  const receipt = output?.value;
  if (run.status !== "completed") {
    const failed = run.steps.find(
      (row: Row) => row.failure || row.status === "failed",
    );
    if (!failed && run.status !== "blocked") return "预检进行中…";
    const diagnostic =
      failed?.failure?.message ||
      failed?.error ||
      receipt?.failure_type ||
      "未取得有效回执";
    const repair =
      failed?.step === "workspace"
        ? "请刷新仓库并核对已登记提交。"
        : receipt?.failure_type === "assertion"
          ? "请修复失败用例。"
          : "请检查执行镜像、运行器和离线依赖准备。";
    return "预检未通过 · " + diagnostic + "。" + repair;
  }
  const evidence = check("项目回归", revision, receipt);
  if (
    !evidence.valid ||
    receipt.skipped ||
    output.execution_id !== step.id ||
    output.provenance?.kind !== "platform" ||
    output.provenance.tool !== "tests.project" ||
    !step.tool_call_id ||
    output.provenance.call_id !== step.tool_call_id ||
    receipt.operation_id !== step.tool_call_id
  )
    return "缺少本次项目回归的完整平台回执，请重新预检。";
  const { image, ...executed } = receipt.recipe;
  const { image: requested, ...configured } = tests.regression;
  if (JSON.stringify(executed) !== JSON.stringify(configured))
    return "回执与保存的回归配方不匹配，请重新预检。";
  if (
    (requested && requested !== image) ||
    !installations.some((row) => row.artifact?.image_id === image)
  )
    return "当前执行镜像与预检不符，请准备镜像并重新预检。";
  return evidence.text + " · 镜像 " + image.slice(7, 19);
}
