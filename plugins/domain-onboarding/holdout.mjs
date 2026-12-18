import {
  createElement as h,
  localDateInputValue,
  useState,
} from "/assets/devdesk-ui.mjs";
import { MaterialPicker, MaterialDownload } from "/assets/devdesk-kit.mjs";

export function Holdout({
  projectId,
  epoch,
  root,
  request,
  release,
  onChange,
}) {
  const status = release?.holdout;
  if (!status?.required && !status?.can_opt_in) return null;
  return h(
    "section",
    {
      style: {
        border: "1px solid #8994a650",
        borderRadius: 10,
        padding: 16,
        margin: "12px 0",
      },
    },
    h("h3", null, "独立留验"),
    status.state === "waiting_requirements"
      ? h(
          "p",
          null,
          "完整需求签署后，验收人可单独上传另一业务日的输入和独立预期。",
        )
      : status.state === "required"
        ? h(Submission, {
            key: [projectId, root, status.requirements_output].join("/"),
            projectId,
            epoch,
            root,
            request,
            onChange,
            output: status.requirements_output,
            optional: status.can_opt_in === true,
          })
        : h(
            "div",
            null,
            h(
              "p",
              null,
              status.day,
              " · ",
              status.state === "passed"
                ? "实际成品与预期一致，共核对 " +
                    status.checked_cells +
                    " 个单元格"
                : status.state === "failed"
                  ? [
                      status.difference,
                      status.location,
                      "修正后请提交新的候选版本。",
                    ]
                      .filter(Boolean)
                      .join(" · ")
                  : status.archive_sha256
                    ? "正在隔离环境中安装该版本并核对成品"
                    : "已封存，等待候选版本",
            ),
            status.sample && h(MaterialDownload, { material: status.sample }),
            status.receipt &&
              h(
                "details",
                null,
                h("summary", null, "查看留验凭据"),
                h(
                  "p",
                  { style: { overflowWrap: "anywhere" } },
                  "候选版本 ",
                  status.archive_sha256,
                  h("br"),
                  "试装执行 ",
                  status.execution_id,
                  h("br"),
                  "核验摘要 ",
                  status.receipt,
                ),
              ),
            h(
              "button",
              { type: "button", onClick: () => onChange?.() },
              "刷新留验结果",
            ),
          ),
  );
}

function Submission({
  projectId,
  epoch,
  root,
  request,
  onChange,
  output,
  optional,
}) {
  const [optIn, setOptIn] = useState(false);
  const [day, setDay] = useState(localDateInputValue);
  const [files, setFiles] = useState([[], [], []]);
  const [uploading, setUploading] = useState({});
  const [submitting, setSubmitting] = useState(false);
  const [error, setError] = useState("");
  const [command] = useState(() => crypto.randomUUID());
  const ready =
    day &&
    (!optional || optIn) &&
    !submitting &&
    files.every((a) => a.length === 1) &&
    !Object.values(uploading).some(Boolean);
  async function submit(event) {
    event.preventDefault();
    if (!ready) return;
    setError("");
    setSubmitting(true);
    try {
      await request("workflow.release.holdout", {
        project_id: projectId,
        domain_epoch: epoch,
        root,
        command_id: command,
        requirements_output: output,
        ...(optional ? { opt_in: optIn } : {}),
        day,
        materials: [files[0][0], files[1][0]],
        expected: files[2][0],
      });
      await onChange?.();
    } catch (e) {
      setError(e.message || "未能封存本组文件，请重试。");
    } finally {
      setSubmitting(false);
    }
  }
  return h(
    "form",
    { onSubmit: submit },
    h(
      "p",
      null,
      "请按公开试算的顺序选择另一业务日的两份输入和独立制作的预期成品。如有模板，将沿用已签版本。留验文件不进入研发对话，封存后本次需求不可换件。",
    ),
    h(
      "label",
      null,
      "留验业务日 ",
      h("input", {
        type: "date",
        required: true,
        disabled: submitting,
        value: day,
        onChange: (e) => setDay(e.target.value),
      }),
    ),
    h(
      "div",
      {
        className: "intake-files-grid",
        style: { margin: "12px 0" },
      },
      ...["第一份留验输入", "第二份留验输入", "独立预期成品"].map((label, i) =>
        h(MaterialPicker, {
          key: i,
          projectId,
          label,
          accept: ".xlsx",
          multiple: false,
          purpose: i === 2 ? "holdout:expected" : "holdout:input",
          value: files[i],
          disabled: submitting,
          onBusyChange: (value) =>
            setUploading((prev) => ({ ...prev, [i]: value })),
          onChange: (value) =>
            setFiles((prev) =>
              prev.map((group, index) => (index === i ? value : group)),
            ),
        }),
      ),
    ),
    optional &&
      h(
        "label",
        { className: "intake-checkbox", style: { marginBottom: 10 } },
        h("input", {
          type: "checkbox",
          checked: optIn,
          disabled: submitting,
          onChange: (e) => setOptIn(e.target.checked),
        }),
        " 为此早期事项启用独立留验。封存后，只有留验通过才能签署业务验收。",
      ),
    error && h("p", { role: "alert" }, error),
    h(
      "button",
      { type: "submit", disabled: !ready },
      submitting ? "正在封存…" : "封存留验组",
    ),
  );
}
