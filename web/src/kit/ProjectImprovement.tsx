import { useContext, useRef, useState } from "react";
import { ActionButton, ActionForm, ActionSelect } from "../sdk/ActionFeedback";
import { DomainProvider } from "../sdk/context";
import type { Request, Row } from "../sdk/rpc-types";
import { useReading, useImprovementPolicies } from "./reading-state";
import { ImprovementReceipt } from "./ImprovementReceipt";
import { progress, reason } from "./improvement-labels";
import { rememberedRequest } from "./experience-reference";

const fields = {
  baseline_ref: "基线流程修订",
  failure_step: "触发步骤",
  failure_code: "失败代码",
  proposer_ref: "提案 Agent 修订",
  proposal_workflow_ref: "提案流程修订",
  feedback_workflow_ref: "反馈流程修订",
};

function PolicyEditor({
  request,
  projectId,
  current,
  reload,
}: {
  request: Request;
  projectId: string;
  current: Row;
  reload: () => void;
}) {
  const saved = current.data;
  const rule = saved?.evaluation;
  const dailyAgent =
    saved?.skill?.agent_ref || saved?.delegation?.manager?.agent_ref;
  const [paired, setPaired] = useState(Boolean(rule));
  const [target, setTarget] = useState(
    saved?.platform ? "platform" : saved?.skill ? "skill" : "workflow",
  );
  const [pending, setPending] = useState<Row>();
  const [error, setError] = useState("");
  const [busy, setBusy] = useState(false);
  const sending = useRef(false);
  const domain = useContext(DomainProvider);
  const allowed =
    !domain?.isolated || domain.canRequest?.("workflow.improvement.configure");
  function preview(policy: Row) {
    const payload: Row = { ...policy };
    if (current.policy_id && current.policy_id !== "default")
      payload.policy_id = current.policy_id;
    delete payload.delegation;
    setError("");
    setPending({
      command_id: crypto.randomUUID(),
      project_id: projectId,
      target: projectId,
      expected_revision: current.revision,
      payload,
    });
  }
  async function commit() {
    if (!pending || sending.current || !allowed) return;
    sending.current = true;
    setBusy(true);
    setError("");
    try {
      const receipt = await request("workflow.improvement.configure", pending);
      if (
        receipt.revision !== current.revision + 1 ||
        receipt.policy?.enabled !== pending.payload.enabled
      )
        throw new Error("未收到当前版本的策略回执，请刷新核对。");
      setPending(undefined);
      reload();
    } catch (failure) {
      setError(String(failure));
    } finally {
      sending.current = false;
      setBusy(false);
    }
  }
  return (
    <>
      {saved && (
        <>
          <p>
            目标为{saved.platform ? "平台能力" : saved.skill ? "Skill" : "流程"}{" "}
            · {saved.baseline_ref} · {saved.failure_step} / {saved.failure_code}
          </p>
          <p>
            提案由 {saved.proposer_ref} 负责，最多 {saved.max_attempts} 次。
            {saved.verification_cases?.length || 0} 个验收用例。
          </p>
          {dailyAgent && (
            <p>
              日常执行由 {dailyAgent} 负责。
              {saved.skill?.evaluation_workflow_ref && (
                <>独立验收流程 {saved.skill.evaluation_workflow_ref}</>
              )}
            </p>
          )}
          <p>
            授权人 {saved.delegation?.delegator?.subject_id || "未记录"} ·
            委托版本 {saved.delegation?.configured_revision ?? "未记录"}
          </p>
          <p>
            独立评价角色{" "}
            {rule?.reviewer_ref ||
              saved.evaluator_ref ||
              saved.evaluator_role_ref ||
              (saved.platform ? "以发布门禁为准" : "仅试跑")}{" "}
            · 反馈流程 {saved.feedback_workflow_ref}
          </p>
          {allowed && (
            <ActionButton
              type="button"
              disabled={busy}
              onClick={() => preview({ ...saved, enabled: !saved.enabled })}
            >
              {saved.enabled ? "停用策略" : "启用策略"}
            </ActionButton>
          )}
        </>
      )}
      {!allowed ? (
        <p>当前领域未声明策略变更能力，请由项目操作员在已授权的工作台处理。</p>
      ) : saved?.diagnosis || saved?.structure || saved?.platform?.release ? (
        <p>专用策略请通过项目配置接口修改，以保留诊断、结构和发布授权。</p>
      ) : (
        <details>
          <summary>{saved ? "编辑策略" : "配置改进策略"}</summary>
          <ActionForm
            className="form-grid"
            onChange={() => setPending(undefined)}
            onSubmit={(event) => {
              event.preventDefault();
              const form = new FormData(event.currentTarget);
              try {
                const source = (key: string) =>
                  String(form.get(key) || "").trim();
                const payload: Row = {
                  ...saved,
                  enabled: saved?.enabled ?? false,
                  required_skill_refs: source("skills")
                    .split(/[，,\s]+/)
                    .filter(Boolean),
                  max_attempts: Number(source("attempts")),
                  verification_cases: JSON.parse(source("cases")),
                };
                if (!Array.isArray(payload.verification_cases))
                  throw new Error();
                for (const key of Object.keys(fields))
                  payload[key] = source(key);
                for (const key of ["skill", "platform", "editable_fields"])
                  delete payload[key];
                payload[target === "workflow" ? "editable_fields" : target] =
                  JSON.parse(source("target"));
                delete payload.evaluation;
                if (paired && target !== "platform") {
                  if (Boolean(source("currency")) !== Boolean(source("cost"))) {
                    setError("币种和费用上限需要同时填写或同时留空。");
                    setPending(undefined);
                    return;
                  }
                  payload.evaluation = {
                    reviewer_ref: source("reviewer"),
                    review_workflow_ref: source("reviewFlow"),
                    repetitions: Number(source("repeats")),
                    max_elapsed_ms: Number(source("elapsed")),
                    max_tokens: Number(source("tokens")),
                    ...(source("currency")
                      ? {
                          cost_limit: {
                            currency: source("currency"),
                            max_micros: Number(source("cost")),
                          },
                        }
                      : {}),
                  };
                }
                for (const name of ["matching", "budget"]) {
                  if (source(name)) payload[name] = JSON.parse(source(name));
                  else delete payload[name];
                }
                preview(payload);
              } catch {
                setPending(undefined);
                setError("请检查目标规则与验收用例的 JSON 格式。");
              }
            }}
          >
            <label>
              改进目标
              <ActionSelect
                value={target}
                onChange={(e) => setTarget(e.target.value)}
              >
                <option value="workflow">流程</option>
                <option value="skill">Skill</option>
                <option value="platform">平台能力</option>
              </ActionSelect>
            </label>
            {Object.entries(fields).map(([name, label]) => (
              <label key={name}>
                {label}
                <input
                  name={name}
                  required
                  defaultValue={saved?.[name] || ""}
                />
              </label>
            ))}
            <label>
              必需 Skill 修订，用逗号分隔
              <input
                name="skills"
                required
                defaultValue={saved?.required_skill_refs?.join(", ") || ""}
              />
            </label>
            <label>
              尝试上限
              <input
                name="attempts"
                type="number"
                min={1}
                max={target === "platform" ? 1 : 3}
                required
                defaultValue={saved?.max_attempts ?? 1}
              />
            </label>
            <label>
              {target === "workflow" ? "允许修改的路径与选项" : "目标配置"}
              （JSON）
              <textarea
                name="target"
                key={target}
                rows={4}
                required
                defaultValue={JSON.stringify(
                  saved?.[target === "workflow" ? "editable_fields" : target] ??
                    {},
                  null,
                  2,
                )}
              />
            </label>
            {target === "skill" && (
              <p>
                单独委托提案时，请在目标配置中用 agent_ref 指定日常岗位，用
                evaluation_workflow_ref
                指定独立验收流程，开启配对评价。采用后等待下一项正常工作签收。
              </p>
            )}
            <label>
              验收用例（JSON）
              <textarea
                name="cases"
                rows={4}
                required
                defaultValue={JSON.stringify(
                  saved?.verification_cases ?? [],
                  null,
                  2,
                )}
              />
            </label>
            {target !== "platform" && (
              <>
                <label>
                  <input
                    name="paired"
                    type="checkbox"
                    checked={paired}
                    onChange={(e) => setPaired(e.target.checked)}
                  />
                  配对评价与独立评审
                </label>
                {paired ? (
                  <>
                    <p>
                      填写 5 到 16
                      个不同输入。首例为原失败，另需至少两个留出例和两个原已通过的回归例。用例的
                      class 分别填写
                      original、holdout、retained，baseline_passes
                      表示基线是否应通过。
                    </p>
                    <label>
                      独立评审 Agent 修订
                      <input
                        name="reviewer"
                        required
                        defaultValue={rule?.reviewer_ref}
                      />
                    </label>
                    <label>
                      只读评审流程修订
                      <input
                        name="reviewFlow"
                        required
                        defaultValue={rule?.review_workflow_ref}
                      />
                    </label>
                    <label>
                      每例每版重复次数
                      <input
                        name="repeats"
                        type="number"
                        required
                        min={3}
                        max={12}
                        defaultValue={rule?.repetitions ?? 3}
                      />
                    </label>
                    <label>
                      总耗时上限（毫秒）
                      <input
                        name="elapsed"
                        type="number"
                        required
                        min={1}
                        max={Number.MAX_SAFE_INTEGER}
                        defaultValue={rule?.max_elapsed_ms}
                      />
                    </label>
                    <label>
                      总 Token 上限
                      <input
                        name="tokens"
                        type="number"
                        required
                        min={0}
                        max={Number.MAX_SAFE_INTEGER}
                        defaultValue={rule?.max_tokens}
                      />
                    </label>
                    <label>
                      计价币种（可选）
                      <input
                        name="currency"
                        pattern="[A-Z]{3}"
                        placeholder="CNY"
                        defaultValue={rule?.cost_limit?.currency}
                      />
                    </label>
                    <label>
                      费用上限（百万分之一货币单位）
                      <input
                        name="cost"
                        type="number"
                        min={0}
                        max={Number.MAX_SAFE_INTEGER}
                        defaultValue={rule?.cost_limit?.max_micros}
                      />
                    </label>
                  </>
                ) : (
                  <p>
                    仅试跑，不能自动采用。要自动采用，请先登记配对用例、独立评审人和预算。
                  </p>
                )}
              </>
            )}
            <details>
              <summary>触发范围和预算</summary>
              <label>
                触发规则（JSON）
                <textarea
                  name="matching"
                  defaultValue={JSON.stringify(saved?.matching, null, 2)}
                />
              </label>
              <label>
                委托预算（JSON）
                <textarea
                  name="budget"
                  defaultValue={JSON.stringify(saved?.budget, null, 2)}
                />
              </label>
            </details>
            <ActionButton type="submit" disabled={busy}>
              预览策略变更
            </ActionButton>
          </ActionForm>
        </details>
      )}
      {pending && (
        <section aria-label="策略变更预览">
          <h3>
            {pending.payload.enabled
              ? "确认启用并授权改进"
              : saved?.enabled
                ? "确认停用改进策略"
                : "保存未启用的策略"}
          </h3>
          <p>
            项目 {projectId} · 当前版本 {pending.expected_revision} ·{" "}
            {pending.payload.baseline_ref} · {pending.payload.proposer_ref} ·
            最多 {pending.payload.max_attempts} 次
          </p>
          <p>
            当前操作员将作为授权人记录。已发起的请求保留原授权版本，变更可能阻止继续采用。
          </p>
          {pending.payload.evaluation && (
            <p>
              独立评审由 {pending.payload.evaluation.reviewer_ref}{" "}
              负责。预计执行{" "}
              {pending.payload.verification_cases.length *
                pending.payload.evaluation.repetitions *
                2}{" "}
              次，含基线和候选。
            </p>
          )}
          <details>
            <summary>本次提交的完整规则</summary>
            <pre>{JSON.stringify(pending.payload, null, 2)}</pre>
          </details>
          <ActionButton type="button" disabled={busy} onClick={commit}>
            确认保存策略
          </ActionButton>
          <ActionButton
            type="button"
            disabled={busy}
            onClick={() => setPending(undefined)}
          >
            取消变更
          </ActionButton>
        </section>
      )}
      {error && <p role="alert">{error} 可刷新核对项目授权和当前版本。</p>}
    </>
  );
}

