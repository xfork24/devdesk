import { useEffect, useState, useSyncExternalStore } from "react";
import { displayText } from "../sdk/display-text";
import {
  getConfigurationQueryEpoch,
  subscribeConfigurationQueries,
} from "../sdk/configuration-client";
import { ActionButton } from "../sdk/ActionFeedback";
import { compareConfigurationRecords } from "./configuration-state";
import type { Request } from "../sdk/rpc-types";
import { useReadRequest } from "../sdk/use-read-request";
import { configurationHref } from "./configuration-links";
import { ConfigurationLink } from "./ConfigurationLink";

type Usage = {
  reference: string;
  name: string;
  type: string;
  version: number;
  scope: string;
  path: string;
  kind:
    | "reference"
    | "orchestrator_role"
    | "stage_role"
    | "step_role"
    | "step_skill"
    | "step_workflow"
    | "step_permission"
    | "step_access_tool"
    | "workflow_input"
    | "workflow_output"
    | "step_input"
    | "step_argument"
    | "step_collection"
    | "step_output"
    | "step_spec"
    | "step_tool"
    | "workflow_agent";
  stage?: { key: string; name: string };
  step?: { key: string; name: string };
  port?: string;
  data?: Record<string, unknown>;
};
type Props = {
  request: Request;
  projectId?: string;
  id?: string;
  kind: string;
};

function usageTypeLabel(type: string) {
  return (
    {
      delivery_type: "Delivery",
      workflow: "Workflow",
      capability: "Capability",
      agent: "Agent",
      role: "Role",
      standard: "Standard",
      permission_profile: "Permission",
      permission_binding: "权限绑定",
      project_configuration: "项目设置",
      work_configuration: "工作配置",
      integration_project_configuration: "项目接入绑定",
      integration_binding: "接入绑定",
      tool: "Tool",
      skill_package: "Skill 包",
      integration: "接入源",
    }[type] || type
  );
}

function usageHeading(kind: string) {
  return (
    {
      spec: "Delivery / Capability / Workflow 引用",
      delivery_type: "Workflow 引用位置",
      tool: "Capability / Workflow / 权限与绑定引用",
      skill: "Capability / Workflow 引用",
      role: "Agent / Capability / Workflow / 项目引用",
      capability: "Agent 引用",
      agent: "Agent / 项目配置引用",
      model: "Capability 引用",
      harness: "Capability / 权限与接入绑定引用",
      sandbox: "项目 / 权限与接入绑定引用",
      permission_profile: "权限绑定 / Workflow / 项目引用",
      workflow: "Workflow / Standard / 项目引用",
      standard: "Standard / 项目引用",
      integration: "Tool / 接入绑定引用",
      integration_binding: "项目接入配置引用",
    }[kind] || "被引用位置"
  );
}

function usageDescription(location: Usage) {
  const kindLabel =
    location.kind === "step_permission"
      ? location.port === "sandbox"
        ? "步骤 Sandbox Profile"
        : "步骤 Harness Profile"
      : {
          orchestrator_role: "编排角色",
          stage_role: "阶段默认 Role",
          step_role: "执行 Role",
          step_skill: "步骤 Skill",
          step_workflow: "调用子流程",
          step_access_tool: "允许使用的工具",
          workflow_input: "流程输入",
          workflow_output: "流程输出",
          step_input: "输入",
          step_output: "输出",
          step_argument: "工具参数",
          step_collection: "遍历来源",
          step_spec: "适用规范",
          step_tool: "执行工具",
          workflow_agent: location.step
            ? "Agent 使用的原生工具"
            : "编排 Agent 使用的原生工具",
          reference: "引用",
        }[location.kind] || "引用";
  const showPort =
    location.port && location.kind !== "step_permission"
      ? `：${location.port}`
      : "";
  return `${location.stage ? `阶段：${location.stage.name} · ` : ""}${location.step ? `步骤：${location.step.name} · ` : ""}${kindLabel}${showPort}`;
}

function usageLink(user: Usage, projectId?: string) {
  return configurationHref({ ...user, id: user.reference }, projectId);
}

export function ConfigurationUsage(props: Props) {
  const epoch = useSyncExternalStore(
    subscribeConfigurationQueries,
    getConfigurationQueryEpoch,
  );
  if (!props.id) return null;
  return (
    <UsageDetails
      key={`${props.projectId || "global"}:${props.id}:${epoch}`}
      {...props}
      id={props.id}
    />
  );
}

