import { useContext, useState } from "react";
import { DomainProvider } from "../sdk/context";
import { ActionButton, ActionForm, ActionSelect } from "../sdk/ActionFeedback";
import type { Request, Row } from "../sdk/rpc-types";
import { useReading } from "./reading-state";

const lanes = { platform: "平台", workflow: "流程", skill: "Agent 技能" };

export function ImprovementCoverage({
  request,
  projectId,
  revision,
  allowed,
  reload,
}: {
  request: Request;
  projectId: string;
  revision: number;
  allowed: boolean;
  reload: () => void;
}) {
  const domain = useContext(DomainProvider);
  const canConfigure =
    allowed &&
    (!domain?.isolated ||
      domain.canRequest?.("workflow.improvement.configure"));
  const [open, setOpen] = useState(false);
  const { value, error, loading, retry } = useReading(
    request,
    "query.workflow_improvement",
    { project_id: projectId, view: "coverage" },
    open,
    revision,
  );
  const grants: Row[] = value?.grants ?? [];
  return (
    <details onToggle={(e) => setOpen(e.currentTarget.open)}>
      <summary>三类改进的授权与验证范围</summary>
      {open && (
        <>
          {error && <p role="alert">{error}</p>}
          {loading && <p role="status">正在核对项目配置…</p>}
          {value && (
            <>
              <p>
                当前入口 {value.root_workflow_refs?.join("、") || "未配置"}
                。这里只核对已保存的策略。模型、发布服务和实际效果仍须在运行中验证。
              </p>
              {Object.entries(lanes).map(([key, name]) => {
                const rows = grants.filter((r) => r.asset === key);
                return (
                  <section key={key} aria-label={name + "改进范围"}>
                    <h4>{name}</h4>
                    {key === "platform" &&
                      canConfigure &&
                      !rows.some(
                        (r) => r.policy_id === "finding-repairs" && r.enabled,
                      ) && (
                        <SourceApproval
                          key={value.selection_ref}
                          project={projectId}
                          coverage={value}
                          request={request}
                          reload={reload}
                        />
                      )}
                    {key === "workflow" &&
                      canConfigure &&
                      (value.handoffs as Row[] | undefined)
                        ?.filter(
                          (h) =>
                            h.contract_trial &&
                            !rows.some(
                              (r) =>
                                r.root === h.workflow_ref && r.step === h.step,
                            ),
                        )
                        .map((h) => (
                          <details
                            key={JSON.stringify([
                              value.selection_ref,
                              h.workflow_ref,
                              h.step,
                            ])}
                          >
                            <summary>
                              授权验证交接 · {h.name}（{h.step}）
                            </summary>
                            <p>
                              {h.workflow_ref} · 上游{" "}
                              {h.dependencies.join("、")}
                            </p>
                            <p>
                              仅检查实际发生的参数校验失败。主管可为此工具补充上游或流程输入引用。使用首个失败和四个独立通过任务配对复验，不执行工具。独立评审和人工批准后，仅对新任务启用。
                            </p>
                            <GrantForm
                              request={request}
                              coverage={value}
                              project={projectId}
                              reload={reload}
                              grant={{
                                preset: "handoff",
                                workflow_ref: h.workflow_ref,
                                step: h.step,
                              }}
                            />
                          </details>
                        ))}
                    {key === "skill" &&
                      canConfigure &&
                      !rows.some((r) => r.sampling) && (
                        <BusinessApproval
                          key={value.selection_ref}
                          request={request}
                          project={projectId}
                          coverage={value}
                          reload={reload}
                        />
                      )}
                    {!rows.length && <p>未登记本类改进策略</p>}
                    {rows.map((r) => (
                      <div key={r.policy_id}>
                        <p>
                          <strong>{r.policy_id}</strong> · 修订 {r.revision} ·{" "}
                          {r.root} {r.step && " / " + r.step}
                        </p>
                        <p>
                          {r.reason || "策略校验通过"} ·{" "}
                          {r.sampling
                            ? `自动取样，${r.sampling.original ? "已保留首败" : "等待原例"}，${r.sampling.passed} 个通过任务`
                            : `${r.case_count} 个验证输入`}
                          {r.requires_decision ? " · 采用前须审批" : ""}
                        </p>
                        {r.evaluation_flow && (
                          <p>评价流程 {r.evaluation_flow}</p>
                        )}
                      </div>
                    ))}
                  </section>
                );
              })}
            </>
          )}
          <button type="button" onClick={retry} disabled={loading}>
            重新核对
          </button>
        </>
      )}
    </details>
  );
}