export function ProjectImprovement({
  request,
  projectId,
}: {
  request: Request;
  projectId: string;
}) {
  return (
    <ProjectView key={projectId} request={request} projectId={projectId} />
  );
}

function TeamQueue({
  request,
  projectId,
  open,
  revision,
}: {
  request: Request;
  projectId: string;
  open: (id: string) => void;
  revision: number;
}) {
  const domain = useContext(DomainProvider);
  const [view, setView] = useState("team");
  const [pages, setPages] = useState<string[]>([]);
  const page = useReading(
    request,
    "query.workflow_improvement",
    { project_id: projectId, view, after: pages.at(-1) },
    true,
    revision,
  );
  const rows: Row[] = page.value?.items || [];
  return (
    <section aria-label="团队改进队列">
      <div className="panel-heading">
        <h3>团队改进队列</h3>
        <div className="actions">
          <ActionSelect
            aria-label="队列内容"
            value={view}
            onChange={(e) => {
              setPages([]);
              setView(e.target.value);
            }}
          >
            <option value="team">进度与效果</option>
            <option value="decisions">待裁决的策略冲突</option>
          </ActionSelect>
          <ActionButton type="button" onClick={page.retry}>
            刷新队列
          </ActionButton>
        </div>
      </div>
      {page.error && <p role="alert">{page.error}</p>}
      {page.loading && <p role="status">正在读取团队进度…</p>}
      {page.value && !rows.length && (
        <p>{view === "team" ? "当前没有改进请求" : "当前没有待裁决的冲突"}</p>
      )}
      {rows.map((r) =>
        view === "decisions" ? (
          <p key={r.id}>
            冲突资产 {r.data.match.asset_key} · 同优先级策略{" "}
            {r.data.match.decision_required.join("、")}
            。请核对范围与优先级，修改策略后重新提交来源。原始记录 {r.id}
          </p>
        ) : (
          <article key={r.id}>
            <p>
              <ActionButton type="button" onClick={() => open(r.id)}>
                查看 {r.policy_id} 的请求
              </ActionButton>{" "}
              {r.reverted ? "已回退" : progress[r.status] || r.status} ·{" "}
              {r.role_ref || r.agent_ref || r.proposer_ref} · {r.asset_key}
            </p>
            <p>
              第 {r.attempt} 次提案 · {r.runs} 次执行 · {r.turns ?? 0} 轮 ·{" "}
              {r.tokens ?? "未知"} tokens
            </p>
            <p>
              {[
                r.generated && "已生成",
                r.verified && "已验证",
                r.adopted && "已采用",
                r.used && "已使用",
                r.acknowledged && "已签收",
                r.reverted && "已回退",
              ]
                .filter(Boolean)
                .join(" → ")}{" "}
              {r.outcome}
            </p>
            {r.reason_code && <p>{reason[r.reason_code] || r.reason_code}</p>}
            {r.status === "using" && !r.used && (
              <p>等待使用新修订的工作完成，请在详情核对采用版本。</p>
            )}
            {r.comparison && (
              <details>
                <summary>配对效果 · {r.comparison.holdouts} 个留出任务</summary>
                <p>
                  {!r.comparison.eligible_for_followup
                    ? "仅展示试验结果，未计入实际收益。"
                    : "已采用并签收。后续业务效果需另取未见任务复核。"}
                </p>
                {[r.comparison.baseline, r.comparison.candidate].map(
                  (v: Row, i) => (
                    <p key={i}>
                      {i ? "候选" : "基线"}通过 {v.passed}/{v.attempts} ·
                      原问题失败 {v.original_failures} 次 · 重试或返工{" "}
                      {v.interventions} 次 · 首步等待合计{" "}
                      {v.first_start_wait_ms ?? "未知"} ms · 耗时 {v.elapsed_ms}{" "}
                      ms · 费用{" "}
                      {v.cost_micros == null
                        ? "未知"
                        : v.cost_micros / 1000000 + " " + r.comparison.currency}
                    </p>
                  ),
                )}
                <p>
                  采用前 {r.previous_selection_id || "无"} → 采用后{" "}
                  {r.selection_id || "无"}
                </p>
                <p>
                  候选 {r.candidate_ref} · 独立评审 {r.reviewer_ref || "未完成"}
                </p>
                {r.release_probe && <p>发行制品复跑探针 {r.release_probe}</p>}
                <ol>
                  {[
                    ["来源", r.origin_run],
                    ["提案", r.proposal_run],
                    ["独立评审", r.review_run],
                    ["采用后执行", r.use_run],
                    ["反馈", r.feedback_run],
                  ]
                    .filter(([, id]) => id)
                    .map(([label, id]) => (
                      <li key={label}>
                        {label}{" "}
                        {domain?.isolated ? (
                          id
                        ) : (
                          <a
                            href={`/?${new URLSearchParams({ view: "operations", project_id: projectId, root: id })}`}
                          >
                            {id}
                          </a>
                        )}
                      </li>
                    ))}
                </ol>
              </details>
            )}
          </article>
        ),
      )}
      {(pages.length > 0 || page.value?.next_after) && (
        <div className="actions">
          <ActionButton
            type="button"
            disabled={!pages.length}
            onClick={() => setPages(pages.slice(0, -1))}
          >
            上一页
          </ActionButton>
          <ActionButton
            type="button"
            disabled={!page.value?.next_after}
            onClick={() => setPages([...pages, page.value?.next_after])}
          >
            下一页
          </ActionButton>
        </div>
      )}
    </section>
  );
}

