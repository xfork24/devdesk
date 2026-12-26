import {
  assignments,
  platformDraft,
  checkDefinition,
  methods,
  sections,
} from "./team-definition.mjs";
import {
  Fragment,
  createElement as h,
  localDateInputValue,
  useDomain,
  uploadMaterial,
  useState,
  useEffect,
} from "/assets/devdesk-ui.mjs";
import {
  DecisionAuthor,
  DecisionCard,
  DecisionOpinion,
  MaterialPicker,
  MaterialDownload,
  WorkflowDelegations,
  ServiceRequests,
  WorkflowStepInput,
  PlanningProgress,
  ManagerSection,
  ManagerSummary,
  ManagerTodo,
  MarkdownPreview,
  ReadingLink,
} from "/assets/devdesk-kit.mjs";

export { sealAttachments as sealMaterials } from "./attachments.mjs";
import {
  Attachments,
  inspectAttachments,
  sealAttachments,
} from "./attachments.mjs";
import { Holdout } from "./holdout.mjs";
import { TargetPicker, ExpansionReview } from "./target.mjs";

// prettier-ignore
const selection=/*DEFAULTS*/null;
const status = {
  approved: "等待安装",
  installed: "已安装",
  activating: "已核对影响范围，正在切换",
  activated: "已激活",
  created: "正在配置项目",
  awaiting_first: "等候首单制表和下载",
  handed_over: "首单已核验，交接完成",
  blocked: "需要处理",
  rolling_back: "正在恢复上线前的版本",
  rolled_back: "已恢复上线前的版本，保留既有数据",
};
const fresh = { fresh: true };
const panel = {
  border: "1px solid #8994a650",
  borderRadius: 10,
  padding: 16,
  margin: "12px 0",
};
const row = {
  display: "flex",
  flexWrap: "wrap",
  gap: 10,
  alignItems: "center",
};
const control = {
  display: "block",
  width: "100%",
  padding: 8,
  boxSizing: "border-box",
  margin: "6px 0 14px",
};
const show = (name, value) =>
  h(
    "details",
    null,
    h("summary", null, name),
    h(
      "pre",
      { style: { whiteSpace: "pre-wrap", overflowWrap: "anywhere" } },
      JSON.stringify(value, null, 2),
    ),
  );
const download = (material) =>
  h(MaterialDownload, { key: material.material_id, material });
function BatchEvidence({ trial }) {
  if (trial?.cases)
    return h(
      "section",
      null,
      h(
        "h4",
        null,
        "隔离核验 · " + (trial.trial_workflow_ref ?? trial.workflow_ref),
      ),
      trial.trial_workflow_ref &&
        trial.trial_workflow_ref !== trial.workflow_ref &&
        h(
          "p",
          null,
          "以上为离线试装入口，正式业务 " +
            trial.workflow_ref +
            " 仍需单独核验。",
        ),
      ...trial.cases.map((c) =>
        h(
          "details",
          { key: c.execution_id },
          h(
            "summary",
            null,
            {
              positive: "正常输入",
              negative: "异常拒收",
              holdout: "独立留样",
              regression: "原业务回归",
            }[c.kind] +
              " · " +
              (c.passed ? "通过" : "需处理"),
          ),
          h("p", null, "执行编号 " + c.execution_id),
          c.reason
            ? h("p", null, c.reason)
            : h(
                "dl",
                null,
                ...Object.entries(c.actual ?? {}).flatMap(([key, v]) => [
                  h("dt", { key }, key),
                  h(
                    "dd",
                    { key: "value-" + key },
                    c.products?.[key]
                      ? download(c.products[key])
                      : typeof v === "object"
                        ? JSON.stringify(v)
                        : String(v),
                  ),
                ]),
              ),
        ),
      ),
    );
  const evidence = trial?.batch_evidence;
  if (!evidence) return null;
  return h(
    "details",
    null,
    h("summary", null, "公开样本的批次核验记录"),
    h(
      "p",
      null,
      "隔离试装使用原始输入，每批发起两次相同的启动请求。以下记录可核对执行编号、拒收原因和成品来源。网页操作和修改原表后的结果需另行验证。",
    ),
    ...[
      ["wrong_day", "报表日与输入不符，核对拒因和零交付"],
      ["corrected", "修正报表日，核对成品"],
      ["resubmitted", "同日重交原表，核对两版成品取回"],
    ].map(([key, label]) =>
      h("p", { key }, label, " · ", download(evidence[key])),
    ),
  );
}
function RevisionSource({ previous }) {
  if (!previous) return null;
  try {
    const record = JSON.parse(previous);
    if (!record.workbook || !record.release_id || !record.sha256)
      throw new Error();
    return h(
      "section",
      { style: { overflowWrap: "anywhere" } },
      h(
        "p",
        null,
        "关联原成品 " + record.workbook + " · 摘要 " + record.sha256,
      ),
      show("查看原事项与发布依据", record),
    );
  } catch {
    return h("p", null, "原事项说明 " + previous);
  }
}

const packageSections = {
  objects: "业务对象与关系",
  roles: "角色与职责",
  workflows: "业务流程与人工决定",
  capabilities: "能力与缺口",
  deliveries: "交付与规范",
  acceptance: "验收场景",
};

function Inspection({ result }) {
  const unread = result.materials.filter(
    (item) => item.unsupported || item.error,
  );
  return h(
    "section",
    null,
    h(
      "p",
      { role: "status" },
      "已检查 " +
        result.materials.length +
        " 份材料。" +
        (unread.length
          ? "其中 " + unread.length + " 份仅保存原件，请补充说明。"
          : "请核对识别内容和截断提示。"),
    ),
    unread.length > 0 &&
      h(
        "ul",
        null,
        ...unread.map((item, i) =>
          h("li", { key: i }, item.name + " · " + (item.error || item.reason)),
        ),
      ),
    show("查看识别的内容和位置", result),
  );
}

