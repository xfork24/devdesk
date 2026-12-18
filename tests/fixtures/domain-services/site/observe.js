const $ = (id) => document.getElementById(id);
const text = (id, v) => {
  $(id).textContent = v;
};
const status = {
  adopted: "已采纳",
  completed: "已完成",
  running: "处理中",
  waiting_interaction: "等待答复",
  approve: "确认",
  return: "退回",
  answer: "答复",
  cancelled: "已取消",
  failed: "失败",
  accepted: "已签收",
  waiting_input: "等待补充",
};
const names = {
  feasibility: "可行性分析",
  "solution-design": "方案设计",
  prototype: "原型试验",
  verification: "独立验证",
  "package-delivery": "研发交付",
  "package-repair": "修复",
  "package-change": "变更",
};
const labels = { business: "业务交互", rpc: "JSON-RPC", event: "SSE 事件流" };
const notes = {
  business: "原始提交和答复记录配对展示关联事件。早期记录没有完整的 RPC 信封。",
  rpc: "启用记录后，本站的进度查询与交互调用逐次保留请求、响应和 RPC 编号。",
  event:
    "从原请求回放的服务事件，按 seq 排序。可筛选 interaction、call.progress 等事件名。",
};
function fmt(ms) {
  return ms
    ? new Date(ms).toLocaleString("zh-CN", {
        month: "2-digit",
        day: "2-digit",
        hour12: false,
        hour: "2-digit",
        minute: "2-digit",
        second: "2-digit",
      })
    : "同步时间中";
}
function table(id, rows) {
  $(id).replaceChildren(
    ...rows.map((row) => {
      const tr = document.createElement("tr");
      for (const v of row) {
        const td = document.createElement("td");
        td.textContent = v;
        tr.append(td);
      }
      return tr;
    }),
  );
}
async function get(params) {
  const r = await fetch("/records?" + new URLSearchParams(params), {
    cache: "no-store",
  });
  if (!r.ok) throw Error("读取失败");
  return r.json();
}
let kind = "business",
  offset = 0,
  selected = null,
  asc = false,
  revision = 0;
function mark() {
  for (const item of $("list").children)
    item.setAttribute(
      "aria-pressed",
      String(item.dataset.id === String(selected)),
    );
}
async function show(row) {
  selected = row.id;
  mark();
  text("label", row.label + (row.seq ? " · #" + row.seq : ""));
  text("json", "读取中…");
  const data = await get({ id: row.id });
  if (selected !== row.id) return;
  text("json", JSON.stringify(data, null, 2));
  $("json").scrollTop = 0;
}
async function refresh(reset = false) {
  const current = ++revision;
  if (reset) selected = null;
  const data = await get({
    kind,
    offset,
    filter: $("filter").value,
    order: asc ? "asc" : "desc",
  });
  if (current !== revision) return;
  const v = data.snapshot,
    p = v.progress ?? {};
  text(
    "time",
    data.snapshot_at
      ? "停机快照 · " + fmt(data.snapshot_at) + " · 已暂停调度"
      : data.reconnecting
        ? "只读观察 · 正在重连"
        : "只读观察 · " + fmt(Date.now()) + " 更新",
  );
  text("title", (p.title ?? v.input?.title ?? "业务") + " · 接入进度");
  text(
    "phase",
    (data.snapshot_at ? "快照时状态　" : "") +
      (status[v.status] ?? v.status ?? "连接中") +
      "　" +
      (p.stage ?? p.activity ?? ""),
  );
  text("rid", (v.service ?? "") + "　/　" + (v.request_id ?? ""));
  table(
    "calls",
    [...(p.branches ?? [])]
      .reverse()
      .map((b) => [
        names[b.name] ?? b.name,
        b.revision,
        status[b.status] ?? b.status,
      ]),
  );
  table(
    "decisions",
    [...(v.decisions ?? [])]
      .reverse()
      .map((b) => [fmt(b.at), status[b.action] ?? b.action, b.role ?? ""]),
  );
  for (const b of document.querySelectorAll("[data-kind]")) {
    const k = b.dataset.kind;
    b.setAttribute("aria-pressed", String(k === kind));
    b.textContent = labels[k] + " " + data.counts[k].toLocaleString();
  }
  text("note", notes[kind]);
  const list = $("list"),
    scroll = reset ? 0 : list.scrollTop;
  list.replaceChildren(
    ...data.rows.map((row) => {
      const b = document.createElement("button"),
        meta = document.createElement("span");
      b.dataset.id = row.id;
      b.textContent = row.label;
      meta.textContent = (row.seq ? "#" + row.seq + " · " : "") + fmt(row.at);
      b.append(meta);
      b.onclick = () => show(row).catch(error);
      return b;
    }),
  );
  list.scrollTop = scroll;
  $("prev").disabled = offset === 0;
  $("next").disabled = offset + data.rows.length >= data.total;
  text(
    "count",
    data.total
      ? offset +
          1 +
          " – " +
          (offset + data.rows.length) +
          "　共 " +
          data.total.toLocaleString() +
          " 条"
      : "没有匹配的记录",
  );
  if (!data.rows.length) {
    text("json", "暂无记录");
    text("label", "");
    selected = null;
  } else if (selected === null) await show(data.rows[0]);
  else mark();
}
function error() {
  text("time", "暂时无法读取 · 将自动重试");
}
function go(index) {
  offset = index;
  refresh(true).catch(error);
}
for (const b of document.querySelectorAll("[data-kind]"))
  b.onclick = () => {
    kind = b.dataset.kind;
    $("filter").value = "";
    go(0);
  };
$("prev").onclick = () => go(Math.max(0, offset - 30));
$("next").onclick = () => go(offset + 30);
$("order").onclick = () => {
  asc = !asc;
  text("order", asc ? "最新在前" : "最早在前");
  go(0);
};
$("refresh").onclick = () => refresh().catch(error);
$("filter").oninput = () => go(0);
$("copy").onclick = async () => {
  try {
    await navigator.clipboard.writeText($("json").textContent);
    text("copy", "已复制");
  } catch {
    text("copy", "请手动复制");
  }
  setTimeout(() => text("copy", "复制 JSON"), 1300);
};
await refresh().catch(error);
setInterval(() => refresh().catch(error), 12000);