function ProjectView({
  request,
  projectId,
}: {
  request: Request;
  projectId: string;
}) {
  const [name, setName] = useState("default");
  const [revision, refresh] = useState(0);
  const reload = () => refresh((n) => n + 1);
  const directory = useImprovementPolicies(request, projectId, true, revision);
  const policy = useReading(
    request,
    "query.workflow_improvement",
    {
      project_id: projectId,
      policy_id: name,
    },
    true,
    revision,
  );
  const [id, setId] = useState(() => rememberedRequest(projectId));
  return (
    <section className="panel improvement-panel" aria-label="项目改进">
      <div className="panel-heading">
        <h2>项目改进</h2>
        <ActionButton type="button" disabled={policy.loading} onClick={reload}>
          刷新策略
        </ActionButton>
      </div>
      <TeamQueue
        request={request}
        projectId={projectId}
        open={setId}
        revision={revision}
      />
      <h3>项目策略 · {name}</h3>
      {directory.error && <p role="alert">{directory.error}</p>}
      <ActionForm
        className="actions"
        onSubmit={(e) => {
          e.preventDefault();
          setName(String(new FormData(e.currentTarget).get("policy_id")));
        }}
      >
        <label>
          选择或创建策略
          <input
            required
            name="policy_id"
            key={name}
            defaultValue={name}
            list="project-policy-directory"
            pattern="[a-zA-Z0-9._\-]{1,64}"
          />
        </label>
        <datalist id="project-policy-directory">
          <option value="default" />
          {directory.items
            .filter((row) => row.policy_id !== "default")
            .map((row) => (
              <option key={row.policy_id} value={row.policy_id}>
                {row.asset_key}
              </option>
            ))}
        </datalist>
        <ActionButton type="submit">打开策略</ActionButton>
      </ActionForm>
      {policy.error && (
        <p role="alert">{policy.error} 请核对项目读取授权后刷新。</p>
      )}
      {policy.loading && <p role="status">正在读取改进策略…</p>}
      {policy.value && (
        <>
          <p role="status">
            {policy.value.data
              ? policy.value.data.enabled
                ? "已启用"
                : "已停用"
              : "未配置"}{" "}
            · 策略版本 {policy.value.revision}
          </p>
          <PolicyEditor
            key={name + ":" + policy.value.revision}
            request={request}
            projectId={projectId}
            current={{ ...policy.value, policy_id: name }}
            reload={reload}
          />
        </>
      )}
      <ActionForm
        className="actions"
        onSubmit={(event) => {
          event.preventDefault();
          const next = String(
            new FormData(event.currentTarget).get("request"),
          ).trim();
          setId(next);
        }}
      >
        <label>
          改进请求 ID
          <input name="request" key={id} required defaultValue={id} />
        </label>
        <ActionButton type="submit">打开请求</ActionButton>
      </ActionForm>
      {id && (
        <ImprovementReceipt
          key={id}
          request={request}
          projectId={projectId}
          id={id}
        />
      )}
    </section>
  );
}