const serviceFlows = [];
const lifecycle = "domain-onboarding.lifecycle";
// Every call below addresses the exact (service, version) pair the installed
// package declares; build.py checks this against services/lifecycle/service.json.
const lifecycleVersion = 2;
// A matter's entity type and the workflow it starts are versioned apart: the
// onboarding:11 type (its schema) starts the onboarding:19 workflow.
const unifiedType = "domain-onboarding.onboarding:11";
const unifiedFlow = "domain-onboarding.onboarding:22";
const unifiedTypes = [unifiedType];
// The workflow each type starts.
const flowOf = (type) => (type === unifiedType ? unifiedFlow : type);
// A project may keep any revision since 12, the first that is submitted as a service.
const isServiceEntry = (workflow) => {
  const [identity, revision] = String(workflow ?? "").split(":");
  return (
    unifiedTypes.includes(workflow) ||
    (identity === "domain-onboarding.onboarding" && Number(revision) >= 12)
  );
};
// The package workflow a selection starts. A project may have put its own in that place.
const entryOf = (data) => data.base_workflow_ref ?? data.workflow_ref;
const handoffType = "domain-onboarding.handoff:1";
const expansionType = "domain-onboarding.expansion:1";
const generalType = "domain-onboarding.application:1";
// Only an explicit submission can initialize a new project's selection.
// Re-read after capturing the revision so a concurrent choice wins.
async function ensureConfiguration(request, scope, id, read) {
  const selected = await read();
  if (selected) return selected;
  const project = (
    await request(
      "query.workspace",
      {
        project_id: scope.project_id,
        domain_epoch: scope.epoch,
      },
      fresh,
    )
  ).active_project;
  if (project?.id !== scope.project_id) throw Error("请重新选择项目。");
  const concurrent = await read();
  if (concurrent) return concurrent;
  await request("project.configuration.update", {
    project_id: scope.project_id,
    domain_epoch: scope.epoch,
    target: scope.project_id,
    expected_revision: project.revision,
    payload: {
      ...(await request(
        "query.configuration_defaults",
        {
          project_id: scope.project_id,
          view: "selection",
        },
        fresh,
      )),
      source_configuration_id: null,
    },
    command_id: "intake-config-" + id,
  });
  const current = await read();
  if (!current) throw Error("请先为项目选择接入规范。");
  return current;
}
function NewMatter({
  unified,
  request,
  scope,
  open,
  busy,
  draft,
  close,
  launchError,
}) {
  const [id, setId] = useState(() => crypto.randomUUID());
  const [form, setForm] = useState(
    () =>
      draft?.data ?? {
        title: "",
        request: "",
        day: localDateInputValue(),
        destination: "",
        previous: "",
      },
  );
  const { route, authorizeDelegation } = useDomain();
  const [expanding, setExpanding] = useState(
    !draft && Boolean(route.params.from_domain),
  );
  const [modify, setModify] = useState(false);
  const [frontend, setFrontend] = useState("workbench");
  // Names people read in the workbench: the package name (new package only)
  // and the service tab name. They become part of the acceptance criteria.
  const [packageTitle, setPackageTitle] = useState("");
  const [serviceTitle, setServiceTitle] = useState("");
  const [repositoryMode, setRepositoryMode] = useState("create");
  const [repositoryName, setRepositoryName] = useState("");
  const [repositoryPrivate, setRepositoryPrivate] = useState(true);
  const [mode, setMode] = useState("none");
  const [approval, setApproval] = useState("interactive");
  // Nobody attends a silent request, so its developing project is authorized
  // before it is submitted. Any later change of the form is checked again.
  const [authorized, setAuthorized] = useState(false);
  // The project whose authorizations are granted. They do not depend on the form.
  const [granted, setGranted] = useState("");

  const [baseline, setBaseline] = useState(null);
  const [business, setBusiness] = useState("");
  const [report, setReport] = useState(Boolean(draft));
  const [files, setFiles] = useState(draft?.data.references ?? []);
  const [books, setBooks] = useState(draft?.data.materials ?? []);
  const [uploads, setUploads] = useState({});
  const [region, setRegion] = useState();
  const [inspection, inspect] = useState(null);
  const [error, setError] = useState("");
  const [checking, setChecking] = useState(false);
  const disabled = busy || checking || Object.values(uploads).some(Boolean);
  const samples = report ? books.filter(Boolean) : [];
  const all = [...samples, ...files];
  function changed() {
    setId(crypto.randomUUID());
    setError("");
    setAuthorized(false);
  }
  // What the lifecycle service gets, the same for the check and the submission.
  function serviceInput(repositoryRequest) {
    const names = {
      ...(packageTitle.trim() && !expanding
        ? { package_title: packageTitle.trim() }
        : {}),
      ...(serviceTitle.trim() ? { service_title: serviceTitle.trim() } : {}),
    };
    return {
      title: form.title.trim(),
      request:
        form.request.trim() +
        (region ? "\n请核对图片区域 " + JSON.stringify(region) : ""),
      intent: expanding ? (modify ? "modify" : "add") : "create",
      frontend,
      repository_request: repositoryRequest,
      delivery_modes: mode === "both" ? ["none", "interactive"] : [mode],
      ...(approval === "silent" && { approval_mode: approval }),
      ...(Object.keys(names).length ? { naming: names } : {}),
      ...(expanding
        ? {
            target: {
              business_id: business,
              baseline_ref: baseline?.digest,
            },
          }
        : {}),
    };
  }
  const repository = () => ({
    mode: repositoryMode,
    repository: repositoryName.trim(),
    private: repositoryPrivate,
  });
  /** Opens the authorization in the main workbench and says whether every check
   * before acceptance passes. */
  async function authorize() {
    // An older workbench has no such prompt; the Host still refuses a request
    // with gaps and names them.
    if (!authorizeDelegation) return true;
    const readiness = await authorizeDelegation({
      service: lifecycle,
      version: lifecycleVersion,
      input: serviceInput(repository()),
    });
    const { ready } = readiness;
    setAuthorized(ready);
    setGranted(readiness.authorized ? scope.project_id : "");
    return ready;
  }
  async function prepare() {
    setError("");
    setChecking(true);
    try {
      // Somebody attends the other requests and can still authorize later.
      if (!(await authorize()) && approval === "silent")
        setError("受理前检查还有缺项，补齐后才能提交静默申请。");
    } catch (e) {
      setError(e.message);
    } finally {
      setChecking(false);
    }
  }
  const input = (field, label, type = "text", placeholder = "") =>
    h(
      "label",
      null,
      label,
      h(type === "textarea" ? "textarea" : "input", {
        type,
        rows: 4,
        disabled: busy || checking,
        required: field === "title" || field === "request",
        value: form[field],
        placeholder,
        onChange: (e) => {
          setForm({ ...form, [field]: e.target.value });
          changed();
        },
      }),
    );
  async function peek() {
    setError("");
    setChecking(true);
    try {
      inspect(await inspectAttachments(request, scope, all));
    } catch (e) {
      setError(e.message);
    } finally {
      setChecking(false);
    }
  }
  const picker = (key, label, props) =>
    h(MaterialPicker, {
      key,
      label,
      projectId: scope.project_id,
      disabled: busy || checking,
      onBusyChange: (v) => setUploads((old) => ({ ...old, [key]: v })),
      ...props,
    });
  async function submit(event) {
    event.preventDefault();
    if (disabled) return;
    setError("");
    setChecking(true);
    try {
      const repositoryRequest =
        unified && !draft && !report ? repository() : undefined;
      if (
        repositoryRequest &&
        !/^[A-Za-z0-9_.-]+\/[A-Za-z0-9_.-]+$/.test(repositoryRequest.repository)
      )
        throw Error(
          "请填写仓库名称，格式为 GitHub 账号或组织/仓库名，例如 my-team/domain-package。",
        );
      if (unified && !draft && !report) {
        if (expanding && !baseline) throw Error("请先选择业务基线。");
        const selected = await ensureConfiguration(
          request,
          scope,
          id,
          async () =>
            (
              await request(
                "query.project_configuration",
                {
                  project_id: scope.project_id,
                  view: "selection",
                },
                fresh,
              )
            ).configuration,
        );
        if (!isServiceEntry(entryOf(selected.data)))
          throw Error(
            "项目选用的 Standard 不以领域接入为入口流程，请在「项目设置」改选后再提交。",
          );
        if (approval === "silent" && !authorized && !(await authorize()))
          throw Error("受理前检查还有缺项，补齐后才能提交静默申请。");
        const { request_id } = await request("service.submit", {
          project_id: scope.project_id,
          service: lifecycle,
          version: lifecycleVersion,
          request_key: id,
          interaction_mode: "interactive",
          files: await sealAttachments(scope.project_id, files, id),
          input: serviceInput(repositoryRequest),
        });
        changed();
        setFiles([]);
        setForm({ ...form, title: "", request: "" });
        setPackageTitle("");
        setServiceTitle("");
        await open({ id: request_id, service: lifecycle });
        return;
      }
      if (expanding) {
        if (!baseline) throw Error("请先选择已有包并等待读取基线。");
        if (baseline.businesses.some((x) => x.id === business))
          throw Error("业务标识已存在，请为新增业务指定不同的标识。");
        const live = await request(
          "query.domain.extension_targets",
          { ...scope, target_digest: baseline.digest },
          fresh,
        );
        if (
          live.active !== baseline.active ||
          live.signature !== baseline.signature
        )
          throw Error("原包基线已变化，请刷新基线后重试。");
      }
      let snapshot = baseline;
      let documents = files;
      if (expanding) {
        const inventory = new File(
          [JSON.stringify(baseline)],
          "原包公开目录与已签署定义.json",
          { type: "application/json" },
        );
        if (inventory.size > 6144) {
          const reference = await uploadMaterial(
            scope.project_id,
            inventory,
            "package-baseline",
            { commandId: id + "-baseline" },
          );
          documents = [reference, ...files];
          const { id: domain, digest, version, active, signature } = baseline;
          snapshot = {
            id: domain,
            digest,
            version,
            active,
            signature,
            inventory: reference,
          };
        }
      }
      const attachments = await sealAttachments(
        scope.project_id,
        documents,
        id,
      );
      const brief = {
        title: form.title.trim(),
        request:
          form.request.trim() +
          (region ? "\n请核对图片区域 " + JSON.stringify(region) : ""),
      };
      const data = report
        ? { ...form, ...brief, materials: samples, references: attachments }
        : {
            ...brief,
            ...(repositoryRequest && { repository_request: repositoryRequest }),
            materials: attachments,
            ...(expanding && { business, baseline: snapshot }),
          };
      await open(
        {
          id: draft?.id ?? id,
          ...(draft && { draft, editCommand: id }),
          type_ref: report
            ? "domain-onboarding.matter:1"
            : unified
              ? unifiedType
              : expanding
                ? expansionType
                : generalType,
          data,
        },
        true,
      );
    } catch (e) {
      setError(e.message);
    } finally {
      setChecking(false);
    }
  }
  return h(
    "form",
    { className: "intake-card intake-stack", onSubmit: submit },
    h(
      "div",
      null,
      h("h3", null, draft ? "核对关联修订" : "发起接入"),
      h(
        "p",
        null,
        draft
          ? "请补充当前样例和修订要求。提交后重新讨论并分别签署，原交接记录不变。"
          : "从一次真实工作讲起。分析师会核对材料、追问关键细节，再和你确认业务对象、角色、流程、交付与验收条件。",
      ),
    ),
    !report &&
      h(
        "details",
        { className: "intake-guide" },
        h("summary", null, "领域包会定义什么？"),
        h(
          "p",
          null,
          "一份领域包定义描述团队如何完成一类业务，包括" +
            Object.values(packageSections).join("、") +
            "。",
        ),
        h(
          "p",
          null,
          "例如，手写记录转报告需要说明谁核对模糊数字、怎样处理缺项、报告交给谁，以及如何用原件验收。",
        ),
        h(
          "p",
          null,
          "分析师访谈后，架构师整理草案，独立评审核对反例，再由你确认定义。开发和上线另行决定。",
        ),
      ),
    draft && h(RevisionSource, { previous: draft.data.previous }),
    h(
      "div",
      { className: "intake-files-grid" },
      input("title", "事项名称", "text", "例如 合同归档整理"),
      !draft &&
        h(
          "label",
          null,
          "接入目标",
          h(
            "select",
            {
              value: report
                ? "report"
                : expanding
                  ? modify
                    ? "modify"
                    : "expansion"
                  : "discovery",
              disabled,
              onChange: (e) => {
                setReport(e.target.value === "report");
                setExpanding(["expansion", "modify"].includes(e.target.value));
                setModify(e.target.value === "modify");
                setBusiness("");
                setBaseline(null);
                inspect(null);
                changed();
              },
            },
            h(
              "option",
              { value: "discovery" },
              "新建领域包 · 梳理业务并定义领域包",
            ),
            h("option", { value: "expansion" }, "向已有领域包新增业务"),
            unified && h("option", { value: "modify" }, "修改已有业务规则"),
            !unified &&
              h("option", { value: "report" }, "双表制表 · 试装与上线"),
          ),
        ),
      unified &&
        !draft &&
        !expanding &&
        h(
          "label",
          null,
          "领域包名",
          h("input", {
            value: packageTitle,
            maxLength: 64,
            placeholder: "工作台显示的领域包名称，如：合同管理",
            onChange: (e) => {
              setPackageTitle(e.target.value);
              changed();
            },
          }),
        ),
      unified &&
        !draft &&
        h(
          "label",
          null,
          modify ? "领域服务名（改名时填写）" : "领域服务名",
          h("input", {
            value: serviceTitle,
            maxLength: 64,
            placeholder: "页签显示的服务名称，如：合同归档",
            onChange: (e) => {
              setServiceTitle(e.target.value);
              changed();
            },
          }),
        ),
      unified &&
        !draft &&
        h(
          "label",
          null,
          "服务使用方式",
          h(
            "select",
            {
              value: frontend,
              onChange: (e) => {
                setFrontend(e.target.value);
                changed();
              },
            },
            ...Object.entries({
              external: "外部应用调用",
              internal: "内部验证",
              workbench: "平台通用工作台",
              headless: "仅服务 API",
            }).map(([value, label]) =>
              h("option", { key: value, value }, label),
            ),
          ),
        ),
      unified &&
        !draft &&
        h(
          "label",
          null,
          "业务交付模式",
          h(
            "select",
            {
              value: mode,
              onChange: (e) => {
                setMode(e.target.value);
                changed();
              },
            },
            ...Object.entries({
              none: "无需审核",
              interactive: "交互确认",
              both: "两种均支持",
            }).map(([value, label]) =>
              h("option", { key: value, value }, label),
            ),
          ),
        ),
      unified &&
        !draft &&
        !report &&
        h(
          "label",
          null,
          "审批方式",
          h(
            "select",
            {
              value: approval,
              disabled,
              onChange: (e) => {
                setApproval(e.target.value);
                changed();
              },
            },
            h("option", { value: "interactive" }, "由我接纳每个必要审批"),
            h("option", { value: "silent" }, "静默 · 授权主管按验收意见决定"),
          ),
        ),
      report && input("day", "示例业务日（可选）", "date"),
    ),
    unified &&
      !draft &&
      !report &&
      h(
        "p",
        null,
        approval === "silent"
          ? "提交即由你授权主管代为决定本申请及其研发委托的审批，没有期限，可随时撤销。每次决定都记为主管受托决定，不记为你的签署。"
          : "每个必要审批都先由平台检查和独立评审给出意见。意见为接纳时才请你决定，首单由试点人员亲手办理，都没有期限。",
      ),
    unified &&
      !draft &&
      !report &&
      authorizeDelegation &&
      h(
        "p",
        { style: row },
        h(
          "button",
          { type: "button", disabled, onClick: prepare },
          "核对并授权研发项目",
        ),
        h(
          "span",
          { role: "status" },
          approval === "silent"
            ? authorized
              ? "研发项目已授权，受理前检查全部通过。"
              : "静默申请需要先选定研发项目并授权，提交时也会再检查一次。"
            : granted === scope.project_id
              ? "研发项目已授权。"
              : "建议先授权：分析阶段要做技术探索时，没有授权会停下等待。也可以先提交，到研发授权时再办。",
        ),
      ),
    expanding &&
      route.params.from_project &&
      baseline?.id === route.params.from_domain &&
      h(
        "p",
        null,
        "来源项目 ",
        route.params.from_project,
        " · 仅用于选择试点。项目材料与私有配置不会自动转交。",
      ),
    expanding &&
      h(TargetPicker, {
        modify,
        scope,
        request,
        disabled,
        desired: route.params.from_domain,
        business,
        update: (value) => {
          setBaseline(value);
          changed();
        },
        edit: (value) => {
          setBusiness(value);
          changed();
        },
      }),
    input(
      "request",
      "平时怎么做，怎样算做对了？",
      "textarea",
      "谁发起、提供什么、交给谁？可以举一个成功的例子，再说说遇到例外怎么办。",
    ),
    unified &&
      !draft &&
      !report &&
      h(
        "fieldset",
        null,
        h("legend", null, "开发仓库"),
        h(
          "label",
          null,
          "仓库方式",
          h(
            "select",
            {
              value: repositoryMode,
              disabled,
              onChange: (e) => {
                setRepositoryMode(e.target.value);
                changed();
              },
            },
            h("option", { value: "create" }, "新建仓库"),
            h("option", { value: "reuse" }, "复用已有仓库"),
          ),
        ),
        h(
          "label",
          null,
          "GitHub 账号或组织 / 仓库名",
          h("input", {
            value: repositoryName,
            required: true,
            disabled,
            placeholder: "my-team/domain-package",
            onChange: (e) => {
              setRepositoryName(e.target.value);
              changed();
            },
          }),
        ),
        repositoryMode === "create" &&
          h(
            "label",
            null,
            h("input", {
              type: "checkbox",
              checked: repositoryPrivate,
              disabled,
              onChange: (e) => {
                setRepositoryPrivate(e.target.checked);
                changed();
              },
            }),
            "创建私有仓库",
          ),
        h(
          "p",
          null,
          repositoryMode === "create"
            ? "提交需求即授权工程岗位使用平台已连接的 GitHub 账号创建此仓库，后续无需手工建仓。"
            : "工程岗位会核对这个仓库并在其中开发，不会创建或覆盖仓库。",
        ),
      ),
    report &&
      h(
        "div",
        null,
        h(
          "p",
          null,
          "制表专项可指定用于试算的工作簿。其他原件和参考资料请在下方一起添加。",
        ),
        h(
          "div",
          { className: "intake-files-grid" },
          ...["第一份输入", "第二份输入", "空白模板（可选）"].map((label, i) =>
            picker(i, label, {
              purpose: i === 2 ? "template" : "input",
              accept: ".xlsx",
              multiple: false,
              value: books[i] ? [books[i]] : [],
              onChange: (next) => {
                setBooks((old) => {
                  const revised = old.slice();
                  revised[i] = next[0];
                  return revised;
                });
                inspect(null);
                changed();
              },
            }),
          ),
        ),
      ),
    h(
      "div",
      null,
      picker(
        "documents",
        report ? "成品样例、图片和说明" : "业务材料（可选）",
        {
          value: files,
          purpose: "reference",
          multiple: true,
          accept: "",
          paged: true,
          onRegion: (value) => {
            setRegion(value);
            changed();
          },
          onChange: (next) => {
            setFiles(next);
            if (!next.includes(region?.material)) setRegion(undefined);
            inspect(null);
            changed();
          },
        },
      ),
      h(
        "p",
        null,
        "可拖入或多次选择任意格式的文件，单个文件最多 64 MiB。无法自动识别的材料将保留原件，可补充文字说明。",
      ),
    ),
    h(
      "div",
      { className: "intake-actions" },
      h(
        "div",
        { className: "intake-files" },
        h(
          "button",
          { type: "button", onClick: peek, disabled: disabled || !all.length },
          "检查材料",
        ),
        h(
          "small",
          { "aria-live": "polite" },
          all.length
            ? "已添加 " + all.length + " 份材料"
            : "可以只提交文字说明",
        ),
      ),
      draft &&
        h("button", { type: "button", disabled, onClick: close }, "取消编辑"),
      h(
        "button",
        {
          className: "primary",
          disabled:
            disabled ||
            !form.title.trim() ||
            !form.request.trim() ||
            (report && ((books[1] && !books[0]) || (books[2] && !books[1]))),
        },
        draft ? "确认提交关联修订" : "提交给业务分析师",
      ),
    ),
    (error || launchError) && h("p", { role: "alert" }, error || launchError),
    inspection && h(Inspection, { result: inspection }),
    report &&
      h(
        "details",
        null,
        h("summary", null, "开发协作（可选）"),
        input("destination", "受托项目编号"),
      ),
  );
}
function PlatformDraft({ decision, intake }) {
  const [project, setProject] = useState("");
  const [repo, setRepo] = useState("");
  const [base, setBase] = useState("");
  const ready = project.trim() && repo.trim() && base.trim();
  return h(
    "details",
    null,
    h("summary", null, "平台项目 Feature 草案（请审核可共享范围）"),
    h(
      "p",
      null,
      "从软件开发包的目标项目取得编号及仓库，核对基线。仅复制已获准共享的草案，在目标项目预填并审核后创建 Feature。",
    ),
    h(
      "div",
      { style: row },
      ...[
        [project, setProject, "平台项目编号"],
        [repo, setRepo, "目标仓库"],
        [base, setBase, "基线提交"],
      ].map(([value, set, label]) =>
        h(
          "label",
          { key: label },
          label,
          h("input", {
            style: control,
            value,
            onChange: (e) => set(e.target.value),
          }),
        ),
      ),
    ),
    ready &&
      h("textarea", {
        readOnly: true,
        rows: 10,
        style: { width: "100%" },
        "aria-label": "平台 Feature 草案",
        value: JSON.stringify(
          platformDraft(
            decision,
            intake,
            project.trim(),
            repo.trim(),
            base.trim(),
          ),
          null,
          2,
        ),
      }),
  );
}
/** What each side has to build, limited to what this revision adds or changes. */
function definitionTasks({ data }) {
  const tasks = assignments(data.blueprint);
  if (!data.extension) return tasks;
  const revised = new Set([...data.extension.added, ...data.extension.changed]);
  return Object.fromEntries(
    Object.entries(tasks).map(([target, items]) => [
      target,
      items.filter((item) => revised.has(item.id)),
    ]),
  );
}
/** What a signed definition still allows: granting development and passing on platform gaps. */
function DefinitionFollowUp({ decision, intake, handoff, busy }) {
  const [destination, setDestination] = useState(
    decision.data.extension?.engineering ?? "",
  );
  const [environment, setEnvironment] = useState("");
  if (
    !decision.data.blueprint ||
    !decision.signed ||
    decision.status !== "completed" ||
    !decision.confirmation_id ||
    decision.withdrawn ||
    decision.invalidated
  )
    return null;
  const tasks = definitionTasks(decision);
  return h(
    "section",
    null,
    tasks.platform.length > 0 &&
      h(PlatformDraft, { decision, intake, key: decision.confirmation_id }),
    decision.authorization &&
      h(
        "p",
        { role: "status" },
        "已授权研发项目 " +
          decision.authorization.destination +
          " · " +
          decision.authorization.environment +
          " · 仅公开说明和合成样例。若工程师正在等待补充，请到业务讨论答复原问题。",
      ),
    handoff &&
      !decision.authorization &&
      tasks.domain.length > 0 &&
      h(
        "details",
        null,
        h(
          "summary",
          null,
          decision.unified
            ? "研发授权 · 仅共享公开说明和合成样例"
            : "交给领域包工程师",
        ),
        h(
          "p",
          null,
          "核对接收项目与允许共享的内容。工程师将依据本次签署发起研发委托，平台缺口另行受理。",
        ),
        h(
          "div",
          { style: row },
          ...[
            [destination, setDestination, "软件开发项目编号"],
            [environment, setEnvironment, "目标环境与共享范围"],
          ].map(([value, set, label]) =>
            h(
              "label",
              { key: label },
              label,
              h("input", {
                value,
                readOnly: Boolean(
                  decision.data.extension && set === setDestination,
                ),
                style: control,
                onChange: (e) => set(e.target.value),
              }),
            ),
          ),
          h(
            "button",
            {
              type: "button",
              disabled: busy || !destination.trim() || !environment.trim(),
              onClick: () =>
                handoff(decision, destination.trim(), environment.trim()),
            },
            decision.unified
              ? "授权此项目在当前接入中研发"
              : "启动或继续研发交接",
          ),
        ),
      ),
    !tasks.domain.length &&
      !tasks.platform.length &&
      h("p", null, "无工程缺口，可用 SDK 核对配置并构建。"),
  );
}
function DefinitionPanel({
  intake,
  decision,
  issues,
  handoff,
  busy,
  baseline,
}) {
  const plan = decision.data.blueprint;
  if (issues.length)
    return h(
      "div",
      { role: "alert" },
      "请退回修订后重新复核",
      h("ul", null, ...issues.map((v, i) => h("li", { key: i }, v))),
    );
  const tasks = definitionTasks(decision);
  return h(
    "section",
    { style: panel },
    h(
      "h4",
      null,
      plan.domain +
        " · 定义 v" +
        plan.revision +
        " · " +
        (plan.mode === "team" ? "团队包" : "轻量包"),
    ),
    h(
      "p",
      null,
      "L0/L1 可复用/配置 " +
        tasks.managed.length +
        " 项，待 L2 领域开发 " +
        tasks.domain.length +
        " 项，待 L0/L1 平台建设 " +
        tasks.platform.length +
        " 项。环境与授权须另行验证。",
    ),
    decision.data.extension &&
      h(ExpansionReview, { extension: decision.data.extension, baseline }),
    ...Object.entries(sections).map(([key, title]) =>
      h(
        "details",
        { key },
        h("summary", null, key + " " + title),
        ...plan.items
          .filter((x) => x.id.startsWith(key + "."))
          .map((x) =>
            h(
              "article",
              { key: x.id, style: panel },
              h("strong", null, x.id + " · " + x.title),
              h("p", null, methods[x.method] + " · " + x.owner),
              h("p", null, "依据　" + x.evidence),
              h("p", null, "验收　" + x.acceptance),
              x.links.length > 0 && h("p", null, "关联　" + x.links.join("、")),
              x.refs.length > 0 && h("p", null, "实现　" + x.refs.join("、")),
            ),
          ),
      ),
    ),
    decision.data.verification &&
      h(
        "details",
        null,
        h("summary", null, "核对验收样例与首单判定"),
        h(
          "p",
          null,
          decision.data.verification.workflow_ref +
            " · " +
            decision.data.verification.result_fields.join("、"),
        ),
        ...decision.data.verification.cases.map((v, i) =>
          h("div", { key: i }, show("样例 " + (i + 1) + " · " + v.kind, v)),
        ),
      ),
    show("查看结构化定义", plan),
    h(DefinitionFollowUp, { decision, intake, handoff, busy }),
  );
}
// Who authorised the manager to decide, and the one way to take it back.
function SilentGrant({ grant, root, scope, request, refresh }) {
  const [command] = useState(() => crypto.randomUUID());
  const [failure, fail] = useState("");
  const [busy, wait] = useState(false);
  if (!grant) return null;
  if (grant.revoked_at)
    return h(
      "p",
      { role: "status" },
      "静默授权已撤销，之后由人决定。已作出的决定不变。",
    );
  async function revoke() {
    wait(true);
    fail("");
    try {
      await request("workflow.approval.revoke", {
        project_id: scope.project_id,
        domain_epoch: scope.epoch,
        target: root,
        command_id: command,
      });
      await refresh();
    } catch (e) {
      fail(e.message);
    } finally {
      wait(false);
    }
  }
  return h(
    "section",
    null,
    h(
      "p",
      null,
      "由 " +
        grant.granted_by.subject_id +
        " 授权主管按验收意见决定，包括受托研发。",
    ),
    h(
      "button",
      { type: "button", disabled: busy, onClick: revoke },
      "撤销静默授权",
    ),
    failure && h("p", { role: "alert" }, failure),
  );
}
/** Taking a signature back, and what became of one that was. */
function Withdrawal({ decision, request, scope, refresh }) {
  const { kind } = decision;
  const [withdrawId] = useState(() => crypto.randomUUID());
  const [reason, setReason] = useState("");
  const [failure, fail] = useState("");
  const [busy, wait] = useState(false);
  const withdrawn = decision.withdrawn || decision.invalidated;
  async function withdraw() {
    wait(true);
    fail("");
    try {
      await request("workflow.release.withdraw", {
        project_id: scope.project_id,
        domain_epoch: scope.epoch,
        root: decision.instance_id,
        command_id: withdrawId,
        confirmation_id: decision.confirmation_id,
        output: decision.output,
        reason: reason.trim(),
      });
      await refresh();
    } catch (e) {
      fail(e.message);
    } finally {
      wait(false);
    }
  }
  return h(
    "div",
    null,
    decision.withdrawn &&
      h(
        "p",
        null,
        "撤回原因 " +
          decision.withdrawal.reason +
          (kind === "definition"
            ? "。定义已撤回，原版保留供追溯。"
            : "。已签版本保留供追溯。请发起关联修订，已激活的试点请从上线记录核对后回退。"),
      ),
    decision.invalidated &&
      h("p", null, "原签署仅供追溯，继续办理请发起关联修订。"),
    decision.withdrawable &&
      !withdrawn &&
      h(
        "details",
        null,
        h("summary", null, "撤回本次签署"),
        h(
          "p",
          null,
          kind === "definition"
            ? "撤回后，此版定义仅供追溯。"
            : "撤回后不能继续使用本次签署。试运行将停止接收新业务，已经生效的变更须单独回退。",
        ),
        h(
          "label",
          null,
          "撤回原因",
          h("textarea", {
            value: reason,
            maxLength: 2048,
            disabled: busy,
            onChange: (e) => setReason(e.target.value),
          }),
        ),
        h(
          "button",
          {
            type: "button",
            disabled: busy || !reason.trim(),
            onClick: withdraw,
          },
          "确认撤回本次签署",
        ),
      ),
    failure && h("p", { role: "alert" }, failure),
  );
}
function decisionState(decision) {
  if (decision.withdrawn) return "已撤回";
  if (decision.invalidated) return "上游签署已撤回";
  if (decision.status === "completed") return "已确认";
  return decision.signed ? "已签署，等待接纳" : "待确认";
}
const clock = (at) =>
  Number.isFinite(at) && at > 0 ? new Date(at).toLocaleString() : undefined;
