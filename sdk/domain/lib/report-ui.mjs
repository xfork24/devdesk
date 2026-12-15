// Generated as a static iframe entry, with a JSON descriptor supplied by the SDK.
import {
  createElement as h,
  localDateInputValue,
  useEffect,
  useState,
  useDomain,
} from "/assets/devdesk-ui.mjs";
import {
  MaterialPicker,
  MaterialDownload,
  PlanningProgress,
} from "/assets/devdesk-kit.mjs";

const current = /*CONFIG*/ null;
const versions = [current, ...current.history];

async function idFor(project, day, revision) {
  const raw = new TextEncoder().encode(
    JSON.stringify([project, current.batch.split(":")[0], day, revision]),
  );
  const bytes = new Uint8Array(
    await crypto.subtle.digest("SHA-256", raw),
  ).slice(0, 16);
  bytes[6] = (bytes[6] & 15) | 128;
  bytes[8] = (bytes[8] & 63) | 128;
  const hex = Array.from(bytes, (n) => n.toString(16).padStart(2, "0")).join(
    "",
  );
  return [
    hex.slice(0, 8),
    hex.slice(8, 12),
    hex.slice(12, 16),
    hex.slice(16, 20),
    hex.slice(20),
  ].join("-");
}

function Feedback({ project_id, epoch, request, workbook }) {
  const [category, setCategory] = useState("rule");
  const [description, setDescription] = useState("");
  const [busy, setBusy] = useState(false);
  const [command, setCommand] = useState("");
  const [result, setResult] = useState();
  const [error, setError] = useState("");
  const discussion = category === "method";
  async function send(event) {
    event.preventDefault();
    if (busy || !description.trim()) return;
    const command_id = command || crypto.randomUUID();
    setCommand(command_id);
    setBusy(true);
    setError("");
    try {
      setResult(
        await request("workflow.release.feedback", {
          project_id,
          domain_epoch: epoch,
          command_id,
          workbook_id: workbook.id,
          sha256: workbook.data.sha256,
          category,
          description: description.trim(),
        }),
      );
    } catch (e) {
      setError(e.message);
    } finally {
      setBusy(false);
    }
  }
  return h(
    "details",
    null,
    h("summary", null, "反馈给原接入团队"),
    result
      ? h(
          "p",
          { role: "status" },
          "原接入项目 " +
            result.source_project +
            " · " +
            (result.state === "discussion"
              ? "已发送给原分析师，会话 " + result.session_id
              : "已关联修订草稿 " +
                result.matter +
                "。请在该项目继续办理，按新需求单独确认。"),
        )
      : h(
          "form",
          { onSubmit: send },
          h(
            "fieldset",
            { disabled: busy, style: { display: "grid", gap: 12 } },
            h("legend", null, "仅转交说明和来源编号，不复制工作簿。"),
            h(
              "label",
              null,
              "问题类别 ",
              h(
                "select",
                {
                  value: category,
                  onChange: (e) => {
                    setCategory(e.target.value);
                    setCommand("");
                    setError("");
                  },
                },
                h("option", { value: "rule" }, "规则或模板变更"),
                h("option", { value: "defect" }, "工具缺陷"),
                h("option", { value: "method" }, "需求分析方法改进"),
              ),
            ),
            h(
              "label",
              null,
              "问题说明 ",
              h("textarea", {
                value: description,
                required: true,
                maxLength: 2048,
                onChange: (e) => {
                  setDescription(e.target.value);
                  setCommand("");
                },
              }),
            ),
            h(
              "p",
              null,
              discussion
                ? "确认后发起一次模型讨论，可能产生费用。讨论不会自动改变工作方法。"
                : "先登记到原接入项目。现行规则与已交付成品保持不变。",
            ),
            h(
              "button",
              { type: "submit", disabled: !description.trim() },
              discussion ? "向原分析师发起改进讨论" : "创建关联修订草稿",
            ),
            error && h("p", { role: "alert" }, error),
          ),
        ),
  );
}

