import { useContext, useState } from "react";
import { DomainProvider } from "../sdk/context";
import { ActionButton } from "../sdk/ActionFeedback";
import type { Request } from "../sdk/rpc-types";
import { useReading } from "./reading-state";
import type { ImprovementPreferences } from "./improvement-preferences";

/** Saving a receiver is an operator decision. No browser job drives the queue. */
export function SourceRepairGrant({
  request,
  projectId,
  preferences,
  revision,
  reload,
}: {
  request: Request;
  projectId: string;
  preferences: ImprovementPreferences;
  revision: number;
  reload: () => void;
}) {
  const domain = useContext(DomainProvider);
  const allowed =
    preferences.allowed &&
    (!domain?.isolated ||
      domain.canRequest?.("workflow.improvement.configure"));
  const { value, error } = useReading(
    request,
    "query.workflow_improvement",
    { project_id: projectId, view: "receiver" },
    !!allowed,
    revision,
  );
  const [confirm, setConfirm] = useState("");
  const [renew, setRenew] = useState(false);
  const [busy, setBusy] = useState(false);
  const [failure, setFailure] = useState("");
  const active = !!value?.auto_route;
  const stale = active && !value?.ready;
  const policy = stale && !renew ? value?.disable_policy : value?.policy;
  const reason =
    !preferences.data?.observe || !preferences.data?.diagnose
      ? "自动观察与诊断须同时启用"
      : value?.orchestration !== "agent-auto"
        ? "项目尚未采用 Agent 全自动调度"
        : "";
  if (!allowed || (!policy && !error && !active)) return null;
  const signature = JSON.stringify([
    projectId,
    value?.revision,
    value?.selection_ref,
    active,
    stale,
  ]);
  async function save() {
    if (!value || busy || signature !== confirm) return;
    setBusy(true);
    setFailure("");
    try {
      await request("workflow.improvement.configure", {
        project_id: projectId,
        target: projectId,
        command_id: crypto.randomUUID(),
        expected_revision: value.revision,
        payload:
          !renew && (stale || (active && value.source_scope))
            ? policy
            : {
                ...policy,
                selection_ref: value.selection_ref,
                matching: { ...policy.matching, auto_route: renew || !active },
              },
      });
    } catch (e) {
      setFailure(String(e));
    } finally {
      setBusy(false);
      setConfirm("");
      setRenew(false);
      reload();
    }
  }
  return (
    <details className="improvement-receiver">
      <summary>
        本项目源码自动立项 ·{" "}
        {active
          ? value?.ready && !reason
            ? "已授权"
            : "等待配置核对"
          : "未授权"}
      </summary>
      {(failure || error || value?.reason) && (
        <p role="alert">{failure || error || value?.reason}</p>
      )}
      {policy && (
        <>
          <p>
            仅当本项目维护对应源码时授权。新发现的平台或流程问题经诊断后交给本项目研发，包括同一
            Host
            上其他项目发现、源码在本项目的问题。已有匹配策略优先，工程审批仍需逐项确认。
          </p>
          <p>
            项目 {value?.title} · {policy.platform.delivery_workflow_ref} ·{" "}
            {value?.release_configured
              ? "已配置独立发布委托"
              : "仅研发交付，未配置 Host 发布"}
          </p>
          {value?.source_scope && (
            <p>
              {value.rpc_discovery
                ? "本授权核对已注册工具和主管 RPC 的目录契约。"
                : "本授权仅用于已注册工具的目录验证。"}
              撤销后停止源码接收与自动立项。
            </p>
          )}
          {reason && <p role="status">{reason}</p>}
          {signature === confirm ? (
            <>
              <p>
                {renew
                  ? "目前配置与已授权版本不符。确认后按当前配置重新授权，此前积压的问题不会自动立项。"
                  : active
                    ? stale
                      ? "目前配置与已授权版本不符。撤销时停用原接收策略，包括人工转交，不自动授权新配置。"
                      : "撤销本项目自动立项，未完成的请求将重新核对授权。"
                    : "确认本项目存放平台和流程源码，允许按当前配置自动登记本项目和同一 Host 其他项目的新问题，并派发研发任务。"}
              </p>
              <ActionButton
                disabled={busy || ((renew || !active) && !!reason)}
                onClick={save}
              >
                {active && !renew ? "确认撤销" : "确认授权"}
              </ActionButton>
              <ActionButton
                disabled={busy}
                onClick={() => {
                  setConfirm("");
                  setRenew(false);
                }}
              >
                取消
              </ActionButton>
            </>
          ) : (
            <>
              {stale && value?.policy && (
                <ActionButton
                  disabled={busy || !!reason}
                  onClick={() => {
                    setRenew(true);
                    setConfirm(signature);
                  }}
                >
                  按当前配置重新授权
                </ActionButton>
              )}
              <ActionButton
                disabled={busy || (!active && !!reason)}
                onClick={() => setConfirm(signature)}
              >
                {active ? "撤销自动立项" : "授权自动立项"}
              </ActionButton>
            </>
          )}
        </>
      )}
    </details>
  );
}