function BusinessApproval({
  request,
  project,
  coverage,
  reload,
}: {
  request: Request;
  project: string;
  coverage: Row;
  reload: () => void;
}) {
  const roles: Row[] = coverage.roles ?? [];
  const ready = roles.filter(
    (role) =>
      !role.retired &&
      role.steps.filter((step: Row) => step.package_trial).length === 1,
  );
  if (!ready.length) return null;
  return (
    <>
      {ready.map((role) => {
        const step = role.steps.find((item: Row) => item.package_trial);
        return (
          <details key={role.agent_ref}>
            <summary>授权 {role.role} 从业务回执学习</summary>
            <p>
              {role.agent} · {step.workflow_ref} · {step.name} →{" "}
              {step.package_trial.step}
            </p>
            <p>
              仅使用本项目未来的独立验证回执。保留首败，另选两个留出和两个通过任务。每侧重复三次，共
              30 次。独立评审后仍需批准采用，其他项目和已启动的工作不变。
            </p>
            <GrantForm
              project={project}
              coverage={coverage}
              request={request}
              reload={reload}
              excluded={role.agent_ref}
              grant={{ preset: "business", agent_ref: role.agent_ref }}
            />
          </details>
        );
      })}
    </>
  );
}

type GrantProps = {
  request: Request;
  project: string;
  coverage: Row;
  reload: () => void;
};

function SourceApproval(props: GrantProps) {
  const [grant, setGrant] = useState<Row>();
  const [error, setError] = useState("");
  return (
    <details>
      <summary>授权本机源码服务验证平台工具目录</summary>
      <p>
        仅适用于维护当前 Host 源码的全自动调度项目。导入该服务生成的
        grant.json，核对端口、基线、数据集和配方摘要。不要选择密钥或令牌。
      </p>
      <label>
        导入源码服务授权文件
        <input
          type="file"
          accept=".json"
          onChange={async (event) => {
            const input = event.currentTarget;
            const file = input.files?.[0];
            setGrant(undefined);
            setError("");
            if (!file) return;
            try {
              if (file.name !== "grant.json" || file.size > 16384)
                throw Error();
              const data = JSON.parse(await file.text());
              if (input.files?.[0] !== file) return;
              if (
                !data?.baseline?.sha256 ||
                !data.source_profile?.signature ||
                data.source_profile.project_id !== props.project ||
                !data.dataset_digest ||
                !data.recipe_digest ||
                !data.port ||
                !data.executor_signature ||
                !data.publisher_key
              )
                throw Error();
              setGrant(data);
            } catch {
              setError("请使用当前服务生成的公开授权文件 grant.json");
            }
          }}
        />
      </label>
      {error && <p role="alert">{error}</p>}
      {grant && (
        <>
          <p>
            {grant.source_profile.repository} · {grant.source_profile.branch} ·
            端口 {grant.port} · 源码 {grant.baseline.source} · Host{" "}
            {grant.baseline.sha256}
          </p>
          <p>
            数据集 {grant.dataset_digest} · 配方 {grant.recipe_digest}
          </p>
          <p>
            仅核对已归因到平台的工具与主管 RPC
            拒绝记录。读取目录和访问契约，不重放写操作。旧版未重现目录缺口时终止。候选须通过五项配对验证和独立评审，切换前仍须审批。
          </p>
          <GrantForm
            {...props}
            key={grant.recipe_digest}
            grant={{ preset: "source", release: grant, include_rpc: true }}
          />
        </>
      )}
    </details>
  );
}

function GrantForm({
  request,
  project,
  coverage,
  reload,
  excluded,
  grant,
}: GrantProps & { excluded?: string; grant: Row }) {
  const roles: Row[] = coverage.roles ?? [];
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  return (
    <ActionForm
      className="form-grid"
      onSubmit={async (event) => {
        event.preventDefault();
        if (busy) return;
        const fields = new FormData(event.currentTarget);
        setError("");
        setBusy(true);
        try {
          await request("workflow.improvement.configure", {
            project_id: project,
            target: project,
            command_id: crypto.randomUUID(),
            expected_revision:
              grant.preset === "source"
                ? (coverage.grants?.find(
                    (r: Row) => r.policy_id === "finding-repairs",
                  )?.revision ?? 0)
                : 0,
            payload: {
              ...grant,
              selection_ref: coverage.selection_ref,
              reviewer_ref: fields.get("reviewer"),
              max_tokens: Number(fields.get("tokens")),
              max_elapsed_ms: Number(fields.get("minutes")) * 60000,
            },
          });
          reload();
        } catch (e) {
          setError(String(e));
        } finally {
          setBusy(false);
        }
      }}
    >
      <label>
        独立评审岗位
        <ActionSelect name="reviewer" required defaultValue="">
          <option value="">选择其他岗位</option>
          {roles
            .filter((r) => !r.retired && r.agent_ref !== excluded)
            .map((r) => (
              <option key={r.role_ref} value={r.agent_ref}>
                {r.role} · {r.agent}
              </option>
            ))}
        </ActionSelect>
      </label>
      <label>
        评价 Token 上限
        <input
          type="number"
          name="tokens"
          required
          min={1}
          defaultValue={1500000}
        />
      </label>
      <label>
        评价时间上限（分钟）
        <input
          type="number"
          name="minutes"
          required
          min={1}
          defaultValue={240}
        />
      </label>
      {error && <p role="alert">{error}</p>}
      <ActionButton type="submit" disabled={busy}>
        {grant.preset === "source"
          ? "批准本项目自动立项和源码验证"
          : "批准自动取样与独立评价"}
      </ActionButton>
    </ActionForm>
  );
}
