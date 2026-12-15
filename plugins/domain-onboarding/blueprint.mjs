// Append revisions. Existing work and archived definitions retain their v1 schema.
export function publishBlueprint(
  files,
  defaults,
  { blueprintSchema, sections, methods, teamRule },
) {
  const types = files.get("catalog/manifest.json").types;
  function revise(type, key, from, edit) {
    const source = structuredClone(
      files.get("catalog/" + type + "/" + key + "-v" + from + ".json"),
    );
    source.revision++;
    edit(source);
    const path = type + "/" + key + "-v" + source.revision + ".json";
    types[type].push(path);
    files.set("catalog/" + path, source);
    return source.identity + ":" + source.revision;
  }
  const describe = (labels) =>
    Object.entries(labels)
      .map(([id, label]) => id + " " + label)
      .join("、");
  const guide =
    "生成 blueprint，domain 为小写英文包标识，revision 为正整数，mode 为 team 或 light。items 按" +
    describe(sections) +
    "逐项建立。id 用 D04.reviewer 这类稳定编号。title 说明业务要求，owner 指定责任人，evidence 写依据或不适用理由，acceptance 写可验证结果，method 选 " +
    describe(methods) +
    "。links 引用定义编号，refs 列出准确的 identity:revision、页面贡献名或 rpc.方法。团队包 D05 关联 D04，D08 关联 D05 和 D09，D10、D11、D12 各关联 D08。岗位须有能力及 Agent，能力列明工具和方法。现有引用必须可核对。区分通用平台缺口与领域代码，未知情况向业务方提问。";
  const refs = {};
  for (const key of ["outline", "definition"]) {
    const spec = revise("spec", "spec." + key, 1, (s) => {
      s.data.body += "\n" + guide;
    });
    refs[key] = revise("delivery_type", key, 1, (s) => {
      s.spec_refs = [spec];
      const schema = s.data.content_schema;
      schema.required.push("blueprint");
      schema.properties.blueprint = blueprintSchema;
    });
  }
  const workflow = revise("workflow", "discovery", 1, (s) => {
    for (const step of s.data.steps) {
      if (refs[step.key]) {
        step.outputs.result.delivery_ref = refs[step.key];
        step.task_instructions += "\n" + guide;
      }
      if (step.key === "review")
        step.task_instructions +=
          "\n对照原件和反例检查 blueprint 的 D01–D12、岗位绑定、授权、开发归属和验收依据。每个缺口写入 missing，指出对应定义编号。";
      if (step.key === "definition") {
        step.tags.push(
          "decision-map:blueprint:" +
            Object.keys(sections).join(",") +
            ":" +
            JSON.stringify(teamRule),
        );
        step.task_instructions +=
          "\n沿用独立复核过的 blueprint。影响规则或引用的补充答案必须先返工设计和复核。未决项不能提交签署。";
      }
    }
  });
  const entity = files.get("configurations/entity-types/model.json")[
    "domain-onboarding.application:1"
  ];
  entity.workflows[workflow] = entity.workflows[defaults.workflow_ref];
  const extend = (schema) => {
    schema.properties.definition_root = { type: "string", minLength: 1 };
    schema.required.push("definition_root");
  };
  const request = revise("delivery_type", "engineering_input", 1, (s) =>
    extend(s.data.content_schema),
  );
  const dispatch = revise("workflow", "engineering", 2, (s) => {
    s.data.inputs.request.delivery_ref = request;
    const producer = s.data.steps.find(
      (step) => step.key === "delegate_package",
    );
    producer.tags = [...(producer.tags ?? []), "decision-source:definition"];
    producer.task_instructions +=
      "\n核对正式确认编号和原始 definition，按 blueprint 的 domain 条目及其依赖组织一个领域工程 Feature。平台缺口必须另行在平台工程项目受理。request_key 沿用此次交接事项编号。只转交公开的业务说明、合成样例与验收标准，严禁转交原图、确认凭证、未授权材料和本地路径。补问沿用原委托。";
  });
  const entities = files.get("configurations/entity-types/model.json");
  const handoff = structuredClone(entities["domain-onboarding.engineering:1"]);
  extend(handoff.schema);
  handoff.workflows = { [dispatch]: { input: "request", outputs: {} } };
  entities["domain-onboarding.handoff:1"] = handoff;
  defaults.workflow_ref = workflow;
  defaults.standard_ref = revise("standard", "standard", 4, (s) => {
    s.root_workflow_refs = [workflow, dispatch, "domain-onboarding.intake:1"];
    s.default_workflow_ref = workflow;
  });
}