const noted = (...parts) => parts.filter(Boolean).join(" · ");
/** What each confirmation settles, in the words of the person who asked for the package. */
const confirmations = {
  definition: [
    "确认领域包定义",
    "确认要做什么：业务范围、规则和验收样例。之后按这一版研发。",
  ],
  requirements: [
    "确认完整需求",
    "确认要做什么：业务说明和样本试算结果。之后按这一版构建。",
  ],
  acceptance: [
    "确认试装验收结果",
    "确认做得对不对：隔离试装的实际结果符合已确认的定义。",
  ],
  release: [
    "批准上线",
    "确认可以用了：同意把这一版装到目标领域，并开始办理首单。",
  ],
};
/** One confirmation on the record. Its full text and evidence are read on the documents page. */
function Confirmation({
  decision,
  owner,
  request,
  scope,
  refresh,
  handoff,
  launching,
}) {
  const [title, meaning] = confirmations[decision.kind] ?? [decision.name];
  const delegated = decision.decided_by?.kind === "delegate";
  const valid = !decision.withdrawn && !decision.invalidated;
  return h(
    ManagerSection,
    {
      title,
      note: noted(
        delegated && decision.signed && valid
          ? "主管受托确认"
          : decisionState(decision),
        clock(decision.at),
      ),
    },
    meaning && h("p", null, meaning),
    decision.decided_by &&
      valid &&
      h("p", null, h(DecisionAuthor, { by: decision.decided_by })),
    decision.data.summary &&
      h("p", { style: { whiteSpace: "pre-wrap" } }, decision.data.summary),
    h(
      "p",
      null,
      h(
        ReadingLink,
        {
          detail: "documents",
          projectId: scope.project_id,
          ownerId: owner,
          target: {
            output_id: decision.output,
            instance_id: decision.instance_id,
            execution_id: decision.execution_id,
          },
        },
        "在材料页查看全文与依据",
      ),
    ),
    decision.kind === "definition" &&
      h(DefinitionFollowUp, {
        decision,
        intake: scope.project_id,
        handoff,
        busy: launching,
      }),
    h(Withdrawal, { decision, request, scope, refresh }),
  );
}
function Decision({
  baseline,
  request,
  scope,
  decision,
  builds,
  holdout,
  refresh,
  handoff,
  launching,
}) {
  const issues =
    decision.kind === "definition" && decision.data.blueprint
      ? checkDefinition(decision.data.blueprint)
      : [];
  const [view, showResult] = useState(null);
  const [failure, fail] = useState("");
  const [busy, wait] = useState(false);
  const { name, kind, data, status, output } = decision;
  const [approvalId] = useState(() => crypto.randomUUID());
  const withdrawn = decision.withdrawn || decision.invalidated;
  const [sent, markSent] = useState(false);
  const candidate = builds?.find(
    ({ value }) =>
      (!data.build_id || value.build_id === data.build_id) &&
      value.archive.sha256 === data.archive_sha256 &&
      (kind === "acceptance"
        ? value.sample.sha256 === data.sample_sha256
        : value.review_digest === data.review_digest),
  )?.value;
  const label = {
    definition: "确认领域包定义",
    requirements: "确认本版完整需求",
    acceptance: "确认本次业务验收结果",
    release: "批准此版本上线",
  }[kind];
  // Accepting H1 also grants the default development scope: the named internal project,
  // the managed environment and synthetic data. The grant is written once the step is
  // accepted, for this exact round only. A wider scope is asked for separately.
  const delegates =
    kind === "definition" &&
    decision.unified &&
    data.delivery_route === "delegated" &&
    Boolean(handoff);
  const [team, setTeam] = useState(data.extension?.engineering ?? "");
  const [included, include] = useState(null);
  const signedNow =
    decision.signed &&
    status === "completed" &&
    decision.confirmation_id &&
    !withdrawn &&
    !decision.authorization;
  useEffect(() => {
    if (!delegates || !signedNow || launching) return;
    if (included?.execution !== decision.execution_id) return;
    include(null);
    handoff(decision, included.team, "managed");
  }, [delegates, signedNow, launching, included, decision.execution_id]);
  async function confirm() {
    if (issues.length) return;
    wait(true);
    fail("");
    try {
      await request("workflow.step.confirm", {
        project_id: scope.project_id,
        target: decision.instance_id,
        command_id: approvalId,
        expected_revision: decision.revision,
        payload: {
          step: decision.step,
          execution_id: decision.execution_id,
          input_digest: decision.input_digest,
          outputs: decision.outputs,
          accept_result: decision.accept_result,
          reason: label,
        },
      });
      if (delegates && team.trim())
        include({ execution: decision.execution_id, team: team.trim() });
      markSent(true);
      await refresh();
    } catch (e) {
      if (e.message.includes("该确切执行与产物已有确认")) {
        await refresh().catch((error) => fail(error.message));
        return;
      }
      fail(e.message);
    } finally {
      wait(false);
    }
  }
  async function preview() {
    wait(true);
    fail("");
    try {
      showResult(
        await request("material.process", {
          project_id: scope.project_id,
          domain_epoch: scope.epoch,
          command_id: "preview-" + output,
          operation: "preview",
          plan: data.plan,
          day: data.day,
          materials: data.materials,
        }),
      );
    } catch (e) {
      fail(e.message);
    } finally {
      wait(false);
    }
  }
  const blocked =
    sent ||
    (kind === "release" && data.open?.length > 0) ||
    decision.audit?.ready === false ||
    (kind === "acceptance" &&
      holdout?.required &&
      holdout.state !== "passed") ||
    (kind === "requirements"
      ? !view
      : kind === "definition"
        ? issues.length > 0 || !decision.audit?.ready
        : !candidate);
  // The same card as on the service page and the manager's page. A matter that
  // runs as a service request is decided in that request's own todo.
  const undecided =
    status === "waiting_confirmation" && !decision.signed && !withdrawn;
  const pending =
    undecided &&
    handoff &&
    typeof decision.accept_result === "boolean" &&
    label &&
    decision.execution_id
      ? h(
          "div",
          null,
          delegates &&
            h(
              "label",
              null,
              "研发项目编号",
              h("input", {
                value: team,
                readOnly: Boolean(data.extension?.engineering) || sent,
                style: control,
                onChange: (e) => setTeam(e.target.value),
              }),
              team.trim()
                ? "接纳后同时授权该内部项目研发：受管环境，只共享公开说明和合成样例。"
                : "不填写时只接纳定义，研发授权稍后单独办理。",
            ),
          h(DecisionCard, {
            opinion: decision.opinion ?? undefined,
            actions: ["approve"],
            acceptLabel: sent
              ? "确认已提交"
              : delegates && team.trim()
                ? "接纳并授权研发"
                : label,
            busy,
            blocked,
            onDecide: confirm,
          }),
        )
      : undecided && decision.opinion
        ? h(DecisionOpinion, { opinion: decision.opinion })
        : undecided && decision.opinion_error
          ? h("p", { role: "status" }, decision.opinion_error)
          : null;
  return h(
    "article",
    { style: panel },
    h(
      "h3",
      null,
      name,
      " · ",
      decision.decided_by?.kind === "delegate" &&
        !withdrawn &&
        h(DecisionAuthor, { by: decision.decided_by }),
      decision.decided_by?.kind === "delegate" && !withdrawn ? " · " : "",
      decisionState(decision),
    ),
    h("p", { style: { whiteSpace: "pre-wrap" } }, data.summary),
    pending,
    kind === "definition" &&
      h(
        "section",
        null,
        data.blueprint &&
          h(DefinitionPanel, {
            intake: scope.project_id,
            decision,
            issues,
            handoff,
            busy: launching,
            baseline,
          }),
        ...Object.entries(packageSections).map(([key, title]) =>
          h(
            "section",
            { key },
            h("h4", null, title),
            h("ul", null, ...data[key].map((x, i) => h("li", { key: i }, x))),
          ),
        ),
        h(
          "p",
          null,
          "此次确认只冻结领域包定义。实现、业务验收和上线需另行办理。",
        ),
      ),
    kind === "requirements" &&
      h(
        "div",
        null,
        h("h4", null, "用于试算的样本 · " + data.day),
        ...data.materials.map(download),
        h("button", { disabled: busy, onClick: preview }, "按本版业务说明试算"),
        view &&
          h(
            "section",
            null,
            h(
              "p",
              null,
              "共 " +
                view.row_count +
                " 组" +
                (view.partial ? "，下方列出部分结果。" : "。"),
            ),
            ...view.samples.map((sample) =>
              h(
                "p",
                { key: sample.row },
                "第 " +
                  sample.row +
                  " 行　" +
                  sample.values.join(" / ") +
                  "　依据 " +
                  sample.cells.map((s) => s.join("、")).join(" / "),
              ),
            ),
            show("查看排除行与计算依据", view.sources),
          ),
      ),
    candidate &&
      h(
        "section",
        null,
        h(
          "p",
          null,
          candidate.title +
            " · " +
            candidate.domain +
            " · " +
            candidate.manifest.domain.version,
        ),
        download(candidate.sample),
        h(BatchEvidence, { trial: candidate.trial }),
        h("p", null, "上线包 SHA-256 " + candidate.archive.sha256),
        kind === "release" &&
          h(
            "p",
            null,
            candidate.baseline.pilot
              ? "更新已有试点 · 目标项目 " + candidate.baseline.pilot
              : "新建试点 · 签署后由平台分配项目编号",
            " · 现有项目 ",
            candidate.baseline.projects?.length ?? 0,
            " 个",
            ...(candidate.baseline.impacts ?? []).map((x) =>
              h("span", { key: x.project }, " · " + x.title),
            ),
          ),
      ),
    decision.audit &&
      h(
        "section",
        null,
        h("h4", null, "独立评审与处理结果"),
        decision.audit.reason &&
          h("p", { role: "alert" }, decision.audit.reason),
        ...(decision.audit.findings?.missing ?? []).map((x, index) => {
          const reply = data.resolutions?.find(
            (r) => r.id === x.id && r.topic === x.topic,
          );
          return h(
            "div",
            { key: index },
            h("strong", null, x.id + " · " + x.issue),
            h("p", null, "影响 " + x.impact),
            h(
              "p",
              null,
              reply
                ? reply.resolution + " · 依据 " + reply.evidence
                : "尚未回应",
            ),
          );
        }),
        show("独立复核与反例", decision.audit.findings),
      ),
    data.opinions && show("平台判定以外的逐项意见", data.opinions),
    data.receipts && show("所依据的平台回执", data.receipts),
    show("逐项检查与记录", data.coverage ?? data.checks ?? data.baseline),
    kind === "release" &&
      data.requirements_confirmation &&
      h("p", null, "依据的需求签署凭证 " + data.requirements_confirmation),
    kind === "release" &&
      data.open?.length > 0 &&
      h(
        "section",
        { role: "alert" },
        "以下上线条件仍未满足。请运营复核后重新提交。",
        show("未决事项", data.open),
      ),
    decision.confirmation_id &&
      h("p", null, "签署凭证 " + decision.confirmation_id),
    h(Withdrawal, { decision, request, scope, refresh }),
    status === "waiting_confirmation" &&
      kind === "requirements" &&
      !decision.signed &&
      !withdrawn &&
      !view &&
      h("p", null, "请先试算并核对本版样本。"),
    failure && h("p", { role: "alert" }, failure),
  );
}
function Recovery({ request, projectId, record, refresh }) {
  const [reason, setReason] = useState("");
  const [error, setError] = useState("");
  const [busy, wait] = useState(false);
  const job = record.value;
  const prior = job.candidate.baseline?.active?.digest ?? null;
  const resume =
    job.state === "blocked" && job.error?.code !== "decision_withdrawn";
  const canUndo =
    job.epoch != null &&
    ["blocked", "awaiting_first", "awaiting_review", "handed_over"].includes(
      job.state,
    );
  if (!resume && !canUndo) return null;
  async function apply(action) {
    wait(true);
    setError("");
    try {
      await request("workflow.release.reconcile", {
        project_id: projectId,
        command_id: crypto.randomUUID(),
        action,
        archive_sha256: job.candidate.archive.sha256,
        release_id: job.release_id,
        previous_digest: prior,
        reason: reason.trim(),
        expected_revision: record.revision,
      });
      setReason("");
      await refresh();
    } catch (e) {
      setError(e.message);
    } finally {
      wait(false);
    }
  }
  return h(
    "details",
    null,
    h("summary", null, "恢复操作"),
    h("p", null, job.error?.message),
    h(
      "p",
      null,
      "当前包 " +
        job.candidate.archive.sha256 +
        "。" +
        (prior ? "回退目标 " + prior : "首次上线回退会停用该领域。") +
        "已有项目及业务数据将保留。",
    ),
    h(
      "label",
      null,
      "核对记录与操作理由",
      h("textarea", {
        value: reason,
        style: control,
        onChange: (e) => setReason(e.target.value),
      }),
    ),
    resume &&
      h(
        "button",
        { disabled: busy || !reason.trim(), onClick: () => apply("resume") },
        "按原审批版本恢复",
      ),
    canUndo &&
      h(
        "button",
        { disabled: busy || !reason.trim(), onClick: () => apply("rollback") },
        "申请恢复上线前版本",
      ),
    error && h("p", { role: "alert" }, error),
  );
}
/** What the pilot does by hand after the release, exactly as signed in H1. */
function FirstOrder({ job }) {
  const { plan } = job.candidate;
  if (plan.kind !== "service") return null;
  if (job.first?.executor?.kind === "platform")
    return h(
      "p",
      null,
      "首单由平台试点执行者按已签输入办理",
      " · ",
      h(DecisionAuthor, {
        by: {
          kind: "delegate",
          on_behalf_of: job.first.executor.on_behalf_of,
        },
      }),
    );
  if (job.state === "awaiting_discovery")
    return h(
      "p",
      { role: "status" },
      "首单已核验。请试点人员再打开一次服务目录，看到当前版本后完成交接。",
    );
  if (job.state === "awaiting_review")
    return h(
      "p",
      { role: "status" },
      "首单结果与签署一致，但有答复与签署不同。正在由交接步骤核对，核对完成后才算交接。",
    );
  if (job.state !== "awaiting_first") return null;
  const { pilot, first } = plan;
  const local = pilot.source === "host" && !pilot.organization;
  return h(
    "section",
    { "aria-label": "首单办理" },
    h("h4", null, "等待试点人员办理首单"),
    h(
      "p",
      null,
      (local
        ? "由本机工作台的操作员 " + pilot.subject + " 办理"
        : "由 " + pilot.source + " 的试点账号 " + pilot.subject + " 办理") +
        "。进入项目 " +
        job.project +
        " 的「" +
        plan.service +
        "」服务页，按下面的约定提交，读取结果并下载全部正式文件。没有期限。",
    ),
    h("p", null, "本机工作台提交与外部提交同样认定，只核对提交身份。"),
    show("约定的首单输入", first.input),
    first.files?.length > 0 &&
      h("p", null, "上传文件 " + first.files.map((f) => f.name).join("、")),
    first.responses?.length > 0 && show("约定的答复", first.responses),
  );
}
/** The four phases of an onboarding, and what each one delivers. */
const phases = [
  [
    "理解业务与确认定义",
    [
      "repository_receipt",
      "interview_notes",
      "onboarding_outline",
      "findings",
      "onboarding_definition",
    ],
  ],
  ["实现与工程交付", ["onboarding_implementation", "delivery_review"]],
  ["隔离试装与业务验收", ["candidate", "trial_acceptance"]],
  ["上线与首单核验", ["publication", "published", "first_review"]],
];
/** Where the phases stand. A plan the manager composed keeps every step in one stage, so a
 * phase is read from the steps that make its deliveries, not from the stages of the plan. */
