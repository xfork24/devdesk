// Only tests the isolated Web bridge, project events, and the SDK/Kit workspace.
import {
  createElement as h,
  useDomain,
  useState,
  useEffect,
} from "/assets/devdesk-ui.mjs";
export function Letters() {
  const { project, epoch, request, route, navigate, events, streamGeneration } =
    useDomain();
  const [page, setPage] = useState({});
  const [cursor, setCursor] = useState([null]);
  const [selected, select] = useState("");
  const [error, fail] = useState("");
  const [generation, update] = useState(0);
  const [streamResult, setStreamResult] = useState("");
  function checkLimit() {
    const streams = Array.from({ length: 5 }, () => events());
    const excess = streams[4];
    excess.onerror = (error) => {
      if (excess.readyState !== excess.CLOSED || error.data !== "busy") {
        setStreamResult("未正确拒绝");
        streams.forEach((s) => s.close());
        return;
      }
      streams[0].close();
      const next = events();
      next.onopen = () => {
        streams.forEach((s) => s.close());
        next.close();
        setStreamResult("第 5 条已拒绝，释放后可订阅");
      };
    };
  }
  const scope = { project_id: project.id, epoch };
  const type = "intake-register.letter:1";
  useEffect(() => {
    if (!project.id) return;
    const source = events(project.id);
    let timer;
    source.onmessage = () => {
      if (timer) return;
      timer = setTimeout(() => {
        timer = null;
        update((n) => n + 1);
      }, 180);
    };
    return () => {
      source.close();
      clearTimeout(timer);
    };
  }, [project.id, events, streamGeneration]);
  useEffect(() => {
    if (!project.id) return;
    const controller = new AbortController();
    request(
      "query.domain.entities",
      { ...scope, types: [type], limit: 10, after: cursor.at(-1) },
      { fresh: true, signal: controller.signal },
    )
      .then((reply) => {
        if (!controller.signal.aborted) setPage(reply);
      })
      .catch((e) => {
        if (!controller.signal.aborted) fail(e.message);
      });
    return () => controller.abort();
  }, [cursor, project.id, generation, streamGeneration]);
  function perform(action) {
    return async (event) => {
      event.preventDefault();
      try {
        await action(event);
        update((n) => n + 1);
      } catch (e) {
        fail(e.message);
      }
    };
  }
  async function create(event) {
    const title = new FormData(event.currentTarget).get("title");
    const result = await request("domain.project.create", {
      title,
      epoch,
      command_id: crypto.randomUUID(),
    });
    project.select(result.id);
  }
  async function save(event) {
    const title = new FormData(event.currentTarget).get("title");
    const record = await request("domain.entity.put", {
      ...scope,
      command_id: crypto.randomUUID(),
      entity_id: crypto.randomUUID(),
      expected_revision: 0,
      type_ref: type,
      data: { title, category: "normal", confirmed: true },
    });
    select(record.id);
    setCursor([null]);
  }
  const button = (title, onClick) =>
    h("button", { onClick, key: title }, title);
  const form = (label, action, title) =>
    h(
      "form",
      { onSubmit: perform(action) },
      h("label", {}, label, h("input", { name: "title", required: true })),
      h("button", { type: "submit" }, title),
    );
  const current = page.records?.find(({ id }) => id === selected);
  const last = current?.workflow?.last;
  return h(
    "section",
    {},
    h("h1", {}, "来件登记"),
    !project.id && button("检查订阅上限", checkLimit),
    streamResult && h("p", {}, streamResult),
    error && h("p", { role: "alert" }, error),
    button("打开内核设置", () => navigate({ view: "settings" })),
    route.params.create === "yes" && form("登记项目名称", create, "创建"),
    !project.id
      ? h("h2", {}, "尚未选择登记项目")
      : h(
          "section",
          { "aria-label": "来件列表" },
          h("h2", {}, "新建来件"),
          form("来件标题", save, "录入来件"),
          h("h2", {}, "来件列表"),
          page.records?.map(({ id, data }) =>
            h("button", { key: id, onClick: () => select(id) }, data.title),
          ),
          cursor.length > 1 &&
            button("上一页", () => setCursor(cursor.slice(0, -1))),
          page.next_after &&
            button("下一页", () => setCursor([...cursor, page.next_after])),
          current &&
            !current.workflow?.active &&
            button(
              "发起登记流程",
              perform(() =>
                request("domain.workflow.start", {
                  ...scope,
                  command_id: crypto.randomUUID(),
                  entity_id: selected,
                  expected_revision: current.revision,
                  workflow_ref: "intake-register.register:1",
                  mode: "manual",
                }),
              ),
            ),
          last &&
            button("登记流程", () =>
              route.push({ tab: "execution", root: last.id }),
            ),
          last &&
            current.workflow?.active &&
            button(
              "取消登记",
              perform(async () => {
                const { record, runtime } = await request(
                  "query.domain.workflow",
                  { ...scope, execution_id: last.id },
                  { fresh: true },
                );
                await request("workflow.cancel", {
                  project_id: project.id,
                  command_id: crypto.randomUUID(),
                  target: record.id,
                  expected_revision: record.revision,
                  payload: {
                    reason: "撤销登记",
                    plan_revision_id: runtime.active_plan_revision_id,
                    control_version: runtime.control_version,
                  },
                });
              }),
            ),
        ),
  );
}
