import {
  useCallback,
  useEffect,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
} from "react";
import { ActionButton } from "../sdk/ActionFeedback";
import type { DelegationReadiness, DelegationRequest } from "../sdk/context";
import { displayText } from "../sdk/display-text";
import type { Request } from "../sdk/rpc-types";
import {
  authorizationNeeded,
  authorizeDelegation,
  delegationGaps,
  grantable,
  planFor,
  type PreflightItem,
} from "./delegation-authorization";

type Receipt = { passed: boolean; items: PreflightItem[] };

/** Shows what the Host still misses for a request, and lets the submitter choose
 * the developing project and authorize it once. A request nobody will attend
 * needs that before it is submitted; for the others it only saves a stop later.
 * It belongs to the main workbench: a domain page may ask for it but never
 * answers it. */
export function DelegationReadinessDialog({
  request,
  projectId,
  domainId,
  epoch,
  target,
  close,
}: {
  request: Request;
  projectId: string;
  domainId: string;
  epoch: number;
  target: DelegationRequest;
  close: (readiness: DelegationReadiness) => void;
}) {
  const dialog = useRef<HTMLDialogElement>(null);
  const [receipt, setReceipt] = useState<Receipt>();
  const [choice, setChoice] = useState("");
  const [step, setStep] = useState("");
  const [busy, setBusy] = useState(true);
  const [error, setError] = useState("");
  useLayoutEffect(() => {
    const element = dialog.current!;
    element.showModal();
    return () => element.close();
  }, []);
  const check = useCallback(async () => {
    setReceipt(
      await request("domain.preflight", {
        project_id: projectId,
        domain_id: domainId,
        epoch,
        entity_id: `authorization:${target.service}`,
        command_id: crypto.randomUUID(),
        service: target.service,
        version: target.version,
        input: target.input,
      }),
    );
  }, [request, projectId, domainId, epoch, target]);
  const run = useCallback(async (action: () => Promise<unknown>) => {
    setBusy(true);
    setError("");
    try {
      await action();
    } catch (failure) {
      setError(failure instanceof Error ? failure.message : String(failure));
    } finally {
      setStep("");
      setBusy(false);
    }
  }, []);
  useEffect(() => {
    void run(check);
  }, [run, check]);

  const gaps = useMemo(
    () => delegationGaps(projectId, receipt?.items ?? []),
    [projectId, receipt],
  );
  const needed = authorizationNeeded(gaps);
  const silent = target.input.approval_mode === "silent";
  const title = silent ? "静默申请的研发授权" : "研发授权";
  const settled = receipt?.passed === true && !needed;
  const finish = () =>
    close({
      ready: receipt?.passed === true,
      authorized: receipt !== undefined && !needed,
    });
  const only = gaps.candidates.length === 1 ? gaps.candidates[0].id : "";
  const destination = gaps.fixed || choice || only;
  const authorize = () =>
    run(async () => {
      await authorizeDelegation(request, planFor(gaps, destination), setStep);
      setStep("正在重新检查…");
      await check();
    });
  return (
    <dialog
      ref={dialog}
      aria-label={title}
      onCancel={(event) => {
        event.preventDefault();
        if (!busy) finish();
      }}
    >
      <h3>{title}</h3>
      <p className="muted">
        {silent
          ? "静默申请没有人在流程中补授权，提交前由你选定研发项目并一次授权。"
          : "现在选定研发项目并一次授权，流程用到这些服务时就不用停下等待。也可以先提交，以后再授权。"}
        授权只用于本项目，可以在项目设置中撤销。
      </p>
      {settled ? <p role="status">受理前检查全部通过。</p> : null}
      {needed ? (
        <section aria-label="需要授权">
          <ul>
            {receipt?.items.filter(grantable).map((item) => (
              <li key={`${item.id}:${item.detail}`}>
                {displayText(`${item.title}：${item.detail}`)}
              </li>
            ))}
          </ul>
          {gaps.candidates.length ? (
            <label>
              研发项目
              <select
                value={destination}
                disabled={busy || !!gaps.fixed}
                onChange={(event) => setChoice(event.target.value)}
              >
                {destination ? null : <option value="">请选择</option>}
                {gaps.candidates.map((project) => (
                  <option key={project.id} value={project.id}>
                    {displayText(project.title)}
                  </option>
                ))}
              </select>
            </label>
          ) : (
            <p role="alert">
              还没有可以承接的研发项目，请先创建并保存它的配置。
            </p>
          )}
        </section>
      ) : null}
      {gaps.others.length ? (
        <section aria-label="其他缺项">
          <p>下面几项不是授权，补齐后重新检查。</p>
          <ul>
            {gaps.others.map((item) => (
              <li key={`${item.id}:${item.detail}`}>
                {displayText(
                  `${item.title}：${item.detail}。处理办法：${item.fix ?? ""}`,
                )}
              </li>
            ))}
          </ul>
        </section>
      ) : null}
      {busy ? <p role="status">{step || "正在检查…"}</p> : null}
      {error ? (
        <p role="alert" className="error">
          {displayText(error)}
        </p>
      ) : null}
      <div className="actions">
        {needed ? (
          <ActionButton
            type="button"
            disabled={busy || !destination}
            onClick={authorize}
          >
            授权并重新检查
          </ActionButton>
        ) : null}
        {settled ? null : (
          <button type="button" disabled={busy} onClick={() => run(check)}>
            重新检查
          </button>
        )}
        <button type="button" disabled={busy} onClick={finish}>
          {settled ? "完成" : "关闭"}
        </button>
      </div>
    </dialog>
  );
}