function phaseStages(progress) {
  const finished = progress?.status === "completed";
  const settled = (step) => ["completed", "skipped"].includes(step.status);
  const family = (ref) => ref.replace(/^domain-onboarding\.|:\d+$/g, "");
  const planned = phases
    .map(([name, deliveries]) => ({
      name,
      steps: (progress?.steps ?? []).filter((step) =>
        step.delivers.some((ref) => deliveries.includes(family(ref))),
      ),
    }))
    .filter((phase) => phase.steps.length > 0);
  if (!planned.length)
    return phases.map(([name], i) => ({
      name,
      done:
        finished ||
        (progress?.stages?.length === phases.length &&
          progress.stages[i].done === true),
      current:
        !finished &&
        progress?.stages?.length === phases.length &&
        progress.stages[i].current === true,
    }));
  const open = finished
    ? -1
    : planned.findIndex((phase) => !phase.steps.every(settled));
  return planned.map(({ name, steps }, i) => ({
    name,
    done: finished || steps.every(settled),
    current: i === open,
  }));
}
/** Building the same package again makes no second product: the first row is the one in use. */
function distinctBuilds(builds = []) {
  const archive = ({ value }) =>
    value.manifest?.archive_sha256 ?? value.build_id;
  return builds.filter(
    (build, i) => builds.findIndex((b) => archive(b) === archive(build)) === i,
  );
}
function nextStep(progress) {
  if (!progress) return "等待主管规划";
  if (progress.paused) return "接入已暂停";
  const labels = {
    queued: "等待调度",
    running: "执行中",
    waiting_input: "等待补充",
    waiting_confirmation: "等待人工确认",
    awaiting_acceptance: "等待主管接纳",
    failed: "执行失败",
    cancelled: "已取消",
    needs_reconciliation: "执行中断，可在工作流程中重试",
  };
  if (["failed", "cancelled"].includes(progress.status))
    return labels[progress.status];
  if (progress.status === "completed") return "接入已完成";
  const step = progress.current;
  if (!step) return "等待主管确认完成";
  const phase = phaseStages(progress).find((stage) => stage.current)?.name;
  return [phase ?? step.operation, labels[step.status] ?? step.status]
    .filter(Boolean)
    .join(" · ");
}
/** The state of the whole matter in one word, with the tone it is shown in. */
function progressState(progress) {
  if (!progress) return { status: "规划中", tone: "active" };
  if (progress.status === "completed")
    return { status: "已完成", tone: "done" };
  const state = progress.paused
    ? "paused"
    : ["failed", "cancelled"].includes(progress.status)
      ? progress.status
      : progress.current?.status;
  if (["waiting_input", "waiting_confirmation"].includes(state))
    return { status: "等待处理", tone: "attention" };
  const stopped = {
    paused: "已暂停",
    failed: "失败",
    cancelled: "已取消",
    needs_reconciliation: "执行中断",
  }[state];
  return stopped
    ? { status: stopped, tone: "stopped" }
    : { status: "进行中", tone: "active" };
}
const legacyIntake = "domain-onboarding.intake";
// Each intake service is listed and addressed at the version its own package
// declares; build.py checks the two constants against services/*/service.json.
const legacyIntakeVersion = 1;
const versionOf = (service) =>
  service === lifecycle ? lifecycleVersion : legacyIntakeVersion;
