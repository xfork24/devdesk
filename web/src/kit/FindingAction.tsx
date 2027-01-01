import { useContext, useState } from "react";
import { ActionButton, ActionForm } from "../sdk/ActionFeedback";
import { DomainProvider } from "../sdk/context";
import {
  SETTINGS_FINDING,
  SETTINGS_PROJECT,
  acceptingPolicy,
  nextLabels,
  useFinding,
  type FindingProps,
  type NextStep,
  type SendDecision,
} from "./finding-state";
import { Judge } from "./FindingDetails";
import type { Row } from "../sdk/rpc-types";
import { AgentWait } from "./AgentWait";
import { useReading } from "./reading-state";

type ActionProps = FindingProps & { send: SendDecision };

/** Hands one finding over to the project that holds the source. That project accepts the
 * issue and names its request, then this finding remembers the request. */
function HandOver({
  request,
  projectId,
  finding,
  send,
  sources,
}: ActionProps & { sources?: Row }) {
  const [error, setError] = useState("");
  const detail = useFinding({ request, projectId, finding });
  const source: Row | undefined = sources?.[finding.data.category];
  const target: string = source?.project_id || "";
  const receiver = useReading(
    request,
    "query.workflow_improvement",
    { project_id: target, view: "receiver" },
    Boolean(target),
  );
  const issue = detail.value?.repair;
  // A member that was corrected or has a repair of its own is told about, not handed over.
  const along: number = (issue?.issue.members || []).filter(
    ({ status }: Row) => status === "classified",
  ).length;
  async function confirm() {
    setError("");
    try {
      const policy = await acceptingPolicy(request, target, receiver.value);
      const receipt = await request("workflow.improvement.experience", {
        project_id: target,
        command_id: crypto.randomUUID(),
        target: policy.policy_id,
        expected_revision: policy.revision,
        payload: { repair: issue },
      });
      await send(finding, {
        action: "hand_over",
        project_id: target,
        request_id: receipt.request_id,
        // What the project accepted first, also when the issue moved on since.
        digest: receipt.digest,
      });
    } catch (failure) {
      setError(String(failure));
    }
  }
  const problem =
    error || detail.error || receiver.error || receiver.value?.reason;
  return (
    <>
      {!source && <p role="status">正在查找源码项目…</p>}
      {source?.reason && <p role="alert">{source.reason}</p>}
      {receiver.value?.title && (
        <p>
          接收项目：<strong>{receiver.value.title}</strong>（
          {source?.repository}）
        </p>
      )}
      <AgentWait wait={receiver.value?.wait}>
        可以先转交，管家会等到可用后再开始，不会换用其他模型。
      </AgentWait>
      <p>
        对方项目只收到脱敏后的问题说明和证据，改好源码后交付到分支为止。合并、发布和重启仍由您决定。
      </p>
      {receiver.value?.selection_ref && !receiver.value.ready && (
        <p>
          确认后将按接收项目配置 v
          {String(receiver.value.selection_ref).split(":").pop()}{" "}
          授权处理后续转交。
        </p>
      )}
      {along > 0 && (
        <p>
          同一根因的另外 {along}{" "}
          条问题会一起转交，以后一起上线、结束或重新打开。
        </p>
      )}
      {issue && (
        <details>
          <summary>核对转交内容</summary>
          <pre>{JSON.stringify(issue.issue, null, 2)}</pre>
        </details>
      )}
      {problem && <p role="alert">{problem}</p>}
      <ActionButton
        type="button"
        className="primary"
        disabled={!issue || !receiver.value || Boolean(receiver.value.reason)}
        onClick={confirm}
      >
        确认转交
      </ActionButton>
    </>
  );
}

/** A draft worded by the diagnosis. It is kept, and offered to the agent, only as a person words it. */
function Learn({ request, projectId, finding, send }: ActionProps) {
  const detail = useFinding({ request, projectId, finding });
  const draft = detail.value?.lesson;
  if (detail.error) return <p role="alert">{detail.error}</p>;
  if (!draft) return <p role="status">正在读取草稿…</p>;
  if (draft.reason) return <p role="status">{draft.reason}</p>;
  return (
    <ActionForm
      className="form-grid"
      onSubmit={(event) => {
        event.preventDefault();
        const form = new FormData(event.currentTarget);
        void send(finding, {
          action: "learn",
          title: String(form.get("title")).trim(),
          lesson: String(form.get("lesson")).trim(),
        });
      }}
    >
      {finding.data.lesson_blocked && (
        <p role="status">没有自动启用：{finding.data.lesson_blocked}</p>
      )}
      <p>
        确认后，{draft.agent_ref}{" "}
        在本项目的同类任务里会读到它。这里只写做法，业务验收规则请写进需求。
      </p>
      <label>
        标题
        <input required name="title" defaultValue={draft.title} />
      </label>
      <label>
        教训
        <textarea required name="lesson" defaultValue={draft.lesson} />
      </label>
      <ActionButton type="submit" className="primary">
        确认启用
      </ActionButton>
    </ActionForm>
  );
}

/** The repair is in use from now on: the observer watches whether the trouble returns. */
export function Deployed({
  finding,
  send,
}: Pick<ActionProps, "finding" | "send">) {
  return (
    <ActionForm
      className="actions"
      onSubmit={(event) => {
        event.preventDefault();
        const form = new FormData(event.currentTarget);
        void send(finding, {
          action: "deployed",
          version: String(form.get("version")).trim(),
        });
      }}
    >
      <label>
        修复所在的版本或提交
        <input required name="version" maxLength={256} />
      </label>
      <ActionButton type="submit" className="primary">
        开始观察是否复发
      </ActionButton>
    </ActionForm>
  );
}

/** The button for the next step. Handing over writes to two projects, which may belong to
 * different packages. Only the settings of the workbench can do that, so any other page
 * leads there. */
export function NextStepButton({
  step,
  open,
  projectId,
  finding,
  send,
  crossProject,
  onToggle,
}: Pick<ActionProps, "projectId" | "finding" | "send"> & {
  step: NextStep;
  crossProject?: boolean;
  open: boolean;
  onToggle: () => void;
}) {
  const domain = useContext(DomainProvider);
  if (step === "hand_over" && !crossProject) {
    const params = {
      [SETTINGS_PROJECT]: projectId,
      [SETTINGS_FINDING]: finding.id,
    };
    const label = "到“设置”里转交修复";
    return domain ? (
      <ActionButton
        type="button"
        onClick={() => domain.navigate({ view: "settings", params })}
      >
        {label}
      </ActionButton>
    ) : (
      <a href={`/?${new URLSearchParams({ view: "settings", ...params })}`}>
        {label}
      </a>
    );
  }
  if (step === "dismiss")
    return (
      <ActionButton
        type="button"
        onClick={() =>
          void send(finding, {
            action: "judge",
            category: "external",
            disposition: "none",
            reason: "外部原因，已由人处理",
          })
        }
      >
        {nextLabels.dismiss}
      </ActionButton>
    );
  return (
    <ActionButton
      type="button"
      className="primary"
      aria-expanded={open}
      onClick={onToggle}
    >
      {nextLabels[step]}
    </ActionButton>
  );
}

export function NextStepForm({
  step,
  sources,
  ...props
}: ActionProps & { step: NextStep; sources?: Row }) {
  if (step === "hand_over") return <HandOver {...props} sources={sources} />;
  if (step === "learn") return <Learn {...props} />;
  if (step === "deployed") return <Deployed {...props} />;
  return <Judge {...props} />;
}
