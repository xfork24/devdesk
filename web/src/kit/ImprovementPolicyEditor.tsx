import { useContext, useRef, useState } from "react";
import { ActionButton, ActionForm, ActionSelect } from "../sdk/ActionFeedback";
import { DomainProvider } from "../sdk/context";
import type { Request, Row } from "../sdk/rpc-types";
import { useReading } from "./reading-state";

const fields = {
  baseline_ref: "基线流程",
  failure_step: "触发步骤",
  failure_code: "失败代码",
  proposer_ref: "提案 Agent",
  proposal_workflow_ref: "提案流程",
  feedback_workflow_ref: "反馈流程",
};
type Field = keyof typeof fields;
/** Which catalog a field chooses from. The others are plain text. */
const catalogOf: Partial<Record<Field, "agent" | "workflow">> = {
  baseline_ref: "workflow",
  proposer_ref: "agent",
  proposal_workflow_ref: "workflow",
  feedback_workflow_ref: "workflow",
};

function useCatalog(request: Request, projectId: string, kind: string) {
  const read = useReading(request, "query.configuration_index", {
    project_id: projectId,
    kind,
    limit: 1000,
  });
  return { rows: (read.value?.records || []) as Row[], error: read.error };
}

/** One entry of the project's catalog. An entry no longer listed stays selectable. */
function CatalogSelect({
  rows,
  value,
  onChoose,
  empty = "请选择",
  label,
  ...rest
}: {
  label: string;
  rows: Row[];
  value: string;
  onChoose: (id: string) => void;
  empty?: string;
  name: string;
  required?: boolean;
}) {
  return (
    <select
      {...rest}
      aria-label={label}
      value={value}
      onChange={(event) => onChoose(event.target.value)}
    >
      <option value="">{empty}</option>
      {value && !rows.some((row) => row.id === value) && (
        <option value={value}>{value}（不在当前目录中）</option>
      )}
      {rows.map((row) => (
        <option key={row.id} value={row.id}>
          {row.name} · {row.id}
        </option>
      ))}
    </select>
  );
}

