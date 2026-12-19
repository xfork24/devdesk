// A stand-alone service client. It never sees the Host credential or a workflow ID.
import { notifyJournal, selectJournal } from "./journal.js";

const $ = (id) => document.getElementById(id);
const token = () => crypto.randomUUID();
let stream,
  current,
  contract,
  serviceGeneration = 0,
  listGeneration = 0,
  selection = 0;
const terminal = (s) => ["completed", "cancelled", "failed"].includes(s);
const labels = {
  queued: "已受理",
  running: "处理中",
  waiting_interaction: "等待答复",
  completed: "已完成",
  failed: "失败",
  cancelling: "取消中",
  cancelled: "已取消",
  blocked: "待核对",
};
const showError = (err) => {
  if (err.name !== "AbortError") $("error").textContent = err.message;
};
function el(tag, text = "") {
  const node = document.createElement(tag);
  node.textContent = text;
  return node;
}
function button(parent, title, action, style = "") {
  const b = el("button", title);
  b.className = style;
  b.onclick = async () => {
    b.disabled = true;
    try {
      await action();
    } catch (e) {
      showError(e);
    } finally {
      b.disabled = false;
    }
  };
  parent.append(b);
}
function endpoint(path, params = {}) {
  return (
    "/" +
    path +
    "?" +
    new URLSearchParams({ service: $("service").value, ...params })
  );
}
async function post(url, body) {
  const service = serviceGeneration;
  let response, value;
  try {
    response = await fetch(url, { method: "POST", body });
    value = await response.json();
  } catch {
    if (service === serviceGeneration)
      throw Error("未收到服务响应，请刷新记录核对。");
  }
  if (service !== serviceGeneration)
    throw new DOMException("服务已切换", "AbortError");
  notifyJournal();
  if (!response.ok) throw Error(value.error);
  return value;
}
function api(op, body = {}) {
  return post(endpoint("api/" + op), JSON.stringify(body));
}
async function list(cursor = null) {
  const version = ++listGeneration;
  const { items, next_cursor } = await api(
    "list_requests",
    cursor == null ? {} : { cursor },
  );
  if (version !== listGeneration) return;
  if (cursor == null) $("requests").replaceChildren();
  else $("requests").querySelector(".more")?.remove();
  for (const r of items)
    button(
      $("requests"),
      (r.input?.day ??
        r.input?.title ??
        r.interaction?.data?.title ??
        r.service) +
        " · " +
        labels[r.status] +
        " · " +
        r.request_id.slice(0, 8),
      () => openRequest(r.request_id),
      "list",
    );
  if (next_cursor != null)
    button($("requests"), "加载更多请求", () => list(next_cursor), "more");
}
async function choose() {
  stream?.close();
  serviceGeneration++;
  listGeneration++;
  selection++;
  current = null;
  contract = null;
  selectJournal($("service").value);
  $("submit").disabled = true;
  $("files").value = "";
  $("transfer").value = "";
  $("stream").textContent = "外部协作网站";
  $("title").textContent = "业务进度";
  $("status").textContent = "请提交或选择一项请求";
  delete $("status").dataset.state;
  $("id").textContent = "";
  for (const name of [
    "input",
    "requests",
    "flow",
    "controls",
    "prompt",
    "artifacts",
    "evidence",
    "events",
    "result",
    "error",
  ])
    $(name).replaceChildren();
  contract = await api("describe");
  $("submit").disabled = false;
  $("title").textContent = contract.title;
  $("input").replaceChildren();
  $("images").hidden = !contract.max_files;
  $("interactive").checked = !contract.modes.includes("none");
  $("interactive").disabled = contract.modes.length === 1;
  const schema = contract.input_schema;
  for (const key of schema.required ?? []) {
    const spec = schema.properties[key];
    const label = el(
      "label",
      {
        title: "标题",
        request: "申请说明",
        day: "业务日期",
        intent: "接入意图",
        frontend: "交付前端",
        delivery_modes: "业务交付模式",
        csv: "CSV 内容",
      }[key] ?? key,
    );
    const choices = spec.enum ?? spec.items?.enum;
    const input = el(
      choices
        ? "select"
        : ["request", "csv"].includes(key) ||
            ["object", "array"].includes(spec.type)
          ? "textarea"
          : "input",
    );
    input.name = key;
    input.required = true;
    if (choices) {
      for (const value of choices)
        input.add(
          new Option(
            {
              create: "新建领域包",
              add: "增设业务",
              modify: "修改规则",
              external: "外部网站",
              internal: "内部验证",
              workbench: "生产工作台",
              headless: "仅提供服务",
              none: "无需审核",
              interactive: "交互确认",
            }[value] ?? value,
            value,
          ),
        );
      if (spec.type === "array") input.multiple = true;
      if (input.options.length) input.options[0].selected = true;
    } else if (spec.format === "date") {
      input.type = "date";
      const d = new Date();
      input.value = new Date(d.getTime() - 60000 * d.getTimezoneOffset())
        .toISOString()
        .slice(0, 10);
    } else if (["integer", "number"].includes(spec.type)) input.type = "number";
    label.append(input);
    $("input").append(label);
  }
  if (schema.properties?.target?.properties?.baseline_ref) {
    const intent = $("form").elements.namedItem("intent");
    const block = el("div");
    $("input").append(block);
    const activate = async () => {
      block.replaceChildren();
      const kind = intent.value;
      if (kind === "create") return;
      const catalog = await api("query", { operation: "targets", input: {} });
      if (kind !== intent.value || !intent.isConnected) return;
      const name = el("label", "目标领域包"),
        pick = el("select");
      pick.name = "baseline_ref";
      pick.required = true;
      pick.add(new Option("选择受权基线", ""));
      for (const t of catalog.targets)
        pick.add(
          new Option(
            t.title + " · " + t.baseline_ref.slice(0, 10),
            t.baseline_ref,
          ),
        );
      name.append(pick);
      const field = el("label", "业务标识"),
        business = el(kind === "modify" ? "select" : "input");
      business.required = true;
      business.name = "business_id";
      field.append(business);
      pick.onchange = () => {
        if (kind !== "modify") return;
        business.replaceChildren();
        for (const b of catalog.targets.find(
          (t) => t.baseline_ref === pick.value,
        )?.businesses ?? [])
          business.add(new Option((b.title || b.id) + " · " + b.id, b.id));
      };
      const prior = el("label", "原交接申请编号（可选）"),
        previous = el("input");
      previous.name = "previous_request_id";
      prior.append(previous);
      block.append(name, field, prior);
    };
    intent.onchange = () => activate().catch(showError);
  }
  await list();
}
$("form").onsubmit = async (event) => {
  event.preventDefault();
  if (!contract) return;
  const service = serviceGeneration;
  $("submit").disabled = true;
  try {
    const form = new FormData(event.target);
    const input = Object.fromEntries(form);
    for (const [key, spec] of Object.entries(
      contract.input_schema.properties ?? {},
    )) {
      if (!form.has(key)) continue;
      if (["integer", "number"].includes(spec.type))
        input[key] = Number(form.get(key));
      if (spec.type === "array" && spec.items?.enum)
        input[key] = form.getAll(key);
      else if (["object", "array", "boolean"].includes(spec.type))
        input[key] = JSON.parse(form.get(key));
    }
    if (input.baseline_ref && input.business_id) {
      input.target = {
        business_id: input.business_id,
        baseline_ref: input.baseline_ref,
      };
      delete input.business_id;
      delete input.baseline_ref;
      if (!input.previous_request_id) delete input.previous_request_id;
    }
    const files = [];
    if (contract.max_files) {
      for (const f of $("files").files) {
        $("transfer").value = "正在上传 " + f.name;
        files.push(
          (await post(endpoint("upload", { name: f.name, key: token() }), f))
            .file_id,
        );
      }
      $("transfer").value = files.length + " 份已上传";
    }
    const args = { request_key: token(), input, files };
    if ($("interactive").checked) args.interaction_mode = "interactive";
    const receipt = await api("submit", args);
    await openRequest(receipt.request_id);
    await list();
  } catch (e) {
    showError(e);
  } finally {
    if (service === serviceGeneration) $("submit").disabled = false;
  }
};
function table(fields, edit = false) {
  const table = el("table"),
    header = el("tr");
  for (const k of ["位置", "字段", "原文", "置信度", "采用值", "备注"])
    header.append(el("th", k));
  table.append(header);
  for (const f of fields) {
    const row = el("tr");
    for (const v of [
      f.cell,
      f.key,
      f.raw,
      f.confidence == null ? "无评分" : (100 * f.confidence).toFixed(1) + "%",
    ])
      row.append(el("td", v ?? ""));
    const td = el("td");
    if (edit) {
      const input = el("input");
      input.value = f.value ?? "";
      input.dataset.cell = f.cell;
      input.dataset.original = input.value;
      td.append(input);
    } else td.textContent = f.value ?? "留空";
    row.append(td, el("td", f.issue ?? f.decision ?? ""));
    table.append(row);
  }
  return table;
}
const SIGNING_ROLES = new Set([
  "approver",
  "developer_authorizer",
  "release_approver",
]);
function interact(r) {
  const panel = $("prompt"),
    i = r.interaction;
  if (i && panel.dataset.identity === i.interaction_id) return;
  panel.replaceChildren();
  panel.dataset.identity = i?.interaction_id ?? "";
  if (!i) return;
  const props = i.schema?.properties ?? {};
  // H1, H2 and H3 are signed by a person in the Host. A site token cannot sign, so the
  // site only hands the person over: it asks for the Host link and shows it.
  if (SIGNING_ROLES.has(i.role)) {
    panel.append(
      el("h3", i.data.label ?? "需要人在 Host 中签署"),
      el("small", "所需身份 " + i.role),
    );
    if (i.data.question) panel.append(el("p", i.data.question));
    if (i.data.sha256)
      panel.append(el("small", "送审稿 SHA-256 " + i.data.sha256));
    button(
      panel,
      "在 Host 中签署",
      async () => {
        const link = await api("interaction_link", {
          request_id: r.request_id,
        });
        const a = el("a", "打开 Host 签署页");
        // The path is relative to the Host. A production site prefixes its configured Host origin.
        a.href = link.path;
        a.target = "_blank";
        a.rel = "noopener noreferrer";
        panel.append(a);
      },
      "primary",
    );
    return;
  }
  if (i.data.label || props.input || i.data.binding) {
    const who = {
      requester: "申请人",
      reviewer: "复核人",
      approver: "业务签署人",
      developer_authorizer: "研发授权人",
      release_approver: "上线负责人",
    };
    panel.append(
      el("h3", i.data.label ?? "补充业务事实"),
      el("small", "所需身份 " + (who[i.role] ?? i.role)),
      el("p", i.data.question),
    );
    if (i.data.sha256)
      panel.append(el("small", "送审稿 SHA-256 " + i.data.sha256));
    for (const option of i.data.options ?? []) panel.append(el("p", option));
    const fields = {};
    for (const [k, def] of Object.entries(props)) {
      const label = el(
        "label",
        {
          input: "答复内容",
          intent: "答复影响",
          reason: "审批意见",
          retest: "退回实现并加入复测（可选 JSON）。仅补验收说明时留空。",
          suggestion: "自愿提交改进建议（与本次业务决定分开记录）",
        }[k] ?? k,
      );
      const control = el(def.enum ? "select" : "textarea");
      control.name = k;
      if (k === "retest") {
        control.rows = 5;
        control.placeholder = JSON.stringify(
          {
            clause: "exceptions",
            actual: "实际未拒绝",
            case: {
              kind: "negative",
              input: { value: -1 },
              expected: {},
              reason: "已签错误码",
            },
          },
          null,
          2,
        );
      }
      for (const key of def.enum ?? [])
        control.add(
          new Option(
            {
              supplement: "补充事实",
              change_requirements: "变更已签范围并停止旧修订",
            }[key] ?? key,
            key,
          ),
        );
      if (def.maxLength) control.maxLength = def.maxLength;
      label.append(control);
      panel.append(label);
      fields[k] = control;
    }
    const attachments = el("input");
    attachments.type = "file";
    attachments.multiple = true;
    if (i.attachments) {
      const label = el("label", "补充材料");
      label.append(attachments);
      panel.append(label);
    }
    for (const action of i.actions) {
      button(
        panel,
        { answer: "提交答复", approve: "签署当前版本", return: "退回修改" }[
          action
        ] ?? action,
        async () => {
          const answer = {};
          for (const [k, field] of Object.entries(fields))
            if (field.value.trim()) {
              if (k === "retest" && action !== "return")
                throw Error("有复测反例时请退回修改");
              answer[k] =
                props[k].type === "object"
                  ? JSON.parse(field.value)
                  : field.value.trim();
            }
          if (action === "return" && !answer.reason)
            throw Error("请填写退回依据");
          const files = [];
          for (const f of attachments.files)
            files.push(
              (
                await post(
                  endpoint("upload", { name: f.name, key: token() }),
                  f,
                )
              ).file_id,
            );
          await api("respond", {
            request_id: r.request_id,
            command_id: token(),
            interaction_id: i.interaction_id,
            revision: i.revision,
            action,
            sha256: i.data.sha256,
            answer,
            ...(files.length ? { files } : {}),
          });
          await openRequest(r.request_id);
        },
        action === "return" ? "warn" : "primary",
      );
    }
    return;
  }
  panel.append(el("h3", i.role === "reviewer" ? "复核内容" : "审批送审稿"));
  if (i.data.message) panel.append(el("p", i.data.message));
  if (i.data.fields) panel.append(table(i.data.fields, true));
  if (i.data.sha256) panel.append(el("small", "SHA-256 " + i.data.sha256));
  const answer = el("textarea");
  answer.placeholder = "填写补充说明或退回原因";
  panel.append(answer);
  for (const action of i.actions) {
    button(
      panel,
      { confirm: "确认复核", approve: "批准发布", return: "退回重审" }[
        action
      ] ?? action,
      async () => {
        let body = {};
        if (i.data.fields)
          body.changes = [...panel.querySelectorAll("input")]
            .filter((t) => t.value !== t.dataset.original)
            .map((t) => ({ cell: t.dataset.cell, value: t.value || null }));
        else if (i.role === "approver") body = { reason: answer.value };
        else if (answer.value) body = { clarification: answer.value };
        await api("respond", {
          command_id: token(),
          request_id: r.request_id,
          interaction_id: i.interaction_id,
          revision: i.revision,
          action,
          answer: body,
          sha256: i.data.sha256,
        });
        await openRequest(r.request_id);
      },
      action === "return" ? "warn" : "primary",
    );
  }
}
async function render(r) {
  const id = r.request_id;
  const session = selection;
  if (id !== current) return;
  $("status").dataset.state = r.status;
  $("status").textContent = [
    labels[r.status],
    r.progress?.stage,
    r.progress?.total ? [r.progress.current, r.progress.total].join(" / ") : "",
    r.pending,
    r.error?.message,
  ]
    .filter(Boolean)
    .join(" · ");
  $("controls").replaceChildren();
  if (!terminal(r.status) && r.status !== "cancelling")
    button(
      $("controls"),
      "取消请求",
      async () => {
        await api("cancel", { request_id: id, command_id: token() });
        await openRequest(id);
      },
      "warn",
    );
  const flow = $("flow");
  flow.replaceChildren();
  const progress = r.progress ?? {};
  if (progress.model_revision) {
    flow.append(el("h3", "业务模型 · 第 " + progress.model_revision + " 版"));
    for (const [key, label] of Object.entries({
      activity: "当前工作",
      responsible_role: "责任岗位",
      waiting_for: "等待",
      milestones: "已完成",
      changes: "本版变化",
      open_questions: "未决问题",
    })) {
      const value = progress[key];
      if (value?.length)
        flow.append(
          el(
            "p",
            label + "　" + (Array.isArray(value) ? value.join("、") : value),
          ),
        );
    }
    for (const f of progress.findings ?? []) {
      const line = el("details");
      const verdict =
        {
          supported: "符合预期",
          conditional: "存在限制",
          refuted: "反例推翻假设",
          insufficient: "依据不足",
        }[f.conclusion] ?? f.conclusion;
      line.append(
        el(
          "summary",
          f.activity + " · 第 " + f.model_revision + " 版 · " + verdict,
        ),
      );
      for (const text of [...(f.findings ?? []), ...(f.limitations ?? [])])
        line.append(el("p", text));
      for (const c of f.cases ?? [])
        line.append(
          el(
            "pre",
            "预期 " +
              JSON.stringify(c.expected) +
              "\n实际 " +
              JSON.stringify(c.actual),
          ),
        );
      flow.append(line);
    }
    if (progress.branches?.length) {
      const details = el("details");
      details.append(el("summary", "办理分支"));
      for (const b of progress.branches)
        details.append(
          el("p", b.name + " · 第 " + b.revision + " 轮 · " + b.status),
        );
      flow.append(details);
    }
    if (r.effects?.length) {
      const audit = el("details");
      audit.append(
        el("summary", "已发生的影响"),
        el("pre", JSON.stringify(r.effects, null, 2)),
      );
      flow.append(audit);
    }
    if (r.result?.instructions)
      flow.append(
        el("p", r.result.instructions),
        el("pre", JSON.stringify(r.result.services, null, 2)),
      );
  }
  interact(r);
  $("artifacts").replaceChildren();
  $("result").textContent =
    r.result?.reviewed === false
      ? "未审核 · 请按逐值明细核对"
      : r.result?.reviewed
        ? "已签署发布"
        : (r.result?.title ?? "");
  for (const f of r.files) {
    const item = el("div");
    item.className = "file";
    item.dataset.kind = f.kind;
    item.dataset.id = f.file_id;
    const link = el("a", f.name);
    link.download = f.name;
    link.href = endpoint("file", {
      request_id: id,
      file_id: f.file_id,
      revision: f.revision,
    });
    item.append(
      { input: "原件", intermediate: "过程文件", final: "正式交付" }[f.kind],
      link,
      el("small", f.sha256),
    );
    if (f.kind === "final") {
      if (r.acknowledged?.[f.file_id]) item.append(" 已签收");
      else
        button(item, "签收", async () => {
          await api("acknowledge", {
            request_id: id,
            file_id: f.file_id,
            sha256: f.sha256,
            revision: f.revision,
            command_id: token(),
          });
          await openRequest(id);
        });
    }
    $("artifacts").append(item);
    if (f.file_id === r.result?.detail_file_id) {
      const data = await (await fetch(link.href)).json();
      if (session !== selection) return;
      $("evidence").replaceChildren(table(data.fields));
    }
  }
}
async function openRequest(id) {
  stream?.close();
  const session = ++selection;
  current = id;
  $("id").textContent = id;
  $("error").textContent = "";
  $("events").replaceChildren();
  $("prompt").dataset.identity = "";
  $("evidence").replaceChildren();
  let cursor = 0,
    refresh;
  let rendered = -1;
  const snapshot = async () => {
    if (session !== selection) return;
    const r = await api("get", { request_id: id });
    if (session === selection && r.revision > rendered) {
      rendered = r.revision;
      await render(r);
    }
  };
  await snapshot();
  if (session !== selection) return;
  stream = new EventSource(endpoint("events", { request_id: id }));
  stream.onopen = () => {
    if (session !== selection) return;
    $("stream").textContent = "实时进度已连接";
  };
  stream.onerror = () => {
    if (session !== selection) return;
    $("stream").textContent = "正在重新连接";
    snapshot().catch(showError);
  };
  for (const type of [
    "request.accepted",
    "request.started",
    "progress",
    "message",
    "file.available",
    "interaction.required",
    "interaction.resolved",
    "interaction.closed",
    "call.progress",
    "request.cancelling",
    "request.cancelled",
    "request.completed",
    "request.failed",
  ]) {
    stream.addEventListener(type, (event) => {
      if (session !== selection) return;
      const value = JSON.parse(event.data);
      if (value.seq <= cursor) return;
      cursor = value.seq;
      $("events").prepend(
        el("li", cursor + " · " + type + " " + (value.detail?.stage ?? "")),
      );
      if ($("events").childElementCount > 100) $("events").lastChild.remove();
      notifyJournal();
      clearTimeout(refresh);
      refresh = setTimeout(() => snapshot().catch(showError), 80);
      if (terminal(value.status)) {
        stream.close();
        $("stream").textContent = "已收到结束事件";
        list().catch(showError);
      }
    });
  }
}
$("service").onchange = () => choose().catch(showError);
$("refresh").onclick = () => list().catch(showError);
for (const name of await (await fetch("/services")).json())
  $("service").add(new Option(name, name));
await choose().catch(showError);
