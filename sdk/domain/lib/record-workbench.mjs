// Public SDK adapter for self-contained, single-entry scalar record models.
// Generated modules use only the same bridge as a hand-written domain page.
import { Failure } from "./sdk.mjs";
import { readFileSync } from "node:fs";

export function recordWorkbench(files, model) {
  const config = files.get("domain.json");
  const defaults = files.get("catalog/defaults.json");
  const flow = defaults.workflow_ref;
  const entities = files.get(config.entity_types);
  const supported = Object.entries(entities).filter(
    ([, row]) => row.workflows?.[flow],
  );
  if (supported.length !== 1 || defaults.orchestration.mode !== "rust")
    throw new Failure("登记页需要唯一的固定流程入口，复杂页面请委托领域研发");
  const [input, row] = supported[0];
  const output = row.workflows[flow].outputs.result;
  const fields = Object.entries(row.schema.properties).map(([name, field]) => {
    if (!["string", "number", "integer", "boolean"].includes(field.type))
      throw new Failure(
        "登记页只支持文本、数值及布尔字段，复杂输入请委托领域研发",
      );
    return {
      name,
      type: field.type,
      required: row.schema.required.includes(name),
    };
  });
  if (!output || !fields.length)
    throw new Failure("登记流程需要可提交的字段和结果实体");
  const label = model.workflows[model.entry.workflow].name;
  const contribution = config.id + ".records";
  const entry = "ui/web/records.mjs";
  const contributions = "ui/contributions.json";
  config.requires.rpc = [
    ...new Set([
      ...config.requires.rpc,
      "query.domain.entities",
      "query.workspace",
      "query.work_configuration",
      "query.project_configuration",
      "query.ui_bootstrap",
      "query.project_workflow_summary",
      "query.workflow_instance",
      "query.configuration_index",
      "query.configuration_records",
      "query.configuration_defaults",
      "query.workflow_management_summary",
      "query.history",
    ]),
  ];
  config.workbench = {
    label,
    home: "records",
    businesses: [{ id: "records", label, workflows: [flow] }],
    pages: ["execution", "workflows", "history", "settings"],
  };
  files.set(contributions, [
    {
      id: contribution,
      title: model.domain.name,
      context: "project",
      kind: "collection",
      projection: true,
      query: "query.workspace",
      fields: [],
    },
  ]);
  config.ui = {
    contributions,
    targets: [
      {
        renderer: "web.react",
        sdk: 1,
        isolation: "iframe",
        bindings: [{ contribution, entry, export: "Records", home: true }],
      },
    ],
  };
  const page = readFileSync(
    new URL("./record-page.mjs", import.meta.url),
    "utf8",
  );
  files.set(
    entry,
    page +
      "\nconst specification = " +
      JSON.stringify({ input, output, flow, fields, label }) +
      ";\n",
  );
}