const serviceStatuses = {
  queued: "已受理",
  running: "办理中",
  waiting_interaction: "待答复",
  blocked: "办理中断",
  cancelling: "停止中",
  cancelled: "已取消",
  completed: "已交付",
  failed: "未完成",
};

async function listCases(request, scope, live) {
  const items = [];
  let after;
  do {
    const page = await request(
      "query.domain.entities",
      {
        ...scope,
        types: [
          ...unifiedTypes,
          ...serviceFlows,
          generalType,
          expansionType,
          handoffType,
          "domain-onboarding.matter:1",
          "domain-onboarding.tracking:1",
        ],
        limit: 100,
        after,
      },
      fresh,
    );
    if (!live()) return [];
    items.push(...page.records);
    after = page.next_after ?? undefined;
  } while (after);
  const links = new Map();
  const byId = new Map();
  for (const item of items) {
    if (item.type_ref === "domain-onboarding.tracking:1") {
      const previous = links.get(item.data.matter);
      if (!previous || item.creation_order > previous.creation_order)
        links.set(item.data.matter, item);
    } else byId.set(item.id, item);
  }
  return [...byId.values()].map((item) => ({
    ...item,
    execution: links.get(item.id)?.data.execution,
  }));
}

async function executionStatus(request, projectId, items, live) {
  const pending = new Map(
    items
      .filter((item) => item.execution)
      .map((item) => [item.execution, item]),
  );
  let offset = 0;
  while (pending.size && live()) {
    const result = await request(
      "query.project_workflow_summary",
      {
        project_id: projectId,
        view: "execution",
        include_history: true,
        offset,
        limit: 100,
      },
      fresh,
    );
    if (!live()) return;
    for (const record of result.records) {
      const item = pending.get(record.id);
      if (!item || record.data?.owner_id !== item.id) continue;
      pending.delete(record.id);
      item.workflow = record.data.status;
      item.cancelRequested = record.data.cancel_requested;
      item.paused = record.data.paused;
      item.verified = !!result.execution_info?.[record.id]?.completion_id;
    }
    offset += result.records.length;
    if (!result.records.length || offset >= result.total) break;
  }
}