function UsageDetails({
  request: parentRequest,
  projectId,
  id,
  kind,
}: Props & { id: string }) {
  const request = useReadRequest(parentRequest);
  const [result, setResult] = useState<{
    users: Usage[];
    total: number;
    index_version: string;
  }>();
  const [error, setError] = useState("");
  const [loading, setLoading] = useState(true);
  const [attempt, setAttempt] = useState(0);
  useEffect(() => {
    const controller = new AbortController();
    void request(
      "query.configuration_usage",
      { id, project_id: projectId, limit: 100 },
      { signal: controller.signal },
    )
      .then((value) => {
        if (!controller.signal.aborted) {
          setResult(value);
          setError("");
          setLoading(false);
        }
      })
      .catch((error) => {
        if (!controller.signal.aborted) {
          setError(String(error));
          setLoading(false);
        }
      });
    return () => controller.abort();
  }, [request, projectId, id, attempt]);
  const groups = new Map<string, { user: Usage; locations: Usage[] }>();
  for (const user of result?.users || []) {
    const group = groups.get(user.reference);
    if (group) group.locations.push(user);
    else groups.set(user.reference, { user, locations: [user] });
  }
  const users = [...groups.values()].sort((a, b) =>
    compareConfigurationRecords(
      { ...a.user, id: a.user.reference },
      { ...b.user, id: b.user.reference },
    ),
  );
  const label = usageHeading(kind);
  return (
    <aside
      className="configuration-usage full-width"
      aria-label="被引用情况"
      aria-busy={loading}
    >
      <h3>{label}</h3>
      {loading && !result ? <p className="muted">正在读取引用关系…</p> : null}
      {!loading && !error && !users.length ? (
        <p className="muted">当前没有配置引用此修订。</p>
      ) : null}
      {users.length ? (
        <ul>
          {users.map(({ user, locations }) => (
            <li key={user.reference}>
              <span>{displayText(user.name)}</span>
              <span className="muted">
                {" "}
                · {usageTypeLabel(user.type)} · v{user.version}
              </span>
              <ConfigurationLink
                href={usageLink(user, projectId)}
                label={user.name}
              />
              {user.type === "workflow" ? (
                <ul>
                  {[...locations]
                    .sort((a, b) => {
                      const order = (location: Usage) =>
                        location.kind === "workflow_input"
                          ? -1
                          : location.kind === "workflow_output"
                            ? Number.MAX_SAFE_INTEGER
                            : Number(
                                location.path.match(/\/steps\/(\d+)/)?.[1] || 0,
                              );
                      return (
                        order(a) - order(b) || a.path.localeCompare(b.path)
                      );
                    })
                    .map((location) => (
                      <li key={location.path}>
                        <span>{usageDescription(location)}</span>
                        <ConfigurationLink
                          href={configurationHref(
                            { ...user, id: user.reference },
                            projectId,
                            {
                              node: location.step
                                ? `step:${location.step.key}`
                                : location.stage
                                  ? `stage:${location.stage.key}`
                                  : "workflow",
                              port:
                                location.kind === "step_input"
                                  ? `input:${location.port}`
                                  : location.kind === "step_output"
                                    ? `output:${location.port}`
                                    : location.kind === "step_argument"
                                      ? `argument:${location.port}`
                                      : location.kind === "step_collection"
                                        ? "collection"
                                        : location.kind === "workflow_input" ||
                                            location.kind === "workflow_output"
                                          ? `${location.kind}:${location.port}`
                                          : undefined,
                            },
                          )}

                          label={usageDescription(location)}
                        />
                      </li>
                    ))}
                </ul>
              ) : null}
            </li>
          ))}
        </ul>
      ) : null}
      {result && result.users.length < result.total ? (
        <ActionButton
          type="button"
          disabled={loading}
          onClick={async () => {
            setLoading(true);
            setError("");
            try {
              const page = await request("query.configuration_usage", {
                id,
                project_id: projectId,
                offset: result.users.length,
                limit: 100,
                index_version: result.index_version,
              });
              setResult({ ...page, users: [...result.users, ...page.users] });
            } catch (error) {
              setError(String(error));
            } finally {
              setLoading(false);
            }
          }}
        >
          加载更多引用
        </ActionButton>
      ) : null}
      {error ? (
        <p role="alert">
          引用关系读取失败：{displayText(error)}{" "}
          <ActionButton
            type="button"
            disabled={loading}
            onClick={() => {
              setLoading(true);
              setAttempt((value) => value + 1);
            }}
          >
            重试
          </ActionButton>
        </p>
      ) : null}
    </aside>
  );
}
