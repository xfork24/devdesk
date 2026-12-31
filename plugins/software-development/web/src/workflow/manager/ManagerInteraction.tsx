import { type Request, type Row, displayText } from "@devdesk/web-sdk";

import { DecisionForm } from "./DecisionForm";
import { materialTitle } from "@devdesk/web-kit";
import { useState } from "react";

import { githubRevisionLinks } from "./github-revision-links";
import { ManagerDisclosure } from "./ManagerDisclosure";
import {
  DecisionAuthor,
  DecisionOpinion,
  MarkdownPreview,
} from "@devdesk/web-kit";
import { ReadingLink, WorkflowMaterialLink } from "@devdesk/web-kit";

export type WaitingStep = {
  instance_id: string;
  execution_id: string;
  owner_id?: string;
  feature_id?: string;
  task_id?: string;
};
type Props = {
  interaction: Row;
  stepOutputs?: Record<string, string>;
  basis?: string;
  projectId: string;
  ownerId: string;
  status?: string;
  busy: boolean;
  delivery?: { request: Request; outputId: string };
  onDecide?: (
    approved: boolean,
    reason: string,
    acknowledgements?: Row[],
  ) => Promise<void>;
  requireReason?: boolean;
  awaitingInput?: boolean;
  /** Shown under the row that names it, so it needs no heading and no fold of its own. */
  expanded?: boolean;
  /** The step a settled request decided. Its execution leads to the material that was judged. */
  decided?: { instance_id: string; execution_id?: string };
  /** The step a pending request waits on. Its card replaces the step's entry among the
   * blockers, so the way to the step in its flow is here. */
  waitingStep?: WaitingStep;
  feedback?: { id: string; input: string }[];
  /** Who decided a settled request: the actor of its stored confirmation. */
  decidedBy?: Row;
};

function ManagerMarkdown({ text }: { text: string }) {
  return <MarkdownPreview text={text} remarkPlugins={[githubRevisionLinks]} />;
}