function conclusion(item) {
  const state = item.state || item.workflow;
  if (state === "failed")
    return ["attention", item.problem || "执行失败，可重试"];
  if (state === "cancelled") return ["stopped", "已取消"];
  if (state === "completed") {
    if (item.handedOver) return ["done", "首单已核验，交接完成"];
    if (item.service) return ["done", "已交付"];
    return ["done", item.verified ? "已验收" : "流程已完成，等待完成记录"];
  }
  if (state === "cancelling" || item.cancelRequested)
    return ["active", "取消中"];
  if (item.paused) return ["attention", "已暂停"];
  if (state === "waiting_interaction")
    return ["attention", item.waiting || "待答复"];
  const pending = {
    waiting_confirmation: "待确认",
    waiting_input: "待补充",
    awaiting_acceptance: "待接纳",
    needs_reconciliation: "执行中断，可重试",
    failed: "执行失败，可重试",
    blocked: "需要处理",
  };
  const blocked = pending[state] || pending[item.workflow];
  if (blocked) return ["attention", blocked];
  return [
    "active",
    serviceStatuses[state] || (item.execution ? "等待规划" : "待提交"),
  ];
}

function casesSummary(rows) {
  return h(
    "div",
    { className: "intake-stats", "aria-label": "接入概览" },
    ...[
      ["all", "全部请求"],
      ["active", "办理中"],
      ["attention", "待处理"],
      ["done", "已完成"],
      ["stopped", "已取消"],
    ].map(([id, title]) =>
      h(
        "div",
        { key: id },
        h("span", null, title),
        h(
          "strong",
          null,
          id === "all"
            ? rows.length
            : rows.filter((row) => row.category === id).length,
        ),
      ),
    ),
  );
}

async function listRequests(request, projectId, service, live) {
  const version = versionOf(service);
  const items = [];
  let cursor;
  do {
    const page = await request(
      "service.list_requests",
      { project_id: projectId, service, version, cursor, limit: 50 },
      fresh,
    );
    if (!live()) return [];
    for (const entry of page.items)
      items.push({
        id: entry.request_id,
        requestRevision: entry.revision,
        service,
        requestVersion: version,
        created_at: entry.created_at,
        data: {
          title:
            entry.input?.title ||
            entry.progress?.title ||
            entry.interaction?.data?.title ||
            entry.request_id.slice(0, 8),
        },
        state: entry.status,
        problem: entry.error?.message,
        waiting: entry.interaction?.data?.title,
        stage: entry.progress?.stage,
        workflow: entry.progress?.workflow_status,
        business: entry.result?.business_id,
        version: entry.result?.package_version,
        handedOver: !!(
          entry.result?.deployment_ref && entry.result?.first_use_ref
        ),
      });
    cursor = page.next_cursor ?? undefined;
  } while (cursor !== undefined);
  return items;
}

/** The revision a reference names, as a person reads it. */
const revisionOf = (id) => "第 " + id.slice(id.lastIndexOf(":") + 1) + " 版";
const familyOf = (id) => id.slice(0, id.lastIndexOf(":"));
/** Offers the newer flow. What exactly changes is read only when it is asked for. */
function NewerFlow({ current, request, projectId, busy, adopt }) {
  const [open, setOpen] = useState(false);
  const [names, setNames] = useState({});
  const [error, fail] = useState("");
  const changes = [
    ["规范", current.standard_ref, selection.standard_ref],
    ["接入流程", current.workflow_ref, selection.workflow_ref],
    [
      "主管角色",
      current.orchestrator_role_ref,
      selection.orchestrator_role_ref,
    ],
    ["调度方式", current.orchestration?.mode, selection.orchestration.mode],
    ...Object.entries(selection.role_agent_bindings).map(([role, agent]) => [
      role,
      current.role_agent_bindings?.[role],
      agent,
    ]),
  ].filter(([, before, after]) => before !== after);
  const refs = [
    ...new Set(changes.flat().filter((id) => /^[\w.-]+:\d+$/.test(id ?? ""))),
  ];
  const wanted = refs.join(" ");
  useEffect(() => {
    if (!open || !wanted) return;
    let alive = true;
    request("query.configuration_records", {
      project_id: projectId,
      refs: wanted.split(" "),
    }).then(
      ({ records }) =>
        alive &&
        setNames(Object.fromEntries(records.map((r) => [r.id, r.name]))),
      (e) => alive && fail(e.message),
    );
    return () => {
      alive = false;
    };
  }, [open, wanted, projectId, request]);
  const name = (id) => names[id] ?? id;
  // "Domain Architect · Pi · GLM 5.3 Flash" under its role needs no role again.
  const agent = (id) =>
    names[id]?.split(" · ").slice(1).join(" · ") || (id && familyOf(id));
  const value = (label, id, other) => {
    if (!id) return "未设置";
    if (!refs.includes(id)) return id;
    if (other && familyOf(id) === familyOf(other)) return revisionOf(id);
    return (
      (refs.includes(label) ? agent(id) : name(id)) + " · " + revisionOf(id)
    );
  };
  return h(
    "section",
    { className: "intake-card intake-newer", "aria-label": "新版接入流程" },
    h(
      "div",
      { className: "intake-newer-head" },
      h(
        "div",
        null,
        h("h3", null, "有新版接入流程"),
        h(
          "p",
          null,
          "采用后只影响新建的接入，办理中的事项继续按原计划办完。现有权限和运行设置保留。",
        ),
      ),
      h(
        "button",
        { type: "button", disabled: busy, onClick: adopt },
        "新事项采用新版",
      ),
    ),
    h(
      "details",
      { onToggle: (event) => setOpen(event.currentTarget.open) },
      h("summary", null, "查看变化（" + changes.length + " 项）"),
      error && h("p", { role: "alert" }, error),
      h(
        "table",
        { className: "intake-changes" },
        h(
          "thead",
          null,
          h(
            "tr",
            null,
            ...["项目", "现在", "新版"].map((text) =>
              h("th", { key: text, scope: "col" }, text),
            ),
          ),
        ),
        h(
          "tbody",
          null,
          ...changes.map(([label, before, after]) =>
            h(
              "tr",
              { key: label },
              h(
                "th",
                { scope: "row" },
                refs.includes(label) ? name(label) : label,
              ),
              h("td", { title: before }, value(label, before, after)),
              h("td", { title: after }, value(label, after, before)),
            ),
          ),
        ),
      ),
    ),
  );
}

