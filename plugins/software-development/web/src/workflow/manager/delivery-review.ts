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
    const waiver = receipt.waiver;
    return receipt.waived &&
      waiver?.mode === "exploration" &&
      waiver.reason &&
      waiver.authorization?.subject_id &&
      waiver.authorization.project_id &&
      waiver.authorization.command_id &&
      receipt.reason === "exploration" &&
      receipt.counts?.tests === 0 &&
      receipt.exit_code === null &&
      receipt.execution === null
      ? row(
          `已豁免 · ${waiver.reason} · ${waiver.authorization.subject_id}`,
          true,
        )
      : row("已跳过，不能证明通过");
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
    packet.source_regression.operation_id !==
      packet.merge_regression.operation_id &&
    packet.source_regression.execution?.recipe_digest ===
      packet.merge_regression.execution?.recipe_digest &&
    JSON.stringify(packet.source_regression.waiver) ===
      JSON.stringify(packet.merge_regression.waiver) &&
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