function screen({ project_id, epoch, request, report }) {
  const [day, setDay] = useState(localDateInputValue);
  const [revision, setRevision] = useState(1);
  const inputCount = report.labels.length;
  const blank = () =>
    Array.from({ length: inputCount + Number(!!report.template) }, () => []);
  const [files, setFiles] = useState(blank);
  const [uploads, setUploads] = useState({});
  const [received, setReceived] = useState({});
  const [status, setStatus] = useState("");
  const [busy, setBusy] = useState(false);
  const [running, setRunning] = useState(null);
  const [correction, setCorrection] = useState(null);
  const [history, setHistory] = useState([]);
  const [error, setError] = useState("");
  const [refresh, setRefresh] = useState(0);
  const scope = { epoch, project_id };
  const labels = [...report.labels, ...(report.template ? ["空白模板"] : [])];
  const unchanged =
    correction?.day === day &&
    correction.materials
      .slice(0, inputCount)
      .every((file, i) => files[i][0]?.sha256 === file.sha256);
  const ready =
    day &&
    !unchanged &&
    !busy &&
    !Object.values(uploads).some(Boolean) &&
    !running &&
    Number.isInteger(revision) &&
    revision > 0 &&
    labels.every((_, i) => files[i].length === 1) &&
    (!report.template || files[inputCount][0]?.sha256 === report.template);

  useEffect(() => {
    let active = true;
    const stop = new AbortController();
    const opts = { fresh: true, signal: stop.signal };
    const records = async (type) => {
      const rows = [];
      let after;
      do {
        const page = await request(
          "query.domain.entities",
          { ...scope, types: [type], limit: 50, after },
          opts,
        );
        rows.push(...page.records);
        after = page.next_after;
      } while (active && after);
      return rows;
    };
    const read = async () => {
      if (running) {
        if (running.planning) {
          const { record } = await request(
            "query.orchestration",
            {
              project_id,
              owner_id: running.owner_id,
              domain_epoch: epoch,
              view: "current",
              workspace_only: false,
            },
            opts,
          );
          if (!active) return;
          const root = record?.data?.root_instance_id;
          if (root === running.execution_id) {
            setRunning({ ...running, planning: false });
            setStatus("正在校验输入并生成工作簿…");
          } else if (record?.data?.status === "closed") {
            setRunning(null);
            setStatus("");
            setError(record.data.reason || "规划已停止，请核对原执行。");
          }
          return;
        }
        const view = await request(
          "query.domain.workflow",
          { ...scope, execution_id: running.execution_id },
          opts,
        );
        if (!active) return;
        const runtime = view.runtime ?? view.record?.data;
        const state = view.record?.data?.status ?? runtime?.status;
        const step = runtime?.steps?.find((s) =>
          ["failed", "waiting_input", "needs_reconciliation"].includes(
            s.status,
          ),
        );
        if (
          step ||
          ["cancelled", "failed", "blocked", "needs_reconciliation"].includes(
            state,
          )
        ) {
          setError(step?.reason || "处理未完成，请检查原执行并补正材料。");
          setRunning(null);
          setStatus("");
        } else if (state === "completed") {
          setRunning(null);
          setCorrection(null);
          setStatus("已完成制表和回读。请在下方核对并下载。");
        } else return;
      }
      const page = [];
      const revisions = new Map();
      let template;
      for (const version of versions) {
        if (!active) return;
        const [rows, batches] = await Promise.all([
          records(version.workbook),
          records(version.batch),
        ]);
        const byOwner = new Map(batches.map((batch) => [batch.id, batch.data]));
        for (const { data } of batches) {
          revisions.set(
            data.day,
            Math.max(data.revision, revisions.get(data.day) || 0),
          );
          const prior = data.materials.find(
            (f) => f.sha256 === report.template,
          );
          if (prior && prior.sha256 === report.template) template = prior;
        }
        for (const r of rows) {
          const batch = byOwner.get(r.origin?.owner_id);
          if (
            r.data?.plan_digest === version.plan_digest &&
            batch?.day === r.data.day &&
            r.origin?.root_id &&
            r.data?.verified &&
            r.data.output?.sha256 === r.data.sha256
          )
            page.push({ ...r, batch, version });
        }
      }
      if (!active) return;
      const latest = new Map();
      setHistory(
        page
          .sort(
            (a, b) =>
              b.data.day.localeCompare(a.data.day) ||
              b.batch.revision - a.batch.revision,
          )
          .map((entry) => {
            const date = entry.data.day;
            if (!latest.has(date)) latest.set(date, entry.batch.revision);
            return {
              ...entry,
              latest: latest.get(date),
              next: revisions.get(date) + 1,
            };
          }),
      );
      if (template)
        setFiles((old) =>
          old[inputCount].length
            ? old
            : [...old.slice(0, inputCount), [template]],
        );
    };
    let timer;
    const load = async () => {
      try {
        await read();
      } catch (failure) {
        if (active) setError(failure.message);
      }
      if (active && running) timer = setTimeout(load, 1500);
    };
    load();
    return () => {
      active = false;
      stop.abort();
      clearTimeout(timer);
    };
  }, [project_id, epoch, request, running, refresh]);

  function correct({ batch, next }) {
    setCorrection(batch);
    setDay(batch.day);
    setRevision(next);
    setError("");
    setStatus("请重新上传全部原表，核对后生成新版。");
    const t = batch.materials.find((f) => f.sha256 === report.template);
    const nextFiles = blank();
    if (t) nextFiles[inputCount] = [t];
    setFiles(nextFiles);
  }

  async function submit(event) {
    event.preventDefault();
    if (!ready) return;
    setBusy(true);
    setStatus("正在登记批次…");
    setError("");
    try {
      const entity_id = await idFor(project_id, day, revision);
      const materials = files.flat();
      const data = { day, revision, materials };
      let owner;
      try {
        owner = await request("domain.entity.put", {
          ...scope,
          entity_id,
          command_id: "report-put-" + entity_id,
          expected_revision: 0,
          type_ref: report.batch,
          data,
        });
      } catch (failure) {
        owner = await request(
          "query.domain.entity",
          { ...scope, entity_id },
          { fresh: true },
        ).catch(() => null);
        if (!owner) throw failure;
        if (
          owner.type_ref !== report.batch ||
          owner.data.day !== day ||
          owner.data.revision !== revision ||
          owner.data.materials.length !== materials.length ||
          owner.data.materials.some(
            (old, i) => old.sha256 !== materials[i].sha256,
          )
        )
          throw new Error("该业务日已有不同的材料或规则，请增加修订号。");
      }
      const selection = async () =>
        (
          await request(
            "query.work_configuration",
            {
              project_id,
              domain_epoch: epoch,
              owner_id: entity_id,
              view: "start",
            },
            { fresh: true },
          )
        ).configuration;
      let configured = await selection();
      if (!configured) {
        const project = (
          await request(
            "query.workspace",
            { project_id, domain_epoch: epoch },
            { fresh: true },
          )
        ).active_project;
        if (!(await selection()))
          await request("project.configuration.update", {
            project_id,
            domain_epoch: epoch,
            target: project_id,
            expected_revision: project.revision,
            command_id: "report-config-" + entity_id,
            payload: report.selection,
          });
        configured = await selection();
      }
      if (
        !configured ||
        configured.data.workflow_ref !== report.selection.workflow_ref ||
        configured.data.standard_ref !== report.selection.standard_ref
      )
        throw new Error("当前项目未采用该版本的制表规范，请联系项目负责人。");
      // The first launch freezes a work configuration. Replay its execution
      // instead of reusing the launch command with the newly frozen ID.
      let prior;
      let mode = configured.data.orchestration?.mode;
      if (configured.type === "work_configuration") {
        const { history } = await request(
          "query.work_configuration",
          {
            project_id,
            domain_epoch: epoch,
            owner_id: entity_id,
          },
          { fresh: true },
        );
        const instances = new Set(
          history.map((record) => record.data.instance_id),
        );
        if (instances.size > 1)
          throw new Error("该批次有多次执行，请核对历史成品后增加修订号。");
        if (instances.size) {
          mode = history[0].data.orchestration?.mode ?? mode;
          prior = {
            execution_id: history[0].data.instance_id,
            owner_id: entity_id,
          };
        }
      }
      const start =
        prior ??
        (await request("domain.workflow.start", {
          ...scope,
          entity_id,
          command_id: "report-run-" + entity_id,
          expected_revision: owner.revision,
          work_configuration_ref: configured.id,
        }));
      const planning =
        (mode ?? report.selection.orchestration?.mode) === "agent_auto";
      setRunning({ ...start, planning });
      setStatus(planning ? "正在检查制表计划…" : "正在校验输入并生成工作簿…");
    } catch (failure) {
      setError(failure.message);
      setStatus("");
    } finally {
      setBusy(false);
    }
  }

  return h(
    "section",
    { style: { maxWidth: 860, margin: "0 auto", padding: 24 } },
    h("h2", null, report.name),
    h("p", null, "当前规范 " + report.selection.standard_ref),
    h(
      "p",
      null,
      "选择业务日并上传对应工作簿。补正已登记的批次时请增加修订号。",
    ),
    h(
      "form",
      { onSubmit: submit },
      h(
        "fieldset",
        {
          disabled: busy || !!running,
          style: { display: "grid", gap: 16, padding: 20 },
        },
        h("legend", null, "新建报表"),
        h(
          "label",
          null,
          "业务日 ",
          h("input", {
            type: "date",
            required: true,
            value: day,
            onChange: (e) => setDay(e.target.value),
          }),
        ),
        h(
          "label",
          null,
          "修订号 ",
          h("input", {
            type: "number",
            min: 1,
            max: 99999,
            required: true,
            value: revision,
            onChange: (e) => setRevision(Number(e.target.value)),
          }),
        ),
        ...labels.map((title, i) =>
          h(
            "div",
            { key: i },
            h(MaterialPicker, {
              projectId: project_id,
              purpose: i === inputCount ? "template" : "input",
              label: "上传 " + title,
              value: files[i],
              multiple: false,
              accept: ".xlsx",
              onBusyChange: (value) =>
                setUploads((old) => ({ ...old, [i]: value })),
              onChange: (next) =>
                setFiles((old) => old.map((v, n) => (i === n ? next : v))),
            }),
          ),
        ),
        report.template &&
          files[inputCount][0] &&
          files[inputCount][0].sha256 !== report.template
          ? h("p", { role: "alert" }, "模板与已确认版本不同。")
          : null,
        h("button", { type: "submit", disabled: !ready }, "生成报表"),
      ),
    ),
    status && h("p", { role: "status" }, status),
    running?.planning &&
      h(PlanningProgress, {
        request,
        projectId: project_id,
        ownerId: running.owner_id,
        onAdmitted: () => setRefresh((v) => v + 1),
      }),
    error && h("p", { role: "alert" }, error),
    h("h3", null, "已核验的成品"),
    h("button", { onClick: () => setRefresh((i) => i + 1) }, "刷新"),
    history.length === 0 && h("p", null, "尚无可下载的报表"),
    h(
      "ul",
      null,
      ...history.map((entry) => {
        const { id, data, origin, batch, version, latest } = entry;
        return h(
          "li",
          { key: id },
          h(
            "p",
            null,
            data.day +
              " · 第 " +
              batch.revision +
              " 版 · " +
              data.row_count +
              " 组 · " +
              data.sha256.slice(0, 12),
          ),
          batch.revision < latest
            ? h(
                "p",
                { role: "status" },
                "已由第 " + latest + " 版替代。若已下载此旧版，请重新取件。",
              )
            : h(
                "button",
                {
                  onClick: () => correct(entry),
                  disabled:
                    busy ||
                    !!running ||
                    Object.values(uploads).some(Boolean) ||
                    !!(version.plan_digest !== report.plan_digest),
                },
                "更正本日数据",
              ),
          h(MaterialDownload, {
            material: data.output,
            onReceived: () => setReceived((old) => ({ ...old, [id]: true })),
          }),
          received[id] &&
            h("span", { role: "status" }, "浏览器已收齐并核验文件。"),
          h(
            "details",
            null,
            h("summary", null, "查看计算依据"),
            h("p", null, "执行编号 " + origin.root_id),
            h("p", null, "批次 " + origin.owner_id),
            h(
              "p",
              null,
              "适用规范 " +
                version.selection.standard_ref +
                " · 规则摘要 " +
                data.plan_digest,
            ),
            ...batch.materials.map((file, i) =>
              h(
                "div",
                { key: i },
                h("p", null, "来源文件 " + file.name + " · " + file.sha256),
                h(MaterialDownload, { material: file }),
              ),
            ),
            ...data.samples.map((sample) =>
              h(
                "p",
                { key: sample.row },
                "第 " +
                  sample.row +
                  " 行 · " +
                  sample.values.join(" / ") +
                  " · 来源 " +
                  sample.cells.map((c) => c.join(", ")).join(" / "),
              ),
            ),
            data.partial && h("p", null, "这里只显示部分分组或单元格。"),
          ),
          h(Feedback, { project_id, epoch, request, workbook: entry }),
        );
      }),
    ),
  );
}