function Case({ request, scope, matter, refreshWork }) {
  const { route, navigate, contribution, intakeServices, canRequest, sidebar } =
    useDomain();
  const projectId = scope.project_id;
  const active = matter;
  const tab = active ? 1 : 0;
  const visible =
    !!active || !route.params.tab || route.params.tab === "intake";
  const [choice, setChoice] = useState();
  const [history, setHistory] = useState([]);
  const [listError, setListError] = useState("");
  const [deleting, setDeleting] = useState("");
  const [deleteError, setDeleteError] = useState("");
  const [creating, setCreating] = useState(!!route.params.from_domain);
  const [generation, resetForm] = useState(0);
  const [draft, setDraft] = useState();
  const [release, setRelease] = useState({});
  const [error, setError] = useState("");
  const [busy, setBusy] = useState(false);
  const [rev, refresh] = useState(0);
  const poll = async () => refresh((v) => v + 1);
  useEffect(() => {
    if (!visible) return;
    let alive = true;
    let timer;
    async function read() {
      // The list follows requests that move on by themselves.
      let follow = tab >= 1 && tab <= 4;
      try {
        if (tab === 0) {
          const saved = await request(
            "query.project_configuration",
            { project_id: projectId, view: "selection" },
            fresh,
          );
          if (!alive) return;
          setChoice(saved.configuration ?? null);
          const live = () => alive;
          const records = await listCases(request, scope, live);
          if (!alive) return;
          const byId = new Map(records.map((record) => [record.id, record]));
          let summaryError = "";
          if (canRequest?.("query.project_workflow_summary")) {
            try {
              await executionStatus(request, projectId, records, live);
            } catch (error) {
              summaryError = error.message;
            }
          }
          if (!alive) return;
          // A service can be visible before a workflow is admitted. Join by
          // the canonical matter ID and never create a second request.
          const issues = [summaryError];
          for (const service of [lifecycle, legacyIntake]) {
            if (!alive) return;
            if (
              !canRequest?.("service.list_requests") ||
              !intakeServices?.some(
                (entry) =>
                  entry.service === service &&
                  entry.version === versionOf(service),
              )
            )
              continue;
            try {
              const batch = await listRequests(
                request,
                projectId,
                service,
                live,
              );
              for (const entry of batch) {
                const entity = byId.get(entry.id);
                byId.set(entry.id, { ...entry, ...entity });
              }
            } catch (error) {
              issues.push(error.message);
            }
          }
          if (!alive) return;
          setListError(issues.filter(Boolean).join(" · "));
          const rows = [...byId.values()]
            .map((item) => {
              const [category, summary] = conclusion(item);
              return {
                ...item,
                category,
                summary: [
                  ...new Set(
                    [
                      summary,
                      item.business,
                      item.version && "v" + item.version,
                      category !== "done" && item.stage,
                    ].filter(Boolean),
                  ),
                ].join(" · "),
              };
            })
            .sort((a, b) => (b.created_at ?? 0) - (a.created_at ?? 0));
          setHistory(rows);
          follow = rows.some((row) => row.category === "active");
        } else if (active?.execution) {
          const result = await request(
            "query.workflow_release",
            { project_id: projectId, root: active.execution },
            fresh,
          );
          if (alive) setRelease(result);
        }
      } catch (e) {
        if (alive) setError(e.message);
      }
      if (alive && follow) timer = setTimeout(read, 4500);
    }
    read();
    return () => {
      alive = false;
      clearTimeout(timer);
    };
  }, [visible, tab, active?.execution, rev, projectId, scope.epoch, request]);
  async function removeRequest(item) {
    if (busy) return;
    // Isolated pages confirm in the trusted shell. Inline pages confirm here.
    if (
      !sidebar &&
      !window.confirm(
        "永久删除「" +
          item.data.title +
          "」及其专属材料、流程、会话和交付记录？办理中的请求将先停止。已上线的业务、业务数据和仓库会保留。此操作无法撤销。",
      )
    )
      return;
    setBusy(true);
    setDeleting(item.id);
    setDeleteError("");
    try {
      const receipt = await request("domain.entity.purge", {
        ...scope,
        request_id: item.id,
        request_title: item.data.title,
        ...(item.service
          ? {
              request_service: item.service,
              request_version: item.requestVersion ?? versionOf(item.service),
            }
          : { type_ref: item.type_ref }),
        expected_revision: item.service ? item.requestRevision : item.revision,
        command_id: crypto.randomUUID(),
      });
      if (!receipt?.deleted || receipt.id !== item.id)
        throw Error("未收到删除回执，请刷新后核对。");
      setHistory((rows) => rows.filter((row) => row.id !== item.id));
      if (draft?.id === item.id) setDraft(undefined);
      await poll();
    } catch (e) {
      if (e.message !== "操作员取消授权") {
        setDeleteError(e.message);
        await poll();
      }
    } finally {
      setBusy(false);
      setDeleting("");
    }
  }
  async function open(item, create = false) {
    setError("");
    setBusy(true);
    setRelease({});
    try {
      if (
        !item.execution &&
        !create &&
        (item.service || serviceFlows.includes(item.type_ref))
      ) {
        setCreating(false);
        navigate({
          view: contribution,
          params: {
            tab: "execution",
            detail: "manager",
            service_id: item.service || lifecycle,
            service_request: item.id,
          },
        });
        return;
      }
      if (!item.execution) {
        const entity_id = item.id;
        let owner =
          item.draft &&
          Object.keys(item.data).every(
            (key) =>
              JSON.stringify(item.data[key]) ===
              JSON.stringify(item.draft.data[key]),
          )
            ? item.draft
            : create
              ? await request("domain.entity.put", {
                  ...scope,
                  entity_id,
                  expected_revision: item.draft?.revision ?? 0,
                  command_id: item.draft
                    ? "revision-" + item.editCommand
                    : "put-" + entity_id,
                  ...(item.draft && { require_unstarted: true }),
                  type_ref: item.type_ref,
                  data: item.data,
                })
              : item;
        const config = async () =>
          (
            await request(
              "query.work_configuration",
              {
                project_id: projectId,
                domain_epoch: scope.epoch,
                owner_id: entity_id,
                view: "start",
              },
              fresh,
            )
          ).configuration;
        const entry = unifiedTypes.includes(item.type_ref)
          ? flowOf(item.type_ref)
          : null;
        if (!entry)
          throw Error("旧版接入流程已下线，请使用新版统一接入流程重新发起。");
        let current = await ensureConfiguration(
          request,
          scope,
          entity_id,
          config,
        );
        // The launch may have committed even if the client never received
        // its response or persisted the navigation record. Recover by owner.
        const existing =
          create && !item.draft
            ? {}
            : await request(
                "query.orchestration",
                {
                  project_id: projectId,
                  domain_epoch: scope.epoch,
                  owner_id: entity_id,
                  view: "current",
                  workspace_only: false,
                },
                fresh,
              );
        let execution =
          existing.record?.data?.root_instance_id ??
          existing.record?.data?.planning_instance_id;
        if (!execution && current.type === "work_configuration") {
          const saved = await request(
            "query.work_configuration",
            {
              project_id: projectId,
              domain_epoch: scope.epoch,
              owner_id: entity_id,
            },
            fresh,
          );
          const roots = [
            ...new Set(
              saved.history.map((r) => r.data.instance_id).filter(Boolean),
            ),
          ];
          if (roots.length > 1)
            throw Error("此事项已有多次执行，请先核对当前工作。");
          execution = roots[0];
        }
        // Changing the entry for one matter must not rewrite the project's
        // selected agents, runtime overrides, or prior executions.
        const base =
          current.data.base_workflow_ref ?? current.data.workflow_ref;
        if (!execution && base !== entry)
          throw Error(
            "项目选用的 Standard 不以领域接入为入口流程，请在「项目设置」改选后再提交。",
          );
        const started = execution
          ? { execution_id: execution }
          : await request("domain.workflow.start", {
              ...scope,
              entity_id,
              expected_revision: owner.revision,
              command_id: "intake-" + entity_id,
              work_configuration_ref: current.id,
            });
        const data = { matter: entity_id, execution: started.execution_id };
        await request("domain.entity.put", {
          ...scope,
          entity_id: started.execution_id,
          command_id: "link-" + entity_id,
          expected_revision: 0,
          type_ref: "domain-onboarding.tracking:1",
          data,
        });
        item = { ...owner, ...data };
      }
      setDraft(undefined);
      if (create) resetForm((n) => n + 1);
      setCreating(false);
      navigate({
        view: contribution,
        params: {
          tab: "execution",
          detail: "manager",
          root: item.execution,
          ...(item.service
            ? { service_id: item.service, service_request: item.id }
            : {}),
        },
      });
    } catch (e) {
      setError(e.message);
      await poll();
    } finally {
      setBusy(false);
    }
  }
  async function handoff(decision, destination, environment) {
    if (busy) return;
    if (decision.unified) {
      setBusy(true);
      setError("");
      try {
        await request("domain.entity.put", {
          ...scope,
          entity_id: decision.confirmation_id,
          command_id: "authorize-" + decision.confirmation_id,
          expected_revision: 0,
          type_ref: "domain-onboarding.authorization:1",
          data: {
            root: decision.instance_id,
            confirmation: decision.confirmation_id,
            destination,
            environment,
            scope: "synthetic_only",
            kind: "workflow.delegation.authorization",
          },
        });
        await poll();
      } catch (e) {
        setError(e.message);
      } finally {
        setBusy(false);
      }
      return;
    }
    const existing = history.find(
      (x) =>
        x.type_ref === handoffType &&
        x.data.confirmation === decision.confirmation_id,
    );
    if (existing) {
      if (
        existing.data.destination !== destination ||
        existing.data.environment !== environment
      ) {
        setError("本版定义已有研发交接，请从我的接入继续原事项。");
        return;
      }
      return open(existing);
    }
    const id = decision.execution_id; // One stable UUID per signed step.
    return open(
      {
        id,
        type_ref: handoffType,
        data: {
          title: active.data.title + " · 研发交接",
          definition: decision.data,
          definition_root: decision.instance_id,
          confirmation: decision.confirmation_id,
          destination,
          environment,
        },
      },
      true,
    );
  }
  const engineering = active?.type_ref === handoffType;
  const job = release.items?.[0]?.value;
  const serviceItem =
    Boolean(active?.service) || serviceFlows.includes(active?.type_ref);
  const unified = serviceItem || unifiedTypes.includes(active?.type_ref);
  const general =
    unified || [generalType, expansionType].includes(active?.type_ref);
  const currentChoice = choice?.data ?? selection;
  const newEntry = isServiceEntry(entryOf(currentChoice));
  const progress = release.progress;
  const questions = serviceItem ? [] : (release.questions ?? []);
  const decisions = engineering ? [] : (release.decisions ?? []);
  // A service request is decided in its own to-do, so here it only keeps the record.
  const undecided = (decision) =>
    !serviceItem &&
    decision.status === "waiting_confirmation" &&
    !decision.signed &&
    !decision.withdrawn &&
    !decision.invalidated;
  // Development starts only once it is granted. The card stays where it was signed, since it
  // sends the grant itself after the signature has been accepted.
  const ungranted = (decision) =>
    !serviceItem &&
    decision.kind === "definition" &&
    decision.unified &&
    decision.data.delivery_route === "delegated" &&
    decision.signed &&
    !decision.authorization &&
    !decision.withdrawn &&
    !decision.invalidated &&
    !["completed", "cancelled", "failed"].includes(progress?.status);
  const unsettled = (decision) => undecided(decision) || ungranted(decision);
  const waiting = decisions.filter(unsettled);
  const settled = decisions.filter((decision) => !unsettled(decision));
  const decided = (decision) =>
    h(Decision, {
      key: decision.output,
      baseline: active?.data?.baseline,
      request,
      scope,
      decision,
      handoff: serviceItem ? null : handoff,
      launching: busy,
      builds: release.builds,
      holdout: release.holdout,
      refresh: poll,
    });
  const confirmed = (...kinds) =>
    settled
      .filter((decision) => kinds.includes(decision.kind))
      .map((decision) =>
        h(Confirmation, {
          key: decision.output,
          decision,
          owner: active.id,
          request,
          scope,
          refresh: poll,
          handoff: serviceItem ? null : handoff,
          launching: busy,
        }),
      );
  /** What was done so far, first to last. Texts and files are on the documents page, and
   * runs on the records page, so an entry says what happened and links to them. */
  function timeline() {
    const grant = !engineering && release.approval_grant;
    const holdout = !engineering && release.holdout;
    // Products are downloaded from the documents page once the work is complete.
    const builds =
      (general && !unified && !engineering) || progress?.status === "completed"
        ? []
        : distinctBuilds(release.builds);
    return [
      // Until there is a workflow there is no documents page to read them on.
      !progress &&
        !engineering &&
        h(
          ManagerSection,
          {
            key: "submission",
            title: "业务原文与材料",
            note: "提交时的说明和文件",
          },
          active.data.request &&
            h(MarkdownPreview, { text: active.data.request }),
          h(Attachments, { files: active.data.materials, project: projectId }),
          !general &&
            h(Attachments, {
              files: active.data.references,
              project: projectId,
            }),
        ),
      active.data.previous &&
        !engineering &&
        h(
          ManagerSection,
          {
            key: "previous",
            title: "关联的原事项",
            note: "本次在其基础上修订",
          },
          h(RevisionSource, { previous: active.data.previous }),
        ),
      grant &&
        h(
          ManagerSection,
          {
            key: "grant",
            title: "静默审批授权",
            note: grant.revoked_at
              ? noted("已撤销", clock(grant.revoked_at))
              : noted("已授权主管决定", clock(grant.granted_at)),
          },
          h(SilentGrant, {
            grant,
            root: active.execution,
            scope,
            request,
            refresh: poll,
          }),
        ),
      ...confirmed("definition", "requirements"),
      (!general || unified || engineering) &&
        h(WorkflowDelegations, {
          key: "delegations",
          request,
          projectId,
          root: active.execution,
        }),
      ...builds.map(({ value }) =>
        h(
          ManagerSection,
          { key: value.build_id, title: "试装成品", note: value.domain },
          download(value.sample),
          download(value.archive),
          h(BatchEvidence, { trial: value.trial }),
        ),
      ),
      (holdout?.required || holdout?.can_opt_in) &&
        h(
          ManagerSection,
          {
            key: "holdout",
            title: "独立留验",
            note:
              holdout.state === "passed"
                ? "已通过"
                : holdout.required
                  ? "验收前需要通过"
                  : "可选",
            open: holdout.required && holdout.state !== "passed",
          },
          h(Holdout, {
            projectId,
            epoch: scope.epoch,
            root: active.execution,
            request,
            release,
            onChange: poll,
          }),
        ),
      ...confirmed("acceptance"),
      ...confirmed("release"),
      job &&
        !engineering &&
        (!general || unified) &&
        h(
          ManagerSection,
          {
            key: "release",
            title: "上线与首单",
            note: noted(
              unified && job.state === "awaiting_first"
                ? "已上线，待首单核验"
                : (status[job.state] ?? job.state),
              clock(job.first?.verified_at ?? job.opened_at),
            ),
            open: ["blocked", "awaiting_first", "rolling_back"].includes(
              job.state,
            ),
          },
          h(
            "p",
            null,
            "目标领域 " + job.candidate.domain + " · " + job.candidate.title,
          ),
          job.project &&
            h(
              "p",
              null,
              unified
                ? job.first
                  ? "首单已在目标项目核验"
                  : "在目标项目 " + job.project + " 办理首单，核对业务结果。"
                : "在目标领域选择项目 " +
                    job.project +
                    "，上传首单并下载成品。",
            ),
          h(FirstOrder, { job }),
          h(Recovery, {
            request,
            projectId,
            record: release.items[0],
            refresh: poll,
          }),
        ),
    ].filter(Boolean);
  }
  async function adopt() {
    setBusy(true);
    setError("");
    try {
      const project = (
        await request(
          "query.workspace",
          { project_id: projectId, domain_epoch: scope.epoch },
          fresh,
        )
      ).active_project;
      const latest = (
        await request(
          "query.project_configuration",
          { project_id: projectId, view: "selection" },
          fresh,
        )
      ).configuration;
      if (latest?.id !== choice.id)
        throw Error("项目设置已经变更，请刷新并重新对比。");
      const payload = { ...selection, source_configuration_id: choice.id };
      for (const key of [
        "harness_permission_ref",
        "sandbox_ref",
        "sandbox_permission_ref",
        "manager_turn_timeout_minutes",
        "role_runtime_bindings",
        "extension_configurations",
      ])
        if (currentChoice[key] != null) payload[key] = currentChoice[key];
      const applied = await request("project.configuration.update", {
        project_id: projectId,
        domain_epoch: scope.epoch,
        target: projectId,
        expected_revision: project.revision,
        command_id: "adopt-" + choice.id,
        payload,
      });
      const check = (
        await request(
          "query.project_configuration",
          { project_id: projectId, view: "selection" },
          fresh,
        )
      ).configuration;
      if (
        check?.id !== applied.id ||
        check.data.workflow_ref !== unifiedFlow ||
        check.data.standard_ref !== selection.standard_ref ||
        check.data.orchestration?.mode !== selection.orchestration.mode ||
        Object.entries(selection.role_agent_bindings).some(
          ([k, v]) => check.data.role_agent_bindings?.[k] !== v,
        )
      )
        throw Error("配置回读与保存版本不一致，请刷新项目核对。");
      setChoice(check);
    } catch (e) {
      setError(e.message);
    } finally {
      setBusy(false);
    }
  }
  return h(
    active ? "section" : "main",
    { className: active ? "intake-manager" : "intake-page" },
    !active &&
      h("div", { className: "intake-heading" }, h("h1", null, "领域接入")),
    unified &&
      tab !== 0 &&
      h(ManagerSummary, {
        label: "接入进度",
        title: nextStep(progress),
        ...progressState(progress),
        note: !progress && "主管提交计划后，这里显示实际的阶段。",
        stages: phaseStages(progress),
        actions: h(
          Fragment,
          null,
          // While the manager is still planning there are no such pages.
          ...(progress
            ? [
                ["overview", "查看工作流程"],
                ["documents", "查看全部材料"],
              ]
            : []
          ).map(([detail, label]) =>
            h(
              "button",
              {
                key: detail,
                type: "button",
                onClick: () => route.push({ detail }),
              },
              label,
            ),
          ),
          h(
            "button",
            {
              type: "button",
              onClick: () => {
                void poll();
                void refreshWork?.();
              },
            },
            "刷新管理状态",
          ),
        ),
      }),
    error && tab !== 0 && h("p", { role: "alert" }, error),
    tab === 0 &&
      h(
        "section",
        null,
        history.length > 0 && casesSummary(history),
        choice &&
          entryOf(currentChoice) !== selection.workflow_ref &&
          h(NewerFlow, {
            current: currentChoice,
            request,
            projectId,
            busy,
            adopt,
          }),
        h(
          "div",
          { className: "intake-actions" },
          h("h3", null, "接入请求 · " + history.length),
          h(
            "div",
            { className: "intake-nav" },
            h("button", { type: "button", onClick: poll }, "刷新列表"),
            history.length > 0 &&
              !draft &&
              h(
                "button",
                {
                  className: "primary",
                  type: "button",
                  "aria-expanded": creating,
                  onClick: () => setCreating(!creating),
                },
                creating ? "收起表单" : "新建接入",
              ),
          ),
        ),
        listError &&
          h("p", { role: "alert" }, "部分服务请求暂时无法读取 · " + listError),
        deleteError && h("p", { role: "alert" }, deleteError),
        !history.length &&
          choice !== undefined &&
          h("p", { className: "muted" }, "当前没有接入请求。"),
        ...history.map((item) =>
          h(
            "div",
            { className: "intake-summary", key: item.id },
            item.data.title,
            " · ",
            [...unifiedTypes, ...serviceFlows].includes(item.type_ref) &&
              !item.data.baseline
              ? "新建领域包"
              : [expansionType, ...unifiedTypes].includes(item.type_ref)
                ? item.data.baseline.id +
                  (item.data.intent === "modify"
                    ? " · 修改业务 "
                    : " · 新增业务 ") +
                  item.data.business
                : item.type_ref === generalType
                  ? "领域包定义"
                  : item.type_ref === handoffType
                    ? "研发交接"
                    : item.service
                      ? "服务接入"
                      : item.data.day || "双表制表",
            h(
              "span",
              { className: "intake-conclusion", "data-state": item.category },
              item.summary,
            ),
            h(
              "div",
              { className: "intake-nav" },
              h(
                "button",
                {
                  disabled: busy,
                  onClick: () =>
                    !item.execution && item.data.previous
                      ? setDraft(item)
                      : open(item),
                },
                ["done", "stopped"].includes(item.category)
                  ? "查看详情"
                  : item.execution ||
                      item.service ||
                      serviceFlows.includes(item.type_ref)
                    ? "继续办理"
                    : item.data.previous
                      ? "核对关联修订"
                      : "继续提交",
              ),
              h(
                "button",
                {
                  type: "button",
                  className: "intake-remove",
                  disabled: busy,
                  title: "删除接入请求",
                  onClick: () => removeRequest(item),
                },
                deleting === item.id ? "删除中…" : "删除",
              ),
            ),
          ),
        ),
        choice === undefined
          ? h(
              "p",
              { role: error ? "alert" : "status" },
              error || "正在核对项目配置…",
            )
          : h(
              "div",
              { hidden: history.length > 0 && !draft && !creating },
              h(NewMatter, {
                unified: newEntry,
                key: draft?.id ?? "new-" + generation,
                launchError: error,
                request,
                scope,
                open,
                busy,
                draft,
                close: () => setDraft(undefined),
              }),
            ),
      ),
    tab !== 0 &&
      active &&
      h(PlanningProgress, {
        key: active.execution,
        request,
        projectId,
        ownerId: active.id,
        onAdmitted: () => {
          void poll();
          void refreshWork?.();
        },
        waitForPlanningStatus: true,
      }),
    // A service request asks in its own to-do; any other matter is answered here.
    tab !== 0 &&
      (questions.length > 0 || waiting.length > 0) &&
      h(
        ManagerTodo,
        null,
        ...questions.map((item) =>
          h(
            "article",
            { key: item.turn_id || item.execution_id },
            h(
              "h4",
              null,
              ["interview", "requirements", "definition"].includes(item.step)
                ? "业务分析师请您确认"
                : "需要补充信息",
            ),
            h("p", { style: { whiteSpace: "pre-wrap" } }, item.text),
            h(WorkflowStepInput, {
              request,
              projectId,
              item,
              refresh: poll,
              sealMaterials: sealAttachments,
            }),
          ),
        ),
        ...waiting.map(decided),
      ),
    ...(tab === 0 ? [] : (release.unavailable_outputs ?? [])).map(
      ({ name, output }) =>
        h(
          "p",
          { key: output, role: "status" },
          `「${name}」的历史交付正文缺失，无法复核。请从备份恢复交付 ${output}。`,
        ),
    ),
    tab !== 0 &&
      (serviceItem
        ? h(
            ServiceRequests,
            {
              key: active.id,
              projectId,
              request,
              service: active.service || lifecycle,
              version: versionOf(active.service || lifecycle),
              selectedRequest: active.id,
              title: "本次办理进度和待办",
            },
            ...timeline(),
          )
        : timeline()),
  );
}

