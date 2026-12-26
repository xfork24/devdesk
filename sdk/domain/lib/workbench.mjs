// Authoring shorthand. The installed archive uses the existing web.react
// binding and Host allow-list. Never add permissions on a page's behalf.
import { posix } from "node:path";
import { Failure } from "./sdk.mjs";
import { checkDefinition } from "./team-definition.mjs";

const index = ["query.configuration_index", "query.configuration_records"];
const pages = {
  components: ["基础组件", "settings", index],
  actors: ["角色与代理", "library", index],
  workflows: [
    "流程与规范",
    "workflow",
    [...index, "query.workflow_management_summary"],
  ],
  discussion: [
    "角色讨论",
    "discussion",
    [...index, "query.sessions", "query.session", "query.agent_revision"],
  ],
  execution: [
    "执行与交付",
    "workflow",
    ["query.project_workflow_summary", "query.workflow_instance"],
  ],
  projects: ["项目管理", "projects", []],
  improvement: ["系统改进", "actors", ["query.workflow_improvement"]],
  requests: ["需求与改进", "fulfillment", ["query.workflow_delegation"]],
  history: ["历史记录", "history", ["query.history"]],
  settings: ["项目设置", "settings", ["query.project_configuration"]],
};

export function workspacePages(spec, rpc, available) {
  const home = spec?.home ?? "overview";
  if (
    !spec ||
    typeof spec.label !== "string" ||
    !spec.label.trim() ||
    typeof home !== "string" ||
    !/^[a-z][a-z0-9_-]*$/.test(home) ||
    Object.hasOwn(pages, home) ||
    !Array.isArray(spec.pages) ||
    new Set(spec.pages).size !== spec.pages.length
  )
    throw new Failure("workbench 需要首页名称和不重复的通用页面列表");
  if (
    spec.projectSettings !== undefined &&
    (!spec.pages.includes("settings") ||
      typeof spec.projectSettings?.export !== "string" ||
      !/^[a-zA-Z_$][a-zA-Z_$0-9]*$/.test(spec.projectSettings.export))
  )
    throw new Failure(
      "workbench.projectSettings 需要 settings 页面和组件导出名",
    );
  const details = spec.detailPages ?? [];
  if (
    !Array.isArray(details) ||
    new Set(details).size !== details.length ||
    details.some((id) => id !== "execution" || !spec.pages.includes(id))
  )
    throw new Failure(
      "workbench.detailPages 只能列出 pages 已启用的 execution",
    );
  const items = spec.pages.map((id) => {
    if (typeof id !== "string" || !Object.hasOwn(pages, id))
      throw new Failure("workbench.pages 未知页面 " + id);
    const [label, icon, dependencies] = pages[id];
    const required = ["query.ui_bootstrap", ...dependencies];
    for (const method of required) {
      if (!rpc.includes(method))
        throw new Failure(id + " 页面缺少 requires.rpc 声明 " + method);
      if (!available.includes(method))
        throw new Failure(id + " 页面目标环境不支持 " + method);
    }
    return {
      id,
      label,
      icon,
      required,
      ...(details.includes(id) && { detail: true }),
    };
  });
  if (spec.businesses === undefined)
    return [
      { id: home, label: spec.label, icon: "overview", required: [] },
      ...items,
    ];
  const { businesses } = spec;
  if (
    !Array.isArray(businesses) ||
    !businesses.length ||
    businesses[0]?.id !== home
  )
    throw new Failure("workbench.businesses 第一项须保留原首页 " + home);
  const used = new Set(Object.keys(pages));
  const tabs = businesses.map((business, i) => {
    const {
      id,
      label,
      workflows,
      required = [],
      entry,
      export: name,
    } = business ?? {};
    if (
      typeof id !== "string" ||
      !/^[a-z][a-z0-9_-]*$/.test(id) ||
      used.has(id) ||
      typeof label !== "string" ||
      !label.trim()
    )
      throw new Failure("业务入口冲突或标识无效 " + id);
    used.add(id);
    if (
      i === 0
        ? entry !== undefined || name !== undefined
        : !/^ui\/web\/[\w./-]+\.m?js$/.test(entry) ||
          posix.normalize(entry) !== entry ||
          !/^[a-zA-Z_$][a-zA-Z_$0-9]*$/.test(name ?? "")
    )
      throw new Failure(id + " 业务入口模块或导出无效");
    if (
      !Array.isArray(workflows) ||
      (i && !workflows.length) ||
      workflows.some(
        (ref) =>
          typeof ref !== "string" || !/^[a-z][a-z0-9_.-]*:[1-9]\d*$/.test(ref),
      ) ||
      new Set(workflows).size !== workflows.length
    )
      throw new Failure(id + " 需要不重复的精确流程修订");
    if (
      !Array.isArray(required) ||
      required.some(
        (method) => !rpc.includes(method) || !available.includes(method),
      )
    )
      throw new Failure(id + " 业务页面缺少 RPC 授权声明或环境不支持");
    return { id, label, required, icon: "overview", workflowRefs: workflows };
  });
  return [...tabs, ...items];
}

