import {
  createElement as h,
  useDomain,
  useEffect,
  useState,
} from "/assets/devdesk-ui.mjs";

export function Records() {
  const { project, epoch, request } = useDomain();
  return project.id
    ? h(Register, {
        key: project.id,
        request,
        scope: { project_id: project.id, epoch },
      })
    : h("p", null, "请先选择项目。");
}

function Register({ request, scope }) {
  const { input, output, flow, fields, label } = specification;
  const [form, setForm] = useState({});
  const [pending, setPending] = useState(null);
  const [run, setRun] = useState(null);
  const [page, setPage] = useState({});
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const [reload, refresh] = useState(0);
  const [pages, setPages] = useState([null]);
  const fresh = { fresh: true };
  useEffect(() => {
    let live = true;
    request(
      "query.domain.entities",
      { ...scope, types: [output], limit: 10, after: pages.at(-1) },
      fresh,
    )
      .then((data) => {
        if (live) setPage(data);
      })
      .catch((e) => {
        if (live) setError(e.message);
      });
    return () => {
      live = false;
    };
  }, [pages, reload]);
  useEffect(() => {
    if (!run || run.terminal) return;
    let live = true;
    let timer;
    async function poll() {
      try {
        const { runtime } = await request(
          "query.domain.workflow",
          { ...scope, execution_id: run.id },
          fresh,
        );
        if (!live) return;
        if (
          [
            "completed",
            "failed",
            "cancelled",
            "blocked",
            "waiting_input",
            "needs_input",
          ].includes(runtime.status)
        ) {
          const reason = runtime.steps.find((step) => step.reason)?.reason;
          setRun({
            id: run.id,
            terminal: true,
            message:
              runtime.status === "completed"
                ? "已完成"
                : reason || "请在执行与交付查看详情",
          });
          setPages([null]);
        } else timer = setTimeout(poll, 1200);
      } catch (e) {
        if (live) setError(e.message);
      }
    }
    poll();
    return () => {
      live = false;
      clearTimeout(timer);
    };
  }, [run, reload]);
  async function submit(event) {
    event.preventDefault();
    if (busy) return;
    const id = pending?.id ?? crypto.randomUUID();
    setBusy(true);
    setError("");
    try {
      const data = {};
      for (const { name, type, required } of fields) {
        const v = form[name];
        if (type === "boolean") data[name] = Boolean(v);
        else if (required || v) data[name] = type === "string" ? v : Number(v);
      }
      let attempt = pending ?? { id, data };
      setPending(attempt);
      if (!attempt.start) {
        const owner = await request("domain.entity.put", {
          ...scope,
          type_ref: input,
          entity_id: id,
          expected_revision: 0,
          command_id: "input-" + id,
          data: attempt.data,
        });
        const { configuration } = await request(
          "query.work_configuration",
          {
            project_id: scope.project_id,
            domain_epoch: scope.epoch,
            owner_id: id,
            view: "start",
          },
          fresh,
        );
        if (configuration?.data.workflow_ref !== flow)
          throw Error("项目当前入口与该业务不一致，请核对项目设置。");
        attempt = {
          ...attempt,
          start: {
            ...scope,
            entity_id: id,
            expected_revision: owner.revision,
            work_configuration_ref: configuration.id,
            command_id: "run-" + id,
          },
        };
        setPending(attempt);
      }
      const receipt = await request("domain.workflow.start", attempt.start);
      setRun({ id: receipt.execution_id, message: "正在办理" });
      setForm({});
      setPending(null);
    } catch (e) {
      setError(e.message);
    } finally {
      setBusy(false);
    }
  }
  return h(
    "section",
    null,
    h("h2", null, label),
    h(
      "form",
      {
        onSubmit: submit,
        style: { display: "grid", gap: "1rem", maxWidth: "38rem" },
      },
      ...fields.map(({ name, type, required }) =>
        h(
          "label",
          { key: name },
          name,
          h("input", {
            disabled: busy || !!pending,
            type:
              type === "boolean"
                ? "checkbox"
                : type === "string"
                  ? "text"
                  : "number",
            required: required && type !== "boolean",
            step: type === "integer" ? 1 : "any",
            ...(type === "boolean"
              ? { checked: !!form[name] }
              : { value: form[name] ?? "" }),
            onChange: (e) =>
              setForm({
                ...form,
                [name]: type === "boolean" ? e.target.checked : e.target.value,
              }),
          }),
        ),
      ),
      h(
        "button",
        { className: "primary", disabled: busy || !!(run && !run.terminal) },
        busy ? "正在提交" : pending ? "重试原提交" : "提交办理",
      ),
    ),
    error && h("p", { role: "alert" }, error),
    run && h("p", { role: "status" }, run.message + " · " + run.id),
    h("h3", null, "办理记录"),
    h(
      "button",
      {
        onClick: () => {
          setError("");
          refresh((v) => v + 1);
        },
      },
      "刷新记录",
    ),
    page.records?.length === 0 && h("p", null, "还没有办理结果"),
    ...(page.records ?? []).map((row) =>
      h(
        "article",
        { key: row.id },
        h("h4", null, "记录 " + row.id),
        ...Object.entries(row.data).map(([key, value]) =>
          h(
            "p",
            { key },
            key +
              "　" +
              (typeof value === "object"
                ? JSON.stringify(value)
                : String(value)),
          ),
        ),
      ),
    ),
    pages.length > 1 &&
      h("button", { onClick: () => setPages(pages.slice(0, -1)) }, "上一页"),
    page.next_after &&
      h(
        "button",
        { onClick: () => setPages([...pages, page.next_after]) },
        "下一页",
      ),
  );
}
