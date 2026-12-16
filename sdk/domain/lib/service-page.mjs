import {
  createElement as h,
  useDomain,
  useEffect,
  useState,
} from "/assets/devdesk-ui.mjs";

export function Validation() {
  const { project, request } = useDomain();
  if (!project.id) return h("p", null, "请先选择项目。");
  return h(Trial, { key: project.id, project_id: project.id, request });
}

function Trial({ project_id, request }) {
  const [value, setValue] = useState(JSON.stringify(service.example, null, 2));
  const [job, setJob] = useState(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const scope = { project_id, service: service.id, version: service.version };
  const finished = ["completed", "failed", "cancelled"].includes(job?.status);
  useEffect(() => {
    if (!job || finished) return;
    let live = true;
    const timer = setTimeout(async () => {
      try {
        const item = await request(
          "service.get",
          { ...scope, request_id: job.request_id },
          { fresh: true },
        );
        if (live) setJob(item);
      } catch (e) {
        if (live) setError(e.message);
      }
    }, 500);
    return () => {
      live = false;
      clearTimeout(timer);
    };
  }, [job, finished]);
  async function act(method, params) {
    setError("");
    setBusy(true);
    try {
      const result = await request(method, { ...scope, ...params() });
      if (method === "service.submit") setJob(result);
    } catch (e) {
      setError(e.message);
    } finally {
      setBusy(false);
    }
  }
  return h(
    "section",
    null,
    h("h2", null, service.title),
    h(
      "label",
      null,
      "试用输入",
      h("textarea", {
        rows: 12,
        value,
        onChange: (e) => setValue(e.target.value),
      }),
    ),
    h(
      "button",
      {
        disabled: busy || (!!job && !finished),
        onClick: () =>
          act("service.submit", () => ({
            request_key: crypto.randomUUID(),
            input: JSON.parse(value),
            files: [],
            interaction_mode: "none",
          })),
      },
      "提交验证",
    ),
    job &&
      !finished &&
      h(
        "button",
        {
          disabled: busy,
          onClick: () =>
            act("service.cancel", () => ({
              request_id: job.request_id,
              command_id: crypto.randomUUID(),
            })),
        },
        "取消请求",
      ),
    error && h("p", { role: "alert" }, error),
    job &&
      h(
        "pre",
        null,
        JSON.stringify(job.result ?? job.error ?? job.status, null, 2),
      ),
    job?.files
      ?.filter((f) => f.kind === "final")
      .map((f) =>
        h(
          "button",
          {
            key: f.file_id,
            onClick: () =>
              act("bridge.service.download", () => ({
                request_id: job.request_id,
                file_id: f.file_id,
                revision: f.revision,
              })),
          },
          "下载 " + f.name,
        ),
      ),
  );
}
