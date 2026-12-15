import {
  assignments,
  platformDraft,
  checkDefinition,
  methods,
  sections,
} from "./team-definition.mjs";
import {
  createElement as h,
  useDomain,
  uploadMaterial,
  useState,
  useEffect,
} from "/assets/devdesk-ui.mjs";
import {
  MaterialPicker,
  MaterialDownload,
  WorkflowDelegations,
  WorkflowInstanceView,
  WorkflowStepInput,
  PlanningProgress,
  ProjectImprovement,
  RoleConversation,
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
const phases = [
  "我的接入",
  "业务讨论",
  "业务说明与样例",
  "开发与验收",
  "上线与运行",
  "团队改进",
];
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

const reportFlow = "domain-onboarding.intake:1";
const handoffType = "domain-onboarding.handoff:1";
const dispatchFlow = "domain-onboarding.engineering:3";
const expansionType = "domain-onboarding.expansion:1";
const generalType = "domain-onboarding.application:1";
function NewMatter({ request, scope, open, busy, draft, close, launchError }) {
  const [id, setId] = useState(() => crypto.randomUUID());
  const [form, setForm] = useState(
    draft?.data ?? {
      title: "",
      request: "",
      day: "",
      destination: "",
      previous: "",
    },
  );
  const { route } = useDomain();
  const [expanding, setExpanding] = useState(
    !draft && Boolean(route.params.from_domain),
  );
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
            materials: attachments,
            ...(expanding && { business, baseline: snapshot }),
          };
      if (new TextEncoder().encode(JSON.stringify(data)).length > 16 * 1024)
        throw Error("说明过长，请把长篇内容作为文件上传，保留简短的业务目标。");
      await open(
        {
          id: draft?.id ?? id,
          ...(draft && { draft, editCommand: id }),
          type_ref: report
            ? "domain-onboarding.matter:1"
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
      input("title", "事项名称", "text", "例如 打桩记录整理"),
      !draft &&
        h(
          "label",
          null,
          "接入目标",
          h(
            "select",
            {
              value: report ? "report" : expanding ? "expansion" : "discovery",
              disabled,
              onChange: (e) => {
                setReport(e.target.value === "report");
                setExpanding(e.target.value === "expansion");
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
            h("option", { value: "report" }, "双表制表 · 试装与上线"),
          ),
        ),
      report && input("day", "示例业务日（可选）", "date"),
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
function DefinitionPanel({
  intake,
  decision,
  issues,
  handoff,
  busy,
  baseline,
}) {
  const [destination, setDestination] = useState(
    decision.data.extension?.engineering ?? "",
  );
  const [environment, setEnvironment] = useState("");
  const plan = decision.data.blueprint;
  if (issues.length)
    return h(
      "div",
      { role: "alert" },
      "请退回修订后重新复核",
      h("ul", null, ...issues.map((v, i) => h("li", { key: i }, v))),
    );
  const tasks = assignments(plan);
  if (decision.data.extension) {
    const change = decision.data.extension;
    const revised = new Set([...change.added, ...change.changed]);
    for (const target of Object.keys(tasks))
      tasks[target] = tasks[target].filter((item) => revised.has(item.id));
  }
  const signed =
    decision.signed &&
    decision.status === "completed" &&
    decision.confirmation_id &&
    !decision.withdrawn &&
    !decision.invalidated;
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
      "可配置 " +
        tasks.managed.length +
        " 项，待领域开发 " +
        tasks.domain.length +
        " 项，待平台开发 " +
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
    show("查看结构化定义", plan),
    signed &&
      tasks.platform.length > 0 &&
      h(PlatformDraft, { decision, intake, key: decision.confirmation_id }),
    signed &&
      tasks.domain.length > 0 &&
      h(
        "details",
        null,
        h("summary", null, "交给领域包工程师"),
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
            "启动或继续研发交接",
          ),
        ),
      ),
    signed &&
      !tasks.domain.length &&
      !tasks.platform.length &&
      h("p", null, "无工程缺口，可用 SDK 核对配置并构建。"),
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
  const [withdrawId] = useState(() => crypto.randomUUID());
  const [reason, setReason] = useState("");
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
        output,
        reason: reason.trim(),
      });
      await refresh();
    } catch (e) {
      fail(e.message);
    } finally {
      wait(false);
    }
  }
  const [sent, markSent] = useState(false);
  const candidate = builds?.find(
    ({ value }) =>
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
      markSent(true);
      await refresh();
    } catch (e) {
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
  return h(
    "article",
    { style: panel },
    h(
      "h3",
      null,
      name,
      " · ",
      decision.withdrawn
        ? "已撤回"
        : decision.invalidated
          ? "上游签署已撤回"
          : status === "completed"
            ? "已确认"
            : decision.signed
              ? "已签署，等待接纳"
              : "待核对",
    ),
    h("p", { style: { whiteSpace: "pre-wrap" } }, data.summary),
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

    status === "waiting_confirmation" &&
      !decision.signed &&
      !withdrawn &&
      typeof decision.accept_result === "boolean" &&
      label &&
      decision.execution_id &&
      h(
        "button",
        {
          type: "button",
          disabled:
            busy ||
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
                : !candidate),
          onClick: confirm,
        },
        sent ? "确认已提交" : label,
      ),
    status === "waiting_confirmation" &&
      kind === "requirements" &&
      !decision.signed &&
      !withdrawn &&
      !view &&
      h("p", null, "请先试算并核对本版样本。"),
    failure && h("p", { role: "alert" }, failure),
  );
}
function Team({ request, projectId, epoch, refresh }) {
  const [selected, setProject] = useState(null);
  const [error, fail] = useState("");
  useEffect(() => {
    let active = true;
    request(
      "query.workspace",
      { project_id: projectId, domain_epoch: epoch },
      fresh,
    )
      .then((v) => {
        if (active) setProject(v.active_project);
      })
      .catch((e) => {
        if (active) fail(e.message);
      });
    return () => {
      active = false;
    };
  }, [projectId, epoch, request]);
  return h(
    "section",
    null,
    h(
      "p",
      null,
      "这里讨论岗位经验和改进建议。当前事项的补充信息请在业务讨论中答复。",
    ),
    error && h("p", { role: "alert" }, error),
    selected &&
      h(RoleConversation, {
        project: selected,
        sealMaterials: sealAttachments,
        initialOwner: projectId,
        request,
        refresh,
        preferredAgentId: "domain-onboarding.agent.role.analyst",
      }),
    h(ProjectImprovement, { request, projectId }),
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
    ["blocked", "awaiting_first", "handed_over"].includes(job.state);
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
function Case({ request, scope }) {
  const projectId = scope.project_id;
  const [tab, change] = useState(0);
  const [history, setHistory] = useState([]);
  const [draft, setDraft] = useState();
  const [active, setActive] = useState();
  const [release, setRelease] = useState({});
  const [error, setError] = useState("");
  const [busy, setBusy] = useState(false);
  const [rev, refresh] = useState(0);
  const poll = async () => refresh((v) => v + 1);
  useEffect(() => {
    let alive = true;
    let timer;
    async function read() {
      try {
        if (tab === 0) {
          const items = [];
          let after;
          do {
            const page = await request(
              "query.domain.entities",
              {
                ...scope,
                types: [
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
            if (!alive) return;
            items.push(...page.records);
            after = page.next_after ?? undefined;
          } while (after);
          // Restarting an intake leaves the former execution linked for audit.
          // The entity query returns newest first, including across pages.
          const links = new Map();
          for (const link of items) {
            if (link.type_ref !== "domain-onboarding.tracking:1") continue;
            const previous = links.get(link.data.matter);
            if (!previous || link.creation_order > previous.creation_order)
              links.set(link.data.matter, link);
          }
          if (alive)
            setHistory(
              items
                .filter(
                  (x) =>
                    x.type_ref === "domain-onboarding.matter:1" ||
                    x.type_ref === generalType ||
                    x.type_ref === expansionType ||
                    x.type_ref === handoffType,
                )
                .map((x) => ({
                  ...x,
                  execution: links.get(x.id)?.data.execution,
                })),
            );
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
      if (alive && tab >= 1 && tab <= 4) timer = setTimeout(read, 4500);
    }
    read();
    return () => {
      alive = false;
      clearTimeout(timer);
    };
  }, [tab, active?.execution, rev, projectId, scope.epoch, request]);
  async function open(item, create = false) {
    setError("");
    setBusy(true);
    setRelease({});
    try {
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
        const entry =
          item.type_ref === handoffType
            ? dispatchFlow
            : item.type_ref === expansionType
              ? expansionType
              : item.type_ref === generalType
                ? selection.workflow_ref
                : reportFlow;
        let current = await config();
        if (!current) {
          const project = (
            await request(
              "query.workspace",
              { project_id: projectId, domain_epoch: scope.epoch },
              fresh,
            )
          ).active_project;
          if (!(await config()))
            await request("project.configuration.update", {
              project_id: projectId,
              domain_epoch: scope.epoch,
              target: projectId,
              expected_revision: project.revision,
              payload: selection,
              command_id: "intake-config-" + entity_id,
            });
          current = await config();
        }
        if (!current) throw Error("请先为项目选择接入规范。");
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
        if (
          !execution &&
          [
            reportFlow,
            dispatchFlow,
            expansionType,
            "domain-onboarding.discovery:1",
            selection.workflow_ref,
          ].includes(base) &&
          base !== entry
        ) {
          if (current.type === "work_configuration")
            throw Error("此事项的执行配置与所选接入目标不符。请核对工作配置。");
          await request("work.configuration.update", {
            project_id: projectId,
            domain_epoch: scope.epoch,
            target: entity_id,
            expected_revision: owner.revision,
            command_id: "entry-" + entity_id,
            payload: {
              workflow_ref: entry,
              standard_ref: selection.standard_ref,
            },
          });
          current = await config();
          owner = await request(
            "query.domain.entity",
            { ...scope, entity_id },
            fresh,
          );
        }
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
      setActive(item);
      change(1);
    } catch (e) {
      setError(e.message);
      await poll();
    } finally {
      setBusy(false);
    }
  }
  async function handoff(decision, destination, environment) {
    if (busy) return;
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
  const general = [generalType, expansionType].includes(active?.type_ref);
  return h(
    "main",
    { className: "intake-page" },
    h("h2", null, tab === 0 ? "领域接入" : (active?.data.title ?? "领域接入")),
    h(
      "nav",
      { className: "intake-nav" },
      ...phases.map((name, i) =>
        (engineering && [2, 4].includes(i)) ||
        ((general || !active) && [3, 4].includes(i))
          ? null
          : h(
              "button",
              {
                key: name,
                disabled: busy || (!active && i > 0 && i < 5),
                "aria-pressed": tab === i,
                onClick: () => {
                  change(i);
                  setError("");
                },
              },
              i === 2 && (general || !active) ? "领域包定义" : name,
            ),
      ),
    ),
    error && tab !== 0 && h("p", { role: "alert" }, error),
    tab === 0 &&
      h(
        "section",
        null,
        ...history.map((item) =>
          h(
            "div",
            { style: { ...panel, ...row }, key: item.id },
            item.data.title,
            " · ",
            item.type_ref === expansionType
              ? item.data.baseline.id + " · 新增业务 " + item.data.business
              : item.type_ref === generalType
                ? "领域包定义"
                : item.type_ref === handoffType
                  ? "研发交接"
                  : item.data.day || "双表制表",
            h(
              "button",
              {
                disabled: busy,
                onClick: () =>
                  !item.execution && item.data.previous
                    ? setDraft(item)
                    : open(item),
              },
              item.execution
                ? "继续办理"
                : item.data.previous
                  ? "核对关联修订"
                  : "继续提交",
            ),
          ),
        ),
        h(NewMatter, {
          key: draft?.id ?? "new",
          launchError: error,
          request,
          scope,
          open,
          busy,
          draft,
          close: () => setDraft(undefined),
        }),
      ),
    tab === 1 &&
      h(
        "section",
        null,
        h(
          "p",
          null,
          engineering
            ? "在开发与验收中查看委托、补问与回报。"
            : general
              ? "在这里跟进访谈、答复追问或补充材料。业务原文、独立复核结果和签署记录在「领域包定义」中。"
              : "在等待补充的环节答复或补件。完整需求、业务验收结果和上线范围需要您分别确认。",
        ),
        !general &&
          h(WorkflowDelegations, {
            request,
            projectId,
            root: active.execution,
            questionsOnly: true,
          }),
        ...(release.questions ?? []).map((item) =>
          h(
            "article",
            { style: panel, key: item.turn_id || item.execution_id },
            h(
              "h3",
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
        release.decisions?.some((x) => x.status === "waiting_confirmation") &&
          h(
            "button",
            { type: "button", onClick: () => change(2) },
            "查看待确认的材料",
          ),
        general &&
          release.decisions?.some(
            (x) =>
              x.kind === "definition" &&
              x.signed &&
              !x.withdrawn &&
              !x.invalidated,
          ) &&
          h(
            "button",
            { type: "button", onClick: () => change(2) },
            "查看已签署的领域包定义",
          ),
      ),
    tab === 2 &&
      h(
        "section",
        { style: panel },
        h("h3", null, general ? "业务原文" : active.data.day),
        h(RevisionSource, { previous: active.data.previous }),
        h("p", null, active.data.request),
        h(Attachments, {
          key: active.id,
          files: active.data.materials,
          project: projectId,
        }),
        !general &&
          h(Attachments, { files: active.data.references, project: projectId }),
        (release.holdout?.required || release.holdout?.can_opt_in) &&
          h(Holdout, {
            projectId,
            epoch: scope.epoch,
            root: active.execution,
            request,
            release,
            onChange: poll,
          }),
        ...(release.decisions ?? []).map((decision) =>
          h(Decision, {
            key: decision.output,
            baseline: active?.data?.baseline,
            request,
            scope,
            decision,
            handoff,
            launching: busy,
            builds: release.builds,
            holdout: release.holdout,
            refresh: poll,
          }),
        ),
        !(release.decisions ?? []).length &&
          h(
            "p",
            null,
            general
              ? "待分析师与架构师完成梳理、评审人独立复核后，可在这里确认领域包定义。"
              : "分析师提交业务说明后，可在此核对依据和试算。",
          ),
      ),
    tab === 3 &&
      h(
        "section",
        null,
        h(WorkflowDelegations, { request, projectId, root: active.execution }),
        ...(release.builds ?? []).map(({ value: v }) =>
          h(
            "article",
            { key: v.build_id, style: panel },
            h("h3", null, "试装成品 · " + v.domain),
            download(v.sample),
            h(BatchEvidence, { trial: v.trial }),
            show("试算与核验依据", v.trial),
            show("本次上线影响", v.baseline),
            h("p", null, "签名状态 " + v.signature),
            download(v.archive),
          ),
        ),
      ),
    tab === 4 &&
      h(
        "article",
        { style: panel },
        h("h3", null, job ? (status[job.state] ?? job.state) : "尚未提交上线"),
        job &&
          h(
            "p",
            null,
            "目标领域 " + job.candidate.domain + " · " + job.candidate.title,
          ),
        job?.project &&
          h(
            "p",
            null,
            "在目标领域选择项目 " + job.project + "，上传首单并下载成品。",
          ),
        job && show("签署和执行记录", job),
        job &&
          h(Recovery, {
            request,
            projectId,
            record: release.items[0],
            refresh: poll,
          }),
      ),
    (tab === 1 || (!general && tab > 1 && tab < 5)) &&
      active &&
      h(
        PlanningProgress,
        {
          key: active.execution,
          request,
          projectId,
          ownerId: active.id,
          onAdmitted: poll,
          waitForPlanningStatus: true,
        },
        h(WorkflowInstanceView, {
          request,
          projectId,
          ownerId: active.id,
          record: { id: active.execution, data: { owner_id: active.id } },
          refresh: poll,
        }),
      ),
    tab === 5 &&
      h(Team, { request, projectId, epoch: scope.epoch, refresh: poll }),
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