export function ManagerInteraction({
  interaction: latestInteraction,
  delivery,
  stepOutputs,
  basis,
  projectId,
  ownerId,
  status: latestStatus,
  busy,
  onDecide: latestDecide,
  requireReason = false,
  awaitingInput = false,
  expanded = false,
  feedback = [],
  decidedBy,
  decided,
  waitingStep,
}: Props) {
  const delegated = decidedBy?.kind === "delegate";
  const [original, setOriginal] = useState<{
    interaction: Row;
    stepOutputs?: Props["stepOutputs"];
    decide: Props["onDecide"];
    basis?: string;
  }>();
  const settled = ["approved", "rejected", "withdrawn"].includes(
    latestStatus || "",
  );
  const interaction = settled
    ? latestInteraction
    : original?.interaction || latestInteraction;
  const outputIds = Object.values(
    (settled ? stepOutputs : original ? original.stepOutputs : stepOutputs) ??
      {},
  );
  const onDecide = original?.decide || latestDecide;
  const status =
    !settled && original && original.basis !== basis ? "stale" : latestStatus;
  const capture = () => {
    if (!original)
      setOriginal({
        interaction: structuredClone(latestInteraction),
        stepOutputs,
        decide: latestDecide,
        basis,
      });
  };

  const ready = Boolean(
    interaction.title &&
    interaction.requested_action &&
    Array.isArray(interaction.materials) &&
    Array.isArray(interaction.evidence),
  );
  const materials: Row[] = interaction.materials || [];
  const body = (
    <div className="sd-manager-disclosure-body">
      {interaction.source_label && (
        <p className="muted">
          所属流程与步骤：{displayText(interaction.source_label)}
        </p>
      )}
      {!settled && waitingStep && (
        <p>
          <ReadingLink
            detail="overview"
            projectId={projectId}
            ownerId={waitingStep.owner_id || ownerId}
            target={{
              instance_id: waitingStep.instance_id,
              execution_id: waitingStep.execution_id,
              feature_id: waitingStep.feature_id,
              task_id: waitingStep.task_id,
            }}
          >
            查看流程阻塞点
          </ReadingLink>
        </p>
      )}
      <ManagerMarkdown text={interaction.background || ""} />
      {typeof interaction.supplemental_input === "string" && (
        <details>
          <summary>拟转交的补充输入（原文）</summary>
          <p className="sd-manager-feedback-text">
            {interaction.supplemental_input}
          </p>
        </details>
      )}
      {feedback.length > 0 && (
        <section aria-label="用户反馈">
          <h5>用户反馈</h5>
          {feedback.map((reply) => (
            <p key={reply.id} className="sd-manager-feedback-text">
              {reply.input}
            </p>
          ))}
        </section>
      )}
      {decidedBy && (
        <p>
          <DecisionAuthor by={decidedBy} />
        </p>
      )}
      {settled && interaction.acceptance_opinion && (
        <DecisionOpinion opinion={interaction.acceptance_opinion} />
      )}
      {interaction.signed_reason ? (
        <>
          <h5>{delegated ? "主管受托决定的理由" : "用户签署意见"}</h5>
          <ManagerMarkdown text={interaction.signed_reason} />
        </>
      ) : null}
      {(interaction.rework_budgets || []).map((budget: Row) => (
        <p key={budget.id}>
          业务返工：{budget.used} / {budget.limit}，剩余 {budget.remaining} 次
          {budget.remaining === 0 ? " · 额度耗尽" : ""}
        </p>
      ))}
      {(!settled || interaction.requested_action) && (
        <>
          <h5>{settled ? "当时请求的决定" : "需要你做什么"}</h5>
          <ManagerMarkdown
            text={
              interaction.requested_action ||
              "请等待团队主管补齐本次说明和材料。"
            }
          />
        </>
      )}
      {settled && decided?.execution_id && !materials.length && (
        <p>
          <ReadingLink
            detail="records"
            projectId={projectId}
            ownerId={ownerId}
            target={{
              instance_id: decided.instance_id,
              execution_id: decided.execution_id,
            }}
          >
            查看这一步的执行记录与材料
          </ReadingLink>
        </p>
      )}
      {(!settled || materials.length > 0) && <h5>相关材料</h5>}
      {materials.length ? (
        <ul>
          {materials.map((reference, index) => (
            <li key={reference.output_id || index}>
              {reference.output_id ? (
                <WorkflowMaterialLink
                  direction={
                    outputIds.includes(reference.output_id) ? "output" : "input"
                  }
                  name={materialTitle(reference.label, reference.step_name)}
                  projectId={projectId}
                  ownerId={reference.owner_id || ownerId}
                  target={{
                    instance_id: reference.instance_id,
                    execution_id: reference.execution_id,
                    output_id: reference.output_id,
                  }}
                />
              ) : (
                <strong>{displayText(reference.label)}</strong>
              )}
              <p>{displayText(reference.purpose)}</p>
              <p>
                {reference.session_id && (
                  <>
                    <ReadingLink
                      detail="context"
                      projectId={projectId}
                      ownerId={reference.owner_id || ownerId}
                      target={{
                        instance_id: reference.instance_id,
                        execution_id: reference.execution_id,
                        session_id: reference.session_id,
                        turn_id: reference.turn_id,
                      }}
                    >
                      {displayText(
                        materialTitle(reference.label, reference.step_name),
                      )}{" "}
                      · 上下文
                    </ReadingLink>{" "}
                  </>
                )}
                <ReadingLink
                  detail="records"
                  projectId={projectId}
                  ownerId={reference.owner_id || ownerId}
                  target={{
                    instance_id: reference.instance_id,
                    execution_id: reference.execution_id,
                  }}
                >
                  {displayText(
                    materialTitle(reference.label, reference.step_name),
                  )}{" "}
                  · 执行记录
                </ReadingLink>
              </p>
            </li>
          ))}
        </ul>
      ) : settled ? null : (
        <p className="muted">本次事项暂无已封存材料，具体原因见经理说明。</p>
      )}
      {(!settled || interaction.review_summary) && (
        <>
          <h5>初审与验证结果</h5>
          <ManagerMarkdown text={interaction.review_summary || "尚未记录"} />
        </>
      )}
      {!!interaction.issues && (
        <>
          <h5>待解决问题</h5>
          <ManagerMarkdown text={interaction.issues} />
        </>
      )}
      {!!interaction.recommendation && (
        <>
          <h5>团队主管建议</h5>
          <ManagerMarkdown text={interaction.recommendation} />
        </>
      )}
      {onDecide && (
        <DecisionForm
          key={delivery?.outputId}
          active={status === "pending"}
          opinion={interaction.acceptance_opinion}
          title={`确认：${displayText(interaction.title || "当前事项")}`}
          disabled={busy || !ready}
          canReject
          {...{
            projectId,
            ownerId,
            delivery,
            capture,
            requireReason,
            onDecide,
          }}
        />
      )}
      {(interaction.completed_work || !!interaction.evidence?.length) && (
        <details className="sd-manager-basis">
          <summary>执行过程与依据</summary>
          {interaction.completed_work && (
            <>
              <h5>团队主管已做的工作</h5>
              <ManagerMarkdown text={interaction.completed_work} />
            </>
          )}
          {!!interaction.evidence?.length && (
            <>
              <h5>上下文与执行依据</h5>
              <ul>
                {(interaction.evidence as Row[]).map((reference, index) => (
                  <li key={reference.execution_id + ":" + index}>
                    {!reference.output_id && (
                      <strong>{displayText(reference.label)}</strong>
                    )}
                    <p>{displayText(reference.purpose)}</p>
                    {reference.output_id && (
                      <WorkflowMaterialLink
                        direction={
                          outputIds.includes(reference.output_id)
                            ? "output"
                            : "input"
                        }
                        name={materialTitle(
                          reference.label,
                          reference.step_name,
                        )}
                        projectId={projectId}
                        ownerId={reference.owner_id || ownerId}
                        target={{
                          instance_id: reference.instance_id,
                          execution_id: reference.execution_id,
                          output_id: reference.output_id,
                        }}
                      />
                    )}{" "}
                    {reference.session_id && (
                      <ReadingLink
                        detail="context"
                        projectId={projectId}
                        ownerId={reference.owner_id || ownerId}
                        target={{
                          instance_id: reference.instance_id,
                          execution_id: reference.execution_id,
                          session_id: reference.session_id,
                          turn_id: reference.turn_id,
                        }}
                      >
                        查看上下文
                      </ReadingLink>
                    )}{" "}
                    <ReadingLink
                      detail="records"
                      projectId={projectId}
                      ownerId={reference.owner_id || ownerId}
                      target={{
                        instance_id: reference.instance_id,
                        execution_id: reference.execution_id,
                      }}
                    >
                      查看执行记录
                    </ReadingLink>
                  </li>
                ))}
              </ul>
            </>
          )}
        </details>
      )}
      {status === "stale" && (
        <p role="status">
          本次材料或计划已变化，请等待团队主管准备新的确认事项。
        </p>
      )}
      {status === "approved" && !delegated && (
        <p role="status">你已确认本轮事项，团队主管将依据决定继续处理。</p>
      )}
      {status === "rejected" && (
        <p role="status">你已退回本轮事项，团队主管将依据意见继续处理。</p>
      )}
    </div>
  );
  if (expanded)
    return (
      <article
        className="sd-manager-interaction"
        aria-label={displayText(interaction.title || "待决定的操作")}
      >
        {body}
      </article>
    );
  return (
    <article
      className="sd-manager-interaction"
      aria-label={displayText(interaction.title || "待决定的操作")}
    >
      {!settled && original && original.basis !== basis && (
        <p role="status">
          事项已变化，原意见和依据已保留。
          <button onClick={() => setOriginal(undefined)}>
            使用当前事项重新确认
          </button>
        </p>
      )}
      <ManagerDisclosure
        className="sd-manager-disclosure"
        open={status === "pending" || awaitingInput}
      >
        <summary>
          <strong>
            {displayText(interaction.title || "此历史请求尚未记录完整材料说明")}
          </strong>
          <span className="sd-manager-interaction-status">
            {displayText(
              awaitingInput
                ? "待补充信息"
                : (
                    {
                      pending: interaction.exception
                        ? "待用户 Approve"
                        : "待确认",
                      approved: interaction.exception
                        ? "评审未通过，用户已例外批准"
                        : "已确认",
                      rejected: "已退回",
                      withdrawn: "已撤回额外确认",
                      stale: "已过期",
                    } as Record<string, string>
                  )[status || ""] || (feedback.length ? "已反馈" : "说明"),
            )}
          </span>
        </summary>
        {body}
      </ManagerDisclosure>
    </article>
  );
}