export function assembleWorkbench(spec, manifest, files, sdk) {
  const layout =
    spec.businessLayout === false ? null : (spec.businessLayout ?? {});
  if (
    layout !== null &&
    (!layout || typeof layout !== "object" || Array.isArray(layout))
  )
    throw new Failure("workbench.businessLayout 需要对象或 false");
  if (layout && spec.businesses === undefined)
    spec = {
      ...spec,
      businesses: [
        { id: spec.home ?? "overview", label: spec.label, workflows: [] },
      ],
    };
  const items = workspacePages(
    spec,
    manifest.requires.rpc ?? [],
    sdk.catalog.rpc,
  );
  const targets =
    manifest.ui?.targets?.filter((target) => target.renderer === "web.react") ??
    [];
  const homes = targets.flatMap((target) =>
    target.bindings.filter((binding) => binding.home),
  );
  if (homes.length !== 1)
    throw new Failure("workbench 需要唯一的 web.react 首页");
  const binding = homes[0];
  const entry = binding.entry;
  if (
    !files.has(entry) ||
    !/^[a-zA-Z_$][a-zA-Z_$0-9]*$/.test(binding.export ?? "") ||
    !/^ui\/web\/[\w./-]+\.m?js$/.test(entry) ||
    posix.normalize(entry) !== entry
  )
    throw new Failure("workbench 首页模块不存在或路径无效");
  const path = posix.join(posix.dirname(entry), "devdesk-workspace.mjs");
  if (files.has(path)) throw new Failure("workbench 入口文件冲突 " + path);
  const config = {
    namespace: manifest.id,
    items,
    createLabel: spec.createLabel,
    preferredAgentId: spec.preferredAgentId,
    className: spec.className,
    catalogClassName: spec.catalogClassName,
  };
  for (const key of [
    "createLabel",
    "preferredAgentId",
    "className",
    "catalogClassName",
  ]) {
    if (
      config[key] !== undefined &&
      (typeof config[key] !== "string" || !config[key].trim())
    )
      throw new Failure("workbench." + key + " 需要非空字符串");
  }
  if (
    layout &&
    ((layout.label !== undefined &&
      (typeof layout.label !== "string" || !layout.label.trim())) ||
      (layout.export !== undefined &&
        (typeof layout.export !== "string" ||
          !/^[a-zA-Z_$][a-zA-Z_$0-9]*$/.test(layout.export))) ||
      items.some((item) => item.id === "business-overview"))
  )
    throw new Failure(
      "业务总览名称或模块导出无效，business-overview 为保留标识",
    );
  const layoutPage = layout?.export
    ? "home[" + JSON.stringify(layout.export) + "]"
    : "kit.BusinessDirectory";
  const layoutProps = layout
    ? `businessLayout: {label:${JSON.stringify(layout.label ?? "业务总览")}, receiver:"domain-onboarding", Page:${layoutPage}},`
    : "";
  const settingsProps = spec.projectSettings
    ? `projectSettings: home[${JSON.stringify(spec.projectSettings.export)}],`
    : "";
  // Optional domain-specific actions on the shared manager page. The
  // execution page and its RPCs still have to be declared by the package.
  // Do not change the generated module of a published package that never
  // provided the optional component. A star re-export can supply it too.
  const homeSource = files.get(entry).toString();
  const managerProps =
    items.some((item) => item.id === "execution") &&
    /\bWorkflowManagerPage\b|\bexport\s*\*/.test(homeSource)
      ? "workflowManagerPage: home.WorkflowManagerPage,"
      : "";
  const imports = [],
    components = [];
  if (spec.businesses) {
    const read = (name) =>
      JSON.parse(files.get("configurations/" + name)?.toString() ?? "{}");
    const types = read("manifest.json").types ?? {};
    const flows = new Set(
      (types.workflow ?? [])
        .map(read)
        .map((s) => s.identity + ":" + s.revision),
    );
    const roots = read("defaults.json").goal_entry
      ? flows
      : new Set(
          (types.standard ?? [])
            .map(read)
            .flatMap(
              (s) => s.data?.root_workflow_refs ?? s.root_workflow_refs ?? [],
            ),
        );
    const businessIndex = spec.businesses.map(
      (
        { id, label, workflows, required = [], entry: src, export: name },
        i,
      ) => {
        for (const ref of workflows)
          if (!flows.has(ref) || !roots.has(ref))
            throw new Failure(id + " 无可启动的根流程 " + ref);
        if (i) {
          if (!files.has(src)) throw new Failure(id + " 缺少业务页面 " + src);
          const relative = posix.relative(posix.dirname(path), src);
          imports.push(
            "import * as page" +
              i +
              " from " +
              JSON.stringify(
                relative.startsWith(".") ? relative : "./" + relative,
              ) +
              ";",
          );
          components.push(
            "[" +
              JSON.stringify(id) +
              "]:page" +
              i +
              "[" +
              JSON.stringify(name) +
              "]",
          );
        }
        return {
          id,
          label,
          workflows,
          required,
          entry: src ?? entry,
          export: name ?? binding.export,
        };
      },
    );
    const indexPath = "ui/web/devdesk-businesses.json";
    if (files.has(indexPath))
      throw new Failure("业务索引文件冲突 " + indexPath);
    files.set(indexPath, Buffer.from(JSON.stringify(businessIndex)));
  }
  if (spec.upgrade !== undefined) {
    const { digest, business } = spec.upgrade ?? {};
    const name = "ui/web/devdesk-upgrade.json";
    if (
      files.has(name) ||
      !/^[0-9a-f]{64}$/.test(digest) ||
      !spec.businesses?.slice(1).some((b) => b.id === business)
    )
      throw new Failure("升级声明需要精确旧包 digest 和新增 business");
    files.set(name, Buffer.from(JSON.stringify({ digest, business })));
  }
  if (spec.receiveAction !== undefined) {
    const name = "ui/web/devdesk-entry-action.json";
    if (
      files.has(name) ||
      typeof spec.receiveAction !== "string" ||
      !spec.receiveAction.trim() ||
      spec.receiveAction.length > 32
    )
      throw new Failure("跨包入口需要唯一且简短的公开动作名");
    files.set(name, Buffer.from(JSON.stringify(spec.receiveAction)));
  }
  if (spec.source !== undefined) {
    const {
      repository,
      commit,
      package_path,
      engineering,
      blueprint,
      confirmation,
    } = spec.source ?? {};
    const safe = (s) =>
      typeof s === "string" &&
      ![".", ".."].includes(s) &&
      /^[A-Za-z0-9._-]+$/.test(s);
    if (
      typeof repository !== "string" ||
      repository.split("/").length !== 2 ||
      !repository.split("/").every(safe) ||
      !safe(engineering) ||
      !/^(?:[a-f0-9]{40}|[a-f0-9]{64})$/.test(commit) ||
      typeof package_path !== "string" ||
      (package_path !== "." && !package_path.split("/").every(safe)) ||
      ((blueprint !== undefined || confirmation !== undefined) &&
        (blueprint?.domain !== manifest.id ||
          checkDefinition(blueprint).length ||
          typeof confirmation !== "string" ||
          !confirmation.trim()))
    )
      throw new Failure(
        "公开来源需要仓库、相对包路径、精确提交、原工程项目和可选的已签署定义",
      );
    const sourcePath = "ui/web/devdesk-source.json";
    if (files.has(sourcePath)) throw new Failure("公开来源文件冲突");
    files.set(
      sourcePath,
      Buffer.from(
        JSON.stringify({
          repository,
          commit,
          package_path,
          engineering,
          blueprint,
          confirmation,
        }),
      ),
    );
  }
  const module = `import { createElement as h } from "/assets/devdesk-ui.mjs";
import * as kit from "/assets/devdesk-kit.mjs";
import * as home from ${JSON.stringify("./" + posix.basename(entry))};
${imports.join("\n")}
const config = ${JSON.stringify(config)};
const businesses = {${components.join(",")}};
export function Workspace() {
  if (!kit.DomainWorkspace) return h("p", { role: "alert" }, "此领域包需要支持 DomainWorkspace 的 Web Core，请更新工作台。");
  if (!home[${JSON.stringify(binding.export)}]) return h("p", {role:"alert"}, "领域首页导出不存在");
  ${layout ? `if (typeof ${layoutPage} !== "function") return h("p", {role:"alert"}, "缺少业务总览组件，请检查领域包和 Web Core 版本。");` : ""}
  return h(kit.DomainWorkspace, { ...config, businesses, ${layoutProps}${settingsProps}${managerProps} sealMaterials: home.sealMaterials }, h(home[${JSON.stringify(binding.export)}], config.items[0].workflowRefs ? {businessId:config.items[0].id, workflowRefs:config.items[0].workflowRefs} : {}));
}
`;
  files.set(path, Buffer.from(module));
  binding.entry = path;
  binding.export = "Workspace";
}