/** Edits one strategy of comparing or replacing a workflow, a skill or a personal method. */
export function ImprovementPolicyEditor({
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
  const [sampling, setSampling] = useState(
    Boolean(saved?.delegation?.business_sampling),
  );
  const [pairedChoice, setPaired] = useState(Boolean(rule));
  const [kernelWorkflow, setKernelWorkflow] = useState(false);
  const [consumer, setConsumer] = useState("");
  const [target, setTarget] = useState(
    saved?.platform ? "platform" : saved?.skill ? "skill" : "workflow",
  );
  const [fromFindings, setFromFindings] = useState(
    Boolean(saved?.matching?.sources?.includes("finding")),
  );
  const byFindings = target === "platform" && fromFindings;
  const requiresPairs =
    ((personal || sampling) && target === "skill") ||
    (target === "workflow" && kernelWorkflow);
  const [release, setRelease] = useState(false);
  const releasing = target === "platform" && release;
  const paired =
    target === "platform" ? releasing : requiresPairs || pairedChoice;
  const [lookup, setLookup] = useState<string>(
    saved?.skill?.agent_ref || saved?.proposer_ref || "",
  );
  const [selectedDigest, setSelectedDigest] = useState<string>(
    saved?.skill?.personal?.import_digest || "",
  );
  const workflows = useCatalog(request, projectId, "workflow");
  const agents = useCatalog(request, projectId, "agent");
  const skills = useCatalog(request, projectId, "skill");
  const catalogs = { workflow: workflows.rows, agent: agents.rows };
  const [chosen, setChosen] = useState<Record<string, string>>({
    ...Object.fromEntries(
      Object.keys(catalogOf).map((name) => [name, saved?.[name] || ""]),
    ),
    ...(saved?.skill?.personal && saved.skill.agent_ref
      ? { proposer_ref: saved.skill.agent_ref }
      : {}),
    reviewer: rule?.reviewer_ref || "",
    reviewFlow: rule?.review_workflow_ref || "",
  });
  const choose = (name: string, id: string) =>
    setChosen((held) => ({ ...held, [name]: id }));
  const coverage = useReading(
    request,
    "query.workflow_improvement",
    { project_id: projectId, view: "coverage" },
    (target === "skill" && personal) ||
      (target === "workflow" && kernelWorkflow),
  );
  const handoffs: Row[] = coverage.value?.handoffs || [];
  const handoff =
    target === "workflow" &&
    kernelWorkflow &&
    handoffs.find(
      (row) => JSON.stringify([row.workflow_ref, row.step]) === consumer,
    );
  const roles: Row[] = coverage.value?.roles || [];
  const probes = roles.flatMap((role) =>
    (role.steps as Row[]).map((step) => ({ role, step })),
  );
  const subject = roles.find((role) => role.agent_ref === lookup);
  // A personal method is judged by somebody other than the agent and its proposer.
  const reviewers: Row[] =
    personal && target === "skill" && coverage.value?.reviewers
      ? coverage.value.reviewers.filter(
          (row: Row) => row.id !== lookup && row.id !== subject?.delegate,
        )
      : agents.rows;
  const unread = workflows.error || agents.error || skills.error;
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
    if (
      payload.enabled &&
      payload.delegation?.business_sampling &&
      payload.skill
    ) {
      payload.verification_cases = "@business";
      payload.skill = { ...payload.skill, evaluation_workflow_ref: "@package" };
    }
    delete payload.delegation;
    if (payload.platform) {
      const { package_digest: _digest, ...targetConfig } = payload.platform;
      payload.platform = targetConfig;
    }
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
                  required_skill_refs: form.getAll("skills"),
                  max_attempts: Number(source("attempts")),
                  verification_cases: JSON.parse(source("cases") || "[]"),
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
                if (handoff) {
                  payload.enabled = true;
                  payload.structure = "@handoff";
                  payload.selection_ref = coverage.value?.selection_ref;
                  payload.failure_step = handoff.step;
                  payload.baseline_ref = handoff.workflow_ref;
                  payload.require_human_decision = true;
                } else {
                  payload[target === "workflow" ? "editable_fields" : target] =
                    JSON.parse(source("target"));
                }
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
                if (sampling && target === "skill") {
                  payload.enabled = true;
                  payload.verification_cases = "@business";
                  payload.skill.evaluation_workflow_ref = "@package";
                  payload.require_human_decision = true;
                  payload.failure_step = payload.skill.failure_evidence_step;
                  delete payload.failure_code;
                } else delete payload.delegation;
                delete payload.evaluation;
                if (
                  target === "platform" &&
                  Boolean(payload.platform?.release) !== releasing
                ) {
                  setError("发布授权与目标配置不匹配，请核对发布委托。");
                  setPending(undefined);
                  return;
                }
                if (releasing) payload.require_human_decision = true;
                if (paired) {
                  if (Boolean(source("currency")) !== Boolean(source("cost"))) {
                    setError("币种和费用上限需要同时填写或同时留空。");
                    setPending(undefined);
                    return;
                  }
                  payload.evaluation = {
                    reviewer_ref: source("reviewer"),
                    review_workflow_ref:
                      releasing || (target === "workflow" && kernelWorkflow)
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
            {unread && <p role="alert">没有读到可选的配置：{unread}</p>}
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
                仅接收已归类的问题
                <small>
                  跨项目转交须人工确认。本项目可另行授权按诊断自动立项。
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
                使用内核的流程提案、独立评审和反馈流程
                <small>
                  限定参数值或指定交接步骤。采用交接修订须通过配对验收、独立评审和人工审批。
                </small>
              </label>
            )}
            {target === "workflow" && kernelWorkflow && (
              <label>
                允许改进的交接
                <ActionSelect
                  value={consumer}
                  onChange={(e) => setConsumer(e.target.value)}
                >
                  <option value="">仅允许指定参数值</option>
                  {handoffs.map((row) => {
                    const id = JSON.stringify([row.workflow_ref, row.step]);
                    return (
                      <option key={id} value={id}>
                        {row.workflow_ref} · {row.name}（{row.step}）
                      </option>
                    );
                  })}
                </ActionSelect>
                {handoff && (
                  <small>
                    上游为 {handoff.dependencies.join("、")}
                    。本次将启用该入口，只允许补充现有步骤的交接，不得新增、删除步骤或更换岗位。
                  </small>
                )}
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
                        choose("proposer_ref", role.agent_ref);
                        choose(
                          "baseline_ref",
                          step.workflow_ref ?? coverage.value!.workflow_ref,
                        );
                        fill(
                          "failure_step",
                          step.package_trial?.step ?? step.step,
                        );
                        fill(
                          "target",
                          JSON.stringify(
                            {
                              evaluation_step: step.step,
                              evaluation_port: step.port,
                              ...(step.package_trial
                                ? {
                                    evaluation_workflow_ref: "@package",
                                    failure_evidence_step:
                                      step.package_trial.step,
                                    failure_evidence_port:
                                      step.package_trial.port,
                                  }
                                : step.isolated_trial
                                  ? { evaluation_workflow_ref: "@step" }
                                  : {}),
                            },
                            null,
                            2,
                          ),
                        );
                        setSampling(Boolean(step.package_trial));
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
                          {role.role} · {role.agent} ·{" "}
                          {step.workflow_ref ?? coverage.value!.workflow_ref} ·{" "}
                          {step.name} / {step.port}
                          {step.package_trial
                            ? "（包内隔离验证）"
                            : step.isolated_trial
                              ? "（只读单步验证）"
                              : ""}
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
                  !(
                    handoff && ["baseline_ref", "failure_step"].includes(name)
                  ) &&
                  !(byFindings && name.startsWith("failure_")) &&
                  !(
                    requiresPairs &&
                    ["feedback_workflow_ref", "proposal_workflow_ref"].includes(
                      name,
                    )
                  ),
              )
              .map(([name, text]) => [
                name,
                name === "proposer_ref" && target === "skill" && personal
                  ? "目标业务 Agent"
                  : text,
              ])
              .map(([name, label]) => (
                <label key={name}>
                  {label}
                  {sampling &&
                  target === "skill" &&
                  ["failure_code", "failure_step"].includes(name) ? (
                    <span>由独立验证步骤确定</span>
                  ) : catalogOf[name as Field] ? (
                    <CatalogSelect
                      name={name}
                      label={label}
                      required
                      rows={catalogs[catalogOf[name as Field]!]}
                      value={chosen[name]}
                      onChoose={(id) => {
                        choose(name, id);
                        if (name === "proposer_ref") {
                          setLookup(id);
                          setSelectedDigest("");
                        }
                      }}
                    />
                  ) : (
                    <input
                      name={name}
                      required
                      defaultValue={saved?.[name] || ""}
                    />
                  )}
                </label>
              ))}
            {!(target === "skill" && personal) && (
              <label>
                必需 Skill（可多选）
                <select
                  name="skills"
                  multiple
                  required
                  size={6}
                  key={skills.rows.length}
                  defaultValue={saved?.required_skill_refs || []}
                >
                  {[
                    ...(saved?.required_skill_refs || [])
                      .filter(
                        (id: string) => !skills.rows.some((r) => r.id === id),
                      )
                      .map((id: string) => ({ id, name: "不在当前目录中" })),
                    ...skills.rows,
                  ].map((row: Row) => (
                    <option key={row.id} value={row.id}>
                      {row.name} · {row.id}
                    </option>
                  ))}
                </select>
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
            {!handoff && (
              <label>
                {target === "workflow" ? "允许修改的路径与选项" : "目标配置"}
                （JSON）
                <textarea
                  name="target"
                  key={target}
                  rows={4}
                  required
                  defaultValue={JSON.stringify(
                    saved?.[
                      target === "workflow" ? "editable_fields" : target
                    ] ?? {},
                    null,
                    2,
                  )}
                />
              </label>
            )}
            {target === "skill" && personal && (
              <p>
                目标配置中填写评测步骤 evaluation_step、产物端口
                evaluation_port。对支持隔离的只读步骤自动生成单步验证流程。其他情况请指定独立评测流程
                evaluation_workflow_ref 或验证器步骤 failure_evidence_step
                和端口 failure_evidence_port。
              </p>
            )}
            {target === "skill" && !personal && (
              <p>
                单独委托提案时，请在目标配置中用 agent_ref 指定日常岗位，用
                evaluation_workflow_ref
                指定独立验收流程。已指定独立校验步骤和端口时，可填 @package
                自动匹配唯一的包内验证流程。开启配对评价后，采用结果由下一项正常工作签收。
              </p>
            )}
            {target === "skill" && paired && (
              <label>
                <input
                  type="checkbox"
                  checked={sampling}
                  onChange={(e) => setSampling(e.currentTarget.checked)}
                />
                从本项目的正常任务自动取样并启用。需要包内独立验证、一个首败和四个不同的通过任务，采用前须审批。
              </label>
            )}
            {!(sampling && target === "skill") && (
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
            )}
            {target === "platform" && (
              <label>
                <input
                  type="checkbox"
                  checked={release}
                  onChange={(e) => setRelease(e.target.checked)}
                />
                委托受信服务验证并申请 Host 切换
                <small>
                  需要与目标配置中的 release
                  委托一致。独立评审通过后仍需按制品和环境逐次批准切换。
                </small>
              </label>
            )}
            {(target !== "platform" || releasing) && (
              <>
                <label>
                  <input
                    name="paired"
                    type="checkbox"
                    disabled={requiresPairs || releasing}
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
                      独立评审 Agent
                      <CatalogSelect
                        name="reviewer"
                        label="独立评审 Agent"
                        required
                        rows={reviewers}
                        value={chosen.reviewer}
                        onChoose={(id) => choose("reviewer", id)}
                      />
                    </label>
                    {!releasing &&
                      !(target === "workflow" && kernelWorkflow) && (
                        <label>
                          只读评审流程
                          <CatalogSelect
                            name="reviewFlow"
                            label="只读评审流程"
                            required={!(target === "skill" && personal)}
                            empty={
                              target === "skill" && personal
                                ? "使用内核只读评审流程"
                                : "请选择"
                            }
                            rows={workflows.rows}
                            value={chosen.reviewFlow}
                            onChoose={(id) => choose("reviewFlow", id)}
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
              {(pending.payload.verification_cases === "@business"
                ? 5
                : pending.payload.verification_cases.length) *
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
