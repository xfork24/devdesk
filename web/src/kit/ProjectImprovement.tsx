import { useContext, useId, useRef, useState } from "react";
import { ActionButton, ActionForm, ActionSelect } from "../sdk/ActionFeedback";
import { DomainProvider } from "../sdk/context";
import type { Request, Row } from "../sdk/rpc-types";
import { useReading, useImprovementPolicies } from "./reading-state";
import { ImprovementReceipt } from "./ImprovementReceipt";
import { progress, reason } from "./improvement-labels";
import { AgentLessons } from "./AgentLessons";
import { ImprovementFindings } from "./ImprovementFindings";
import { RsiExperience } from "./RsiExperience";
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
  const prefs = useReading(
    request,
    "query.workflow_improvement",
    { project_id: projectId, view: "experience" },
    !saved?.skill?.personal,
  );

  const rule = saved?.evaluation;
  const dailyAgent =
    saved?.skill?.agent_ref || saved?.delegation?.manager?.agent_ref;
  const [personal, setPersonal] = useState(Boolean(saved?.skill?.personal));
  const [pairedChoice, setPaired] = useState(Boolean(rule));
  const [kernelWorkflow, setKernelWorkflow] = useState(false);
  const [target, setTarget] = useState(
    saved?.platform ? "platform" : saved?.skill ? "skill" : "workflow",
  );
  const [fromFindings, setFromFindings] = useState(
    Boolean(saved?.matching?.sources?.includes("finding")),
  );
  const byFindings = target === "platform" && fromFindings;
  const requiresPairs =
    (personal && target === "skill") ||
    (target === "workflow" && kernelWorkflow);
  const paired = requiresPairs || pairedChoice;
  const [lookup, setLookup] = useState<string>(
    saved?.skill?.agent_ref || saved?.proposer_ref || "",
  );
  const [selectedDigest, setSelectedDigest] = useState<string>(
    saved?.skill?.personal?.import_digest || "",
  );
  const reviewers = useId();
  const coverage = useReading(
    request,
    "query.workflow_improvement",
    { project_id: projectId, view: "coverage" },
    target === "skill" && personal,
  );
  const roles: Row[] = coverage.value?.roles || [];
  const probes = roles.flatMap((role) =>
    (role.steps as Row[]).map((step) => ({ role, step })),
  );
  const subject = roles.find((role) => role.agent_ref === lookup);
  const methods = useReading(
    request,
    "query.workflow_improvement",
    { project_id: projectId, view: "methods", id: lookup },
    target === "skill" && personal && Boolean(lookup),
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
            · {saved.baseline_ref} ·{" "}
            {saved.failure_step
              ? `${saved.failure_step} / ${saved.failure_code}`
              : "由人转交的问题触发"}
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
                  if (source(key)) payload[key] = source(key);
                  else delete payload[key];
                if (target === "workflow" && kernelWorkflow) {
                  payload.proposal_workflow_ref = "@kernel";
                  payload.feedback_workflow_ref = "@kernel";
                }
                for (const key of ["skill", "platform", "editable_fields"])
                  delete payload[key];
                payload[target === "workflow" ? "editable_fields" : target] =
                  JSON.parse(source("target"));
                if (target === "skill" && personal) {
                  delete payload.proposal_workflow_ref;
                  delete payload.feedback_workflow_ref;
                  payload.required_skill_refs = [];
                  if (
                    !payload.skill.failure_evidence_step &&
                    !payload.skill.evaluation_workflow_ref
                  )
                    payload.skill.evaluation_workflow_ref = "@baseline";
                  payload.skill.personal = {
                    method_id: source("method"),
                    ...(selectedDigest
                      ? { import_digest: selectedDigest }
                      : {}),
                    ...(form.has("autoReflect") &&
                    source("periodic") &&
                    !selectedDigest
                      ? { periodic_tasks: Number(source("periodic")) }
                      : {}),
                    auto_reflect: form.has("autoReflect"),
                    auto_adopt: form.has("autoAdopt"),
                  };
                  payload.skill.skill_ref = saved?.skill?.personal
                    ? saved.skill.skill_ref
                    : "@new";
                  delete payload.skill.agent_ref;
                } else if (payload.skill) delete payload.skill.personal;
                delete payload.evaluation;
                if (paired && target !== "platform") {
                  if (Boolean(source("currency")) !== Boolean(source("cost"))) {
                    setError("币种和费用上限需要同时填写或同时留空。");
                    setPending(undefined);
                    return;
                  }
                  payload.evaluation = {
                    reviewer_ref: source("reviewer"),
                    review_workflow_ref:
                      target === "workflow" && kernelWorkflow
                        ? "@kernel"
                        : source("reviewFlow") || "@kernel",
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
                if (byFindings)
                  payload.matching = {
                    ...payload.matching,
                    sources: ["finding"],
                  };
                else if (payload.matching?.sources?.includes("finding"))
                  delete payload.matching.sources;
                if (target !== "skill" && form.has("acceptHandoff"))
                  payload.matching = {
                    ...payload.matching,
                    accept_handoff: true,
                  };
                else if (payload.matching)
                  delete payload.matching.accept_handoff;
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
            {target === "platform" && (
              <label>
                <input
                  type="checkbox"
                  checked={fromFindings}
                  onChange={(e) => setFromFindings(e.target.checked)}
                />
                只处理由人转交的问题
                <small>
                  其他项目发现的平台和流程问题，经人确认后转交到这里修复。不等待本项目的流程失败。
                </small>
              </label>
            )}
            {target === "workflow" && (
              <label>
                <input
                  type="checkbox"
                  checked={kernelWorkflow}
                  onChange={(e) => {
                    setKernelWorkflow(e.target.checked);
                    if (e.target.checked) setPaired(true);
                  }}
                />
                使用内核的流程参数提案、独立评审和反馈流程
                <small>
                  只允许在已列出的参数值中选择。配对验收和独立评审通过后，按本次授权采用，可在改进回执中回退。
                </small>
              </label>
            )}
            {target === "skill" && (
              <label>
                <input
                  type="checkbox"
                  checked={personal}
                  onChange={(e) => {
                    setPersonal(e.target.checked);
                    if (e.target.checked) setPaired(true);
                  }}
                />
                个人工作方法（使用内核提案与反馈流程）
              </label>
            )}
            {target === "skill" && personal && (
              <>
                {coverage.error && <p role="alert">{coverage.error}</p>}
                {coverage.value && !saved && (
                  <label>
                    从项目岗位填入目标与评测步骤
                    <select
                      defaultValue=""
                      onChange={(event) => {
                        const control = event.currentTarget;
                        if (!control.value) return;
                        const { role, step } = probes[Number(control.value)];
                        const fill = (name: string, value: string) => {
                          const field = control.form?.elements.namedItem(name);
                          if (
                            field instanceof HTMLInputElement ||
                            field instanceof HTMLTextAreaElement
                          )
                            field.value = value;
                        };
                        fill("proposer_ref", role.agent_ref);
                        fill("baseline_ref", coverage.value!.workflow_ref);
                        fill("failure_step", step.step);
                        fill(
                          "target",
                          JSON.stringify(
                            {
                              evaluation_step: step.step,
                              evaluation_port: step.port,
                            },
                            null,
                            2,
                          ),
                        );
                        setLookup(role.agent_ref);
                        setSelectedDigest("");
                        control.value = "";
                      }}
                    >
                      <option value="">
                        {probes.length
                          ? "选择岗位和产物"
                          : "当前入口没有可直接评测的岗位产物"}
                      </option>
                      {probes.map(({ role, step }, i) => (
                        <option
                          key={i}
                          value={i}
                          disabled={
                            role.retired || role.rsi.mode === "disabled"
                          }
                        >
                          {role.role} · {role.agent} · {step.name} / {step.port}
                          {role.retired
                            ? "（已停用）"
                            : role.rsi.mode === "disabled"
                              ? "（RSI 已关闭）"
                              : ""}
                        </option>
                      ))}
                    </select>
                  </label>
                )}
                {subject && (
                  <p>
                    {subject.role} · {subject.agent} ·{" "}
                    {subject.rsi.mode === "disabled"
                      ? "已关闭"
                      : subject.rsi.mode === "custom"
                        ? "自定义提案"
                        : "继承内核"}
                    <br />
                    {subject.runtime_override
                      ? "项目覆盖"
                      : "目标运行配置"} · {subject.model_ref} ·{" "}
                    {subject.harness_ref}
                    {subject.delegate && (
                      <>
                        <br />
                        提案人 {subject.delegate} ·{" "}
                        {subject.rsi.runtime === "delegate"
                          ? "使用受托人的运行配置"
                          : "沿用目标运行配置"}
                      </>
                    )}
                  </p>
                )}
                <label>
                  方法标识
                  <input
                    required
                    name="method"
                    pattern="[A-Za-z0-9._\-]{1,64}"
                    defaultValue={
                      saved?.skill?.personal?.method_id ?? "personal"
                    }
                  />
                </label>
                <label>
                  方法来源
                  <select
                    value={selectedDigest}
                    onChange={(e) => setSelectedDigest(e.target.value)}
                  >
                    <option value="">由本项目证据提出</option>
                    {selectedDigest &&
                      !methods.value?.methods?.some(
                        (m: Row) => m.digest === selectedDigest,
                      ) && (
                        <option value={selectedDigest} disabled>
                          待核对共享版本 {selectedDigest.slice(0, 12)}
                        </option>
                      )}
                    {methods.value?.methods?.map((m: Row) => (
                      <option key={m.digest} value={m.digest}>
                        {m.applies_when} · {m.digest.slice(0, 12)}
                      </option>
                    ))}
                  </select>
                </label>
                {methods.error && <p role="alert">{methods.error}</p>}
                {selectedDigest && (
                  <p>
                    接收此版本仍需本项目提供依据、完成配对验收并人工批准。发布方的决定不会自动生效。
                  </p>
                )}
                <label>
                  <input
                    type="checkbox"
                    name="autoReflect"
                    defaultChecked={
                      saved?.skill?.personal?.auto_reflect ??
                      prefs.value?.data?.auto_reflect
                    }
                  />
                  匹配本策略的业务失败时自动反思
                </label>
                {!selectedDigest && (
                  <label>
                    周期反思间隔（可选）
                    <input
                      name="periodic"
                      type="number"
                      min="1"
                      max="1000"
                      placeholder="建议 10 个已完成任务"
                      defaultValue={
                        saved?.skill?.personal?.periodic_tasks ?? ""
                      }
                    />
                    <small>
                      随自动反思启用。留空关闭，同一 Agent 在本项目每 24
                      小时最多一次。
                    </small>
                  </label>
                )}
                <label>
                  <input
                    type="checkbox"
                    key={selectedDigest}
                    name="autoAdopt"
                    disabled={Boolean(selectedDigest)}
                    defaultChecked={
                      !selectedDigest &&
                      (saved?.skill?.personal?.auto_adopt ??
                        prefs.value?.data?.auto_adopt)
                    }
                  />
                  独立验收通过后自动采用此方法
                </label>
                <p>
                  选择目标业务 Agent。首次创建无需已有
                  Skill。默认需操作员核对候选和预演后决定。
                </p>
              </>
            )}
            {Object.entries(fields)
              .filter(
                ([name]) =>
                  !(byFindings && name.startsWith("failure_")) &&
                  !(
                    requiresPairs &&
                    ["feedback_workflow_ref", "proposal_workflow_ref"].includes(
                      name,
                    )
                  ),
              )
              .map(([name, label]) => (
                <label key={name}>
                  {name === "proposer_ref" && target === "skill" && personal
                    ? "目标业务 Agent 修订"
                    : label}
                  <input
                    name={name}
                    onBlur={
                      name === "proposer_ref"
                        ? (e) => {
                            const agent = e.currentTarget.value.trim();
                            if (agent !== lookup) {
                              setLookup(agent);
                              setSelectedDigest("");
                            }
                          }
                        : undefined
                    }
                    required
                    defaultValue={
                      (name === "proposer_ref" &&
                        personal &&
                        saved?.skill?.agent_ref) ||
                      saved?.[name] ||
                      ""
                    }
                  />
                </label>
              ))}
            {!(target === "skill" && personal) && (
              <label>
                必需 Skill 修订，用逗号分隔
                <input
                  name="skills"
                  required
                  defaultValue={saved?.required_skill_refs?.join(", ") || ""}
                />
              </label>
            )}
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
            {target === "skill" && personal && (
              <p>
                目标配置中填写评测步骤 evaluation_step、产物端口
                evaluation_port。只有单个只读岗位步骤时可直接使用基线。其他情况请指定独立评测流程
                evaluation_workflow_ref 或验证器步骤 failure_evidence_step
                和端口 failure_evidence_port。
              </p>
            )}
            {target === "skill" && !personal && (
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
                    disabled={requiresPairs}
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
                        list={
                          personal && target === "skill" ? reviewers : undefined
                        }
                        required
                        defaultValue={rule?.reviewer_ref}
                      />
                      {personal && target === "skill" && (
                        <datalist id={reviewers}>
                          {coverage.value?.reviewers
                            ?.filter(
                              (r: Row) =>
                                r.id !== lookup && r.id !== subject?.delegate,
                            )
                            .map((r: Row) => (
                              <option value={r.id} key={r.id}>
                                {r.name}
                              </option>
                            ))}
                        </datalist>
                      )}
                    </label>
                    {!(target === "workflow" && kernelWorkflow) && (
                      <label>
                        只读评审流程修订
                        <input
                          name="reviewFlow"
                          required={!(target === "skill" && personal)}
                          placeholder={
                            target === "skill" && personal
                              ? "留空使用内核只读评审流程"
                              : undefined
                          }
                          defaultValue={rule?.review_workflow_ref}
                        />
                      </label>
                    )}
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
              {target !== "skill" && (
                <label>
                  <input
                    type="checkbox"
                    name="acceptHandoff"
                    defaultChecked={saved?.matching?.accept_handoff}
                  />
                  接收本项目业务 Agent 讨论中由人明确转交的反馈
                </label>
              )}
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
    <section className="improvement-queue" aria-label="团队改进队列">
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
      <RsiExperience
        request={request}
        projectId={projectId}
        onChange={reload}
      />
      <ImprovementFindings
        request={request}
        projectId={projectId}
        revision={revision}
      />
      <AgentLessons
        request={request}
        projectId={projectId}
        revision={revision}
      />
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
