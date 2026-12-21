import { useEffect, useState } from "react";
import { displayText } from "../sdk/display-text";
import { ActionButton } from "../sdk/ActionFeedback";
import { type Request } from "../sdk/rpc-types";

export type DelegationCandidate = {
  id: string;
  title: string;
  entry_ready?: boolean;
  entry_expected_revision?: number;
  entry_existing_sources?: string[];
  entry_type_ref?: string;
  entry_workflow_ref?: string;
};

export type ServiceDependencySpec = {
  service: string;
  version: number;
  /** `bound`, `missing`, or `stale` when a package was reinstalled since the binding was approved. */
  status?: "bound" | "missing" | "stale";
  /** The approved binding that a re-authorization replaces. */
  binding_id?: string | null;
  target_project_id?: string | null;
};

export type ServiceBindingSpec = {
  service: string;
  version: number;
  dependencies: ServiceDependencySpec[];
};

export type DelegationBlockDetails = {
  root: string;
  confirmation_id: string;
  grant_type: string;
  domain_id: string;
  domain_epoch: number;
  scope?: string;
  environment?: string;
  authorization_exists?: boolean;
  authorization_error?: string | null;
  entry_name?: string;
  entry_ready?: boolean;
  entry_expected_revision?: number;
  entry_existing_sources?: string[];
  entry_type_ref?: string;
  entry_workflow_ref?: string;
  /** The installed package that publishes the entry; resolved by the Host. */
  provider_domain?: string | null;
  suggested_destination?: string | null;
  locked_destination?: string | null;
  candidate_projects?: DelegationCandidate[];
  service_bindings?: ServiceBindingSpec[];
  /** Some approved binding names a package that was since reinstalled. */
  bindings_stale?: boolean;
};

type Props = {
  request: Request;
  projectId: string;
  reason?: string;
  details: DelegationBlockDetails;
  canRetry: boolean;
  disabled?: boolean;
  onAuthorized: () => Promise<void>;
  onRetry?: () => Promise<void>;
};

