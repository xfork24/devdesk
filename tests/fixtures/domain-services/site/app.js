// A stand-alone service client. It never sees the Host credential or a workflow ID.
const $ = (id) => document.getElementById(id);
const token = () => crypto.randomUUID();
let stream,
  current,
  contract,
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
const showError = (err) => ($("error").textContent = err.message);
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
  const response = await fetch(url, { method: "POST", body });
  const value = await response.json();
  if (!response.ok) throw Error(value.error);
  return value;
}
function api(op, body = {}) {
  return post(endpoint("api/" + op), JSON.stringify(body));
}
async function list() {
  const { items } = await api("list_requests");
  $("requests").replaceChildren();
  for (const r of items)
    button(
      $("requests"),
      (r.input.day ?? r.input.title) +
        " · " +
        labels[r.status] +
        " · " +
        r.request_id.slice(0, 8),
      () => openRequest(r.request_id),
      "list",
    );
}
async function choose() {
  stream?.close();
  selection++;
  current = null;
  $("id").textContent = "";
  for (const name of [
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
  $("title").textContent = contract.title;
  $("input").replaceChildren();
  $("images").hidden = !contract.max_files;
  $("interactive").checked = !contract.modes.includes("none");
  $("interactive").disabled = contract.modes.length === 1;
  for (const key of contract.input_schema.required) {
    const label = el(
      "label",
      { title: "标题", request: "申请说明", day: "业务日期" }[key] ?? key,
    );
    const input = el(key === "request" ? "textarea" : "input");
    input.name = key;
    input.required = true;
    if (contract.input_schema.properties[key].format === "date") {
      input.type = "date";
      const d = new Date();
      input.value = new Date(d.getTime() - 60000 * d.getTimezoneOffset())
        .toISOString()
        .slice(0, 10);
    }
    label.append(input);
    $("input").append(label);
  }
  await list();
}
$("form").onsubmit = async (event) => {
  event.preventDefault();
  $("submit").disabled = true;
  try {
    const input = Object.fromEntries(new FormData(event.target));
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
    $("submit").disabled = false;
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
function interact(r) {
  const panel = $("prompt"),
    i = r.interaction;
  panel.replaceChildren();
  if (!i) return;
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
      if (id === current) $("evidence").replaceChildren(table(data.fields));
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
  $("evidence").replaceChildren();
  let cursor = 0,
    refresh;
  let rendered = -1;
  const snapshot = async () => {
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