export function WorkflowManagerPage({ record, refresh }) {
  const { project, epoch, route, request, contribution, navigate } =
    useDomain();
  const root = route.params.root;
  const owner = record?.data?.owner_id;
  const service = route.params.service_id;
  const id = route.params.service_request;
  const scope = { project_id: project.id, epoch };
  const [matter, setMatter] = useState();
  const [error, fail] = useState("");
  const [attempt, retry] = useState(0);
  useEffect(() => {
    let alive = true;
    async function load() {
      try {
        fail("");
        if (!root) return;
        let linked = owner;
        if (!linked) {
          const track = await request(
            "query.domain.entity",
            { ...scope, entity_id: root },
            fresh,
          );
          if (
            track.type_ref !== "domain-onboarding.tracking:1" ||
            track.data.execution !== root
          )
            throw Error("找不到此执行对应的事项。");
          linked = track.data.matter;
        }
        const item = await request(
          "query.domain.entity",
          { ...scope, entity_id: linked },
          fresh,
        );
        if (item.id !== linked || item.project_id !== project.id)
          throw Error("事项与当前项目不一致。");
        if (alive)
          setMatter({
            ...item,
            execution: root,
            service:
              id === linked && [legacyIntake, lifecycle].includes(service)
                ? service
                : undefined,
          });
      } catch (error) {
        if (alive) fail(error.message);
      }
    }
    load();
    return () => {
      alive = false;
    };
  }, [root, owner, project.id, epoch, request, id, service, attempt]);
  function home() {
    navigate({ view: contribution, params: { tab: "intake" } });
  }
  async function locate() {
    try {
      const item = (await listCases(request, scope, () => true)).find(
        (row) => row.id === id,
      );
      if (!item?.execution) throw Error("尚未生成工作流程，请刷新后重试。");
      route.push({ root: item.execution });
    } catch (error) {
      fail(error.message);
    }
  }
  if (!root && id && [legacyIntake, lifecycle].includes(service))
    return h(
      "section",
      { className: "intake-manager" },
      h(
        "div",
        { className: "intake-manager-head" },
        h("h2", null, "团队主管"),
        h("button", { onClick: home }, "返回接入列表"),
      ),
      error && h("p", { role: "alert" }, error),
      h(ServiceRequests, {
        request,
        projectId: project.id,
        service,
        version: versionOf(service),
        selectedRequest: id,
        title: "本次办理进度和待办",
        onOpen: locate,
        showSubmission: true,
      }),
    );
  if (error)
    return h(
      "p",
      { role: "alert" },
      error,
      h("button", { onClick: () => retry((n) => n + 1) }, "重试"),
    );
  if (!matter) return h("p", { role: "status" }, "正在读取接入事项…");
  return h(
    "div",
    null,
    !record && h("h2", null, matter.data.title),
    h(Case, { request, scope, matter, refreshWork: refresh }),
  );
}

function CreateProject() {
  const { request, project, epoch, navigate, contribution, route } =
    useDomain();
  const [title, setTitle] = useState("");
  const [error, setError] = useState("");
  const [command, setCommand] = useState(() => crypto.randomUUID());
  const [busy, setBusy] = useState(false);
  return h(
    "main",
    { className: "intake-page" },
    h(
      "section",
      { className: "intake-create" },
      h("h2", null, "领域接入"),
      h(
        "form",
        {
          className: "intake-card intake-stack",
          onSubmit: async (event) => {
            event.preventDefault();
            setBusy(true);
            setError("");
            try {
              const result = await request("domain.project.create", {
                epoch,
                title: title.trim(),
                command_id: command,
                rsi: {
                  provide: true,
                  receive: true,
                  auto_reflect: true,
                  auto_adopt: false,
                },
              });
              navigate({
                view: contribution,
                project: result.id,
                params: {
                  tab: "intake",
                  ...(route.params.from_domain && {
                    from_domain: route.params.from_domain,
                  }),
                  ...(route.params.from_project && {
                    from_project: route.params.from_project,
                  }),
                },
              });
            } catch (e) {
              setError(e.message);
            } finally {
              setBusy(false);
            }
          },
        },
        h("h3", null, "新建接入项目"),
        h(
          "p",
          null,
          "选择左侧已有项目，或新建项目来整理业务材料、讨论需求和定义领域包。",
        ),
        h(
          "div",
          { className: "intake-fields" },
          h(
            "label",
            null,
            "项目名称",
            h("input", {
              value: title,
              required: true,
              disabled: busy,
              placeholder: "例如 现场作业记录",
              onChange: (e) => {
                setTitle(e.target.value);
                setCommand(crypto.randomUUID());
              },
            }),
          ),
          h(
            "button",
            { className: "primary", disabled: busy || !title.trim() },
            "新建接入项目",
          ),
        ),
        project.id &&
          h(
            "button",
            {
              type: "button",
              onClick: () =>
                navigate({ view: contribution, params: { tab: "intake" } }),
            },
            "返回当前项目",
          ),
        error && h("p", { role: "alert" }, error),
      ),
    ),
  );
}
export function Onboarding() {
  const { request, project, epoch, route } = useDomain();
  if (!project.id || route.params.create === "yes") return h(CreateProject);
  return h(Case, {
    key: project.id,
    request,
    scope: { project_id: project.id, epoch },
  });
}