export function DelegationAuthorizationPanel({
  request,
  projectId,
  reason,
  details,
  canRetry,
  disabled = false,
  onAuthorized,
  onRetry,
}: Props) {
  const candidates = details.candidate_projects ?? [];
  const bindings = details.service_bindings ?? [];
  const authorizationExists = details.authorization_exists === true;
  const entryName = details.entry_name?.trim() || "sdk.domain-package.v2";
  const locked = details.locked_destination?.trim() || "";
  const boundDestination =
    bindings
      .flatMap((spec) => spec.dependencies)
      .find((dep) => dep.target_project_id)?.target_project_id ?? "";
  const defaultDestination =
    locked ||
    details.suggested_destination?.trim() ||
    boundDestination ||
    candidates[0]?.id ||
    "";

  const inSandbox = typeof window !== "undefined" && window.self !== window.top;
  const [destination, setDestination] = useState(defaultDestination);
  const [environment, setEnvironment] = useState(
    details.environment?.trim() || "managed",
  );
  const [autoBind, setAutoBind] = useState(!inSandbox && bindings.length > 0);
  const [submitting, setSubmitting] = useState(false);
  const [statusMessage, setStatusMessage] = useState("");
  const [error, setError] = useState("");

  useEffect(() => {
    if (locked) {
      setDestination(locked);
    } else if (!destination && defaultDestination) {
      setDestination(defaultDestination);
    }
  }, [locked, defaultDestination, destination]);

  const selectedCandidate = candidates.find((c) => c.id === destination.trim());
  const selectedEntryReady =
    selectedCandidate?.entry_ready ?? details.entry_ready ?? false;
  const selectedEntryExpectedRevision =
    selectedCandidate?.entry_expected_revision ??
    details.entry_expected_revision ??
    0;
  const selectedEntrySources =
    selectedCandidate?.entry_existing_sources ??
    details.entry_existing_sources ??
    [];
  const providerDomain = details.provider_domain ?? "";
  const providerLabel = providerDomain || "研发服务";
  const selectedEntryTypeRef =
    selectedCandidate?.entry_type_ref ?? details.entry_type_ref ?? "";
  const selectedEntryWorkflowRef =
    selectedCandidate?.entry_workflow_ref ?? details.entry_workflow_ref ?? "";
  const sandboxCrossProjectRequired =
    inSandbox && (!selectedEntryReady || bindings.length > 0);

  const bindingSummary = bindings
    .flatMap((spec) =>
      spec.dependencies.map(
        (dep) =>
          `${spec.service}:v${spec.version} → ${dep.service}:v${dep.version}`,
      ),
    )
    .join("、");

  async function handleSubmit() {
    const dest = destination.trim();
    const env = environment.trim();
    if (!dest) {
      setError("请选择或输入目标研发项目 ID。");
      return;
    }
    if (!authorizationExists && !env) {
      setError("请填写授权环境标识（默认 managed）。");
      return;
    }
    setSubmitting(true);
    setError("");
    setStatusMessage("");
    try {
      if (!inSandbox && autoBind && bindings.length > 0) {
        for (const spec of bindings) {
          for (const dep of spec.dependencies) {
            setStatusMessage(
              `正在配置服务绑定 ${spec.service}:v${spec.version} → ${dep.service}:v${dep.version}…`,
            );
            await request("service.bind", {
              service: spec.service,
              version: spec.version,
              project_id: projectId,
              enabled: true,
              target_project_id: dest,
              target_service: dep.service,
              target_version: dep.version,
              // Re-authorizing replaces the approved binding by its id.
              ...(dep.binding_id
                ? { expected_binding_id: dep.binding_id }
                : {}),
            });
          }
        }
      }
      if (sandboxCrossProjectRequired) {
        throw new Error(
          "当前位于领域隔离视图（iframe），无法跨项目执行服务绑定或发布目标研发项目的接单入口。请在主工作台打开此工作流实例后一键完成。",
        );
      }
      if (!selectedEntryReady) {
        const mergedSources = Array.from(
          new Set([...selectedEntrySources, projectId]),
        );
        setStatusMessage(`正在目标研发项目发布委托接单入口（${entryName}）…`);
        await request("workflow.delegation.publish", {
          project_id: dest,
          expected_revision: selectedEntryExpectedRevision,
          entry: {
            name: entryName,
            type_ref: selectedEntryTypeRef,
            workflow_ref: selectedEntryWorkflowRef,
            sources: mergedSources,
            automatic: true,
            origin_field: "origin",
            result_ports: ["result"],
            // Both projects live on this Host, so both teams belong to this
            // operator: they reference each other's evidence as is.
            trust: "internal",
          },
        });
      }
      if (!authorizationExists) {
        setStatusMessage("正在登记研发委托授权…");
        await request("domain.entity.put", {
          project_id: projectId,
          epoch: details.domain_epoch,
          entity_id: details.confirmation_id,
          expected_revision: 0,
          command_id: `authorize-${details.confirmation_id}`,
          type_ref: details.grant_type,
          data: {
            root: details.root,
            confirmation: details.confirmation_id,
            destination: dest,
            environment: env,
            scope: details.scope || "synthetic_only",
            kind: "workflow.delegation.authorization",
          },
        });
      }
      if (canRetry && onRetry) {
        setStatusMessage("前置配置已完成，正在重新派发步骤…");
        await onRetry();
      } else {
        setStatusMessage("前置配置已完成，正在刷新步骤状态…");
        await onAuthorized();
      }
    } catch (err) {
      setError(String(err));
    } finally {
      setSubmitting(false);
    }
  }

  const actionsNeeded: string[] = [];
  const bindingsStale = details.bindings_stale === true;
  if (!inSandbox && autoBind && bindings.length > 0)
    actionsNeeded.push(bindingsStale ? "重新授权服务绑定" : "绑定服务");
  if (!selectedEntryReady) actionsNeeded.push("发布接单入口");
  if (!authorizationExists) actionsNeeded.push("登记授权");
  const actionPrefix =
    actionsNeeded.length > 0 ? `一键${actionsNeeded.join("、")}` : "完成配置";
  const actionLabel = canRetry ? `${actionPrefix}并重试此步骤` : actionPrefix;

  const heading = bindingsStale
    ? "软件开发包或领域接入包已重装，需要重新授权服务绑定"
    : authorizationExists
      ? "需要目标研发项目发布委托接单入口"
      : "需要项目负责人完成研发委托授权";

  return (
    <div
      className="workflow-step-approval workflow-step-inline-input"
      role="group"
      aria-label="研发委托授权"
    >
      <p>
        <strong>{displayText(heading)}</strong>
        {reason ? ` · ${displayText(reason)}` : ""}
      </p>
      {details.authorization_error ? (
        <p role="alert" className="error">
          {displayText(`已有授权校验失败：${details.authorization_error}`)}
        </p>
      ) : null}
      {sandboxCrossProjectRequired ? (
        <p role="note" className="muted">
          当前位于领域隔离视图（iframe），跨项目服务绑定与目标项目接单入口发布需在主工作台打开此工作流实例后完成。
        </p>
      ) : null}
      {locked ? (
        <label>
          {displayText(
            authorizationExists
              ? "目标研发项目（已签署授权锁定）"
              : "目标研发项目（增量修改已锁定原项目）",
          )}
          <input type="text" value={locked} disabled readOnly />
        </label>
      ) : candidates.length > 0 ? (
        <label>
          {`目标研发项目（${providerLabel}）`}
          <select
            value={destination}
            disabled={disabled || submitting}
            onChange={(event) => setDestination(event.target.value)}
          >
            {!candidates.some((c) => c.id === destination) && destination ? (
              <option value={destination}>{destination}</option>
            ) : null}
            {candidates.map((candidate) => (
              <option key={candidate.id} value={candidate.id}>
                {displayText(`${candidate.title} (${candidate.id})`)}
              </option>
            ))}
          </select>
        </label>
      ) : (
        <label>
          {`目标研发项目 ID（未检测到可用 ${providerLabel} 项目，可手动填写）`}
          <input
            type="text"
            value={destination}
            disabled={disabled || submitting}
            placeholder={`输入 ${providerLabel} 项目 ID`}
            onChange={(event) => setDestination(event.target.value)}
          />
        </label>
      )}
      {!authorizationExists ? (
        <label>
          授权环境（environment）
          <input
            type="text"
            value={environment}
            disabled={disabled || submitting}
            onChange={(event) => setEnvironment(event.target.value)}
          />
        </label>
      ) : null}
      {!inSandbox && bindings.length > 0 ? (
        <label>
          <input
            type="checkbox"
            checked={autoBind}
            disabled={disabled || submitting}
            onChange={(event) => setAutoBind(event.target.checked)}
          />{" "}
          同步配置服务绑定（{displayText(bindingSummary)}）
        </label>
      ) : null}
      <p className="muted">
        接单入口：{displayText(entryName)}（
        {displayText(
          selectedEntryReady ? "目标项目已就绪" : "将自动发布并授权当前项目",
        )}
        ） · 范围：仅公开合成说明（
        {displayText(details.scope || "synthetic_only")}
        ），不转交原始样本文件。
      </p>
      <div className="actions">
        <ActionButton
          type="button"
          disabled={
            disabled ||
            submitting ||
            !destination.trim() ||
            sandboxCrossProjectRequired
          }
          onClick={() => void handleSubmit()}
        >
          {displayText(actionLabel)}
        </ActionButton>
      </div>
      {statusMessage ? <p role="status">{displayText(statusMessage)}</p> : null}
      {error ? (
        <p role="alert" className="error">
          {displayText(error)}
        </p>
      ) : null}
    </div>
  );
}
