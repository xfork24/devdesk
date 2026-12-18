// Rows are small. Fetch the original, redacted envelopes only for expanded rows.
const $ = (id) => document.getElementById(id);
const rows = $("journalRows");
const search = $("journalSearch");
const channel = $("journalKind");
const latest = $("journalLatest");
const older = $("journalOlder");
const newer = $("journalNewer");
const fold = $("journalFold");
const info = $("journalInfo");
const labels = { rpc: "RPC", file: "文件", sse: "SSE" };
const clock = new Intl.DateTimeFormat("zh-CN", {
  hour: "2-digit",
  minute: "2-digit",
  second: "2-digit",
  fractionalSecondDigits: 3,
  hourCycle: "h23",
});
let scope,
  generation = 0,
  pages,
  nextCursor,
  rendered,
  pending,
  timer;
function text(tag, value) {
  const item = document.createElement(tag);
  item.textContent = value;
  return item;
}
function url(query) {
  return "/journal?" + new URLSearchParams({ service: scope, ...query });
}

function row(item) {
  const line = document.createElement("details");
  line.dataset.channel = item.channel;
  line.dataset.seq = item.seq;
  if (item.failed) line.dataset.failed = "true";
  const header = document.createElement("summary");
  const event = item.channel === "sse" && item.method !== "GET /service/events";
  const status = event
    ? "事件 #" + item.id
    : (item.failed ? "错误" : "成功") + " · HTTP " + item.status;
  const method = text("strong", item.method);
  if (item.request_id) {
    const id = text("code", item.request_id.slice(0, 8));
    id.title = item.request_id;
    method.append(id);
  }
  header.append(
    text("span", labels[item.channel]),
    method,
    text("small", status),
    text("time", clock.format(item.time_ms)),
  );
  line.append(header);
  line.ontoggle = async () => {
    if (!line.isConnected) return;
    if (!line.open) {
      while (line.lastChild !== header) line.lastChild.remove();
      return;
    }
    const body = document.createElement("div");
    body.textContent = "正在读取…";
    line.append(body);
    try {
      const reply = await fetch(url({ seq: item.seq }));
      if (!reply.ok) throw Error("记录已过期，请刷新。");
      const event = await reply.json();
      if (!body.isConnected) return;
      body.replaceChildren();
      if (event.notice) return body.append(text("p", event.notice));
      const isEvent = item.channel === "sse" && event.response.event;
      for (const [title, data] of [
        ["请求", event.request],
        [isEvent ? "SSE 事件" : "响应", event.response],
      ]) {
        const panel = document.createElement("div");
        panel.append(
          text("h3", title),
          text("pre", JSON.stringify(data, null, 2)),
        );
        body.append(panel);
      }
      const offset =
        line.getBoundingClientRect().top - rows.getBoundingClientRect().top;
      if (offset > rows.clientHeight / 3) rows.scrollTop += offset;
    } catch {
      body.textContent = "记录已过期或不可用，请刷新。";
    }
  };
  return line;
}

async function update(force = false) {
  if (!scope || (pending === generation && !force)) return;
  const turn = generation;
  pending = turn;
  try {
    const response = await fetch(
      url({
        channel: channel.value,
        q: search.value.trim(),
        before: pages.at(-1),
      }),
    );
    if (!response.ok) throw Error();
    const page = await response.json();
    if (turn !== generation) return;
    if (!force && (pages.length > 1 || rows.querySelector("details[open]"))) {
      if (rendered < page.total) latest.textContent = "查看最新";
      return;
    }
    if (rendered === page.total && !force) return;
    rendered = page.total;
    nextCursor = page.items.at(-1)?.seq;
    older.disabled = !page.more;
    newer.disabled = pages.length === 1;
    fold.disabled = page.items.length === 0;
    latest.textContent = "刷新最新";
    info.textContent =
      "共 " +
      page.count +
      " 条 · 第 " +
      pages.length +
      " 页，最新在前" +
      (page.dropped ? " · 已移除较早的 " + page.dropped + " 条" : "");
    if (!page.items.length) {
      rows.replaceChildren(
        text("p", page.total ? "没有匹配的记录" : "暂无通讯记录"),
      );
      return;
    }
    rows.replaceChildren(...page.items.map(row));
  } catch {
    if (turn === generation) info.textContent = "暂时无法读取记录，请刷新。";
  } finally {
    if (pending === turn) pending = undefined;
  }
}

function reset(history = [0]) {
  generation++;
  clearTimeout(timer);
  timer = undefined;
  pages = history;
  rendered = 0;
  rows.replaceChildren();
  rows.scrollTop = 0;
  info.textContent = "正在读取记录…";
  older.disabled = newer.disabled = fold.disabled = true;
  update(true);
}

export function selectJournal(service) {
  scope = service;
  $("journalService").textContent = service;
  search.value = "";
  channel.value = "";
  reset();
}
export function notifyJournal() {
  if (!timer)
    timer = setTimeout(() => {
      timer = undefined;
      update();
    }, 150);
}

channel.onchange = latest.onclick = () => reset();
search.oninput = () => {
  clearTimeout(timer);
  timer = setTimeout(() => {
    timer = undefined;
    reset();
  }, 180);
};
older.onclick = () => reset([...pages, nextCursor]);
newer.onclick = () => reset(pages.slice(0, -1));
fold.onclick = () => {
  for (const item of rows.querySelectorAll("details[open]")) item.open = false;
};

// Also pick up file navigations and reconnects that do not go through post().
let visible = false;
new IntersectionObserver(([entry]) => {
  visible = entry.isIntersecting;
  if (visible) update();
}).observe($("journal"));
setInterval(() => {
  if (visible && !document.hidden) update();
}, 2000);
