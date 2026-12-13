// Only the declared iframe bridge can launch a project goal. The compiler
// emits this fixed template, never interpolating model text into JavaScript.
export function goalPage(files, id, title) {
  const contribution = id + ".goal";
  const entry = "ui/web/goal.mjs";
  const contributions = "ui/contributions.json";
  files.set(contributions, [
    {
      id: contribution,
      title,
      context: "project",
      kind: "collection",
      projection: true,
      query: "query.workspace",
      fields: [],
    },
  ]);
  files.set(
    entry,
    `import { createElement as h, useState, useDomain } from "/assets/devdesk-ui.mjs";
export function Goal() {
  const { epoch, project, request } = useDomain();
  const [goal, setGoal] = useState("");
  const [pending, setPending] = useState(false);
  const [status, setStatus] = useState("");
  const [command, setCommand] = useState(null);
  async function start(event) {
    event.preventDefault();
    if (!project.id || pending || !goal.trim()) return;
    setPending(true);
    const command_id = command ?? crypto.randomUUID();
    setCommand(command_id);
    try {
      const project_id = project.id;
      const state = await request("query.workspace", {project_id, domain_epoch:epoch}, {fresh:true});
      const result = await request("domain.workflow.start", {project_id, epoch, command_id,
        user_request:goal.trim(), expected_revision:state.active_project.revision});
      setStatus("已交给调度员规划，工作编号 "+result.execution_id);
      setCommand(null);
      setGoal("");
    } catch (error) { setStatus(error.message); }
    finally { setPending(false); }
  }
  if (!project.id) return h("p",null,"请先选择项目，再提交业务目标。");
  return h("form",{onSubmit:start},
    h("h2",null,"提交业务目标"),
    h("p",null,"说明预期成果和需要谁确认。调度员将根据项目已授权的岗位生成计划。"),
    h("label",null,"目标与验收条件",h("textarea",{value:goal, rows:5, required:true,
      disabled:pending, onChange:e=>{ setGoal(e.target.value); setCommand(null); }})),
    h("button",{disabled:pending||!goal.trim()},pending?"正在提交…":"生成计划"),
    h("p",{role:"status"},status));
}
`,
  );
  return {
    contributions,
    targets: [
      {
        renderer: "web.react",
        sdk: 1,
        isolation: "iframe",
        bindings: [{ contribution, entry, export: "Goal", home: true }],
      },
    ],
  };
}