export function Reports() {
  const { epoch, project, request } = useDomain();
  const [title, setTitle] = useState("");
  const [error, setError] = useState("");
  const [busy, setBusy] = useState(false);
  const [command, setCommand] = useState("");
  const [selected, setSelected] = useState(null);
  useEffect(() => {
    if (!project.id || !current.history.length) return;
    let active = true;
    request(
      "query.project_configuration",
      { project_id: project.id, domain_epoch: epoch, view: "selection" },
      { fresh: true },
    )
      .then(({ configuration }) => {
        const data = configuration?.data;
        const found = data
          ? versions.find(
              (v) =>
                v.selection.standard_ref === data.standard_ref &&
                v.selection.workflow_ref === data.workflow_ref,
            )
          : current;
        if (!found)
          throw new Error("找不到项目所选的规范及制表流程。请先检查项目配置。");
        if (active) setSelected({ id: project.id, epoch, report: found });
      })
      .catch((e) => {
        if (active) setSelected({ id: project.id, epoch, error: e.message });
      });
    return () => {
      active = false;
    };
  }, [project.id, epoch, request]);
  if (!project.id)
    return h(
      "form",
      {
        onSubmit: async (event) => {
          event.preventDefault();
          if (!title.trim() || busy) return;
          const command_id = command || crypto.randomUUID();
          setCommand(command_id);
          setBusy(true);
          setError("");
          try {
            const created = await request("domain.project.create", {
              epoch,
              command_id,
              title: title.trim(),
            });
            project.select(created.id);
          } catch (e) {
            setError(e.message);
          } finally {
            setBusy(false);
          }
        },
      },
      h("h2", null, current.name),
      h("p", null, "请选择已有项目，或新建报表项目。"),
      h(
        "label",
        null,
        "项目名称 ",
        h("input", {
          value: title,
          disabled: busy,
          required: true,
          onChange: (e) => {
            setTitle(e.target.value);
            setCommand("");
          },
        }),
      ),
      h("button", { disabled: busy || !title.trim() }, "新建报表项目"),
      error && h("p", { role: "alert" }, error),
    );
  if (current.history.length) {
    if (selected?.id !== project.id || selected?.epoch !== epoch)
      return h("p", { role: "status" }, "正在读取项目所选规范…");
    if (selected.error) return h("p", { role: "alert" }, selected.error);
  }
  return h(screen, {
    key: project.id + "-" + epoch,
    epoch,
    project_id: project.id,
    request,
    report: selected?.report ?? current,
  });
}
