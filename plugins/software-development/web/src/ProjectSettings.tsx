import {
  type Row,
  Request,
  displayText,
  useReadRequest,
  ignoreCancelledRefresh,
  ActionButton,
  ActionForm,
  ActionSelect,
  useActionFeedback,
  DomainProjectActions,
} from "@devdesk/web-sdk";
import {
  decodeConfigurationIndex,
  loadCatalogWithStandardHistory,
  useDraft,
  RevisionSelect,
  ProjectImprovement,
  ConfigurationLink,
  configurationHref,
} from "@devdesk/web-kit";

import { SchedulingOptions } from "./FeatureStart";
import { ProjectIntegrationBindings } from "./ProjectIntegrationBindings";
import { ProjectTestPreflight } from "./ProjectTestPreflight";
import { RepositorySettings } from "./RepositorySettings";
import { useCallback, useEffect, useRef, useState } from "react";

const isHarnessProfile = (row: Row) =>
  row.type === "permission_profile" && row.data?.target_kind === "harness";
const isSandboxProfile = (row: Row) =>
  row.type === "permission_profile" && row.data?.target_kind === "sandbox";
const isSandbox = (row: Row) => row.type === "sandbox";
const DEFAULT_MANAGER_TURN_TIMEOUT_MINUTES = 30;
const roleIdentity = (reference: string) => reference.replace(/:[1-9]\d*$/, "");
const agentForRole = (role: string) => (row: Row) =>
  row.type === "agent" &&
  typeof row.role_ref === "string" &&
  roleIdentity(row.role_ref) === roleIdentity(role);
export function ProjectSettings({
  epoch,
  request: parentRequest,
  project,
  onOpen,
  register,
  refresh,
  bootstrap,
  directoryRevision = 0,
}: {
  epoch: number;
  request: Request;
  project?: Row;
  onOpen: (id: string) => Promise<unknown>;
  /** Register a GitHub project: `repository`, `mainline` and an optional `title`. */
  register: (payload: {
    repository: string;
    mainline: string;
    title?: string;
  }) => Promise<Row>;
  refresh: () => Promise<unknown>;
  bootstrap?: Row;
  directoryRevision?: number;
}) {
  const request = useReadRequest(parentRequest);
  const {
    error,
    setError,
    message,
    setMessage,
    capture: captureFeedback,
    beginFeedback,
    endFeedback,
  } = useActionFeedback();

  const [projects, setProjects] = useState<Row[]>([]),
    [records, setRecords] = useState<Row[]>([]),
    [configuration, setConfiguration] = useState<Row>(),
    [defaults, setDefaults] = useState<Row>(),
    [testDiscovery, setTestDiscovery] = useState<Row>(),
    [requirements, setRequirements] = useState<Row>(),
    [busy, setBusy] = useState(false);
  const [orchestration, setOrchestration] = useState<Row>({
    mode: "agent_auto",
  });
  const orchestrationEdited = useRef(false);
  const orchestrationSource = useRef<string | undefined>(undefined);
  const [preview, setPreview] = useState<Row>();
  const [waiverConsent, setWaiverConsent] = useState("");
  const [previewError, setPreviewError] = useState("");
  const [selectionReady, setSelectionReady] = useState(false);
  const [baseline, setBaseline] = useState<Row>();
  const health = bootstrap;
  const [overrideKind, setOverrideKind] = useState("");
  const [overrideSource, setOverrideSource] = useState("");
  const [overrideReplacement, setOverrideReplacement] = useState("");
  const [repository, setRepository] = useState(""),
    [mainline, setMainline] = useState("main"),
    [title, setTitle] = useState("");
  const [draft, setDraft] = useDraft(
    `devdesk:standard-project-v2:${project?.id || "global"}`,
    () => ({
      harness_permission_ref: "",
      sandbox_ref: "",
      sandbox_permission_ref: "",
      workflow_ref: "",
      standard_ref: "",
      standard_overrides: [] as {
        source_ref: string;
        replacement_ref: string;
      }[],
      role_agent_bindings: {} as Record<string, string>,
      source_configuration_id: "",
      manager_turn_timeout_minutes: String(
        DEFAULT_MANAGER_TURN_TIMEOUT_MINUTES,
      ),
      test_configuration: "",
    }),
  );
  const loadGeneration = useRef(0);
  const previewScope = useRef("");
  const load = useCallback(async () => {
    const ticket = ++loadGeneration.current;
    const [workspace, records, configuration, preset, detectedTests] =
      await Promise.all([
        request("query.project_directory", { limit: 100, project_offset: 0 }),
        loadCatalogWithStandardHistory(request, project?.id),
        project?.id
          ? request("query.project_configuration", {
              project_id: project?.id,
              view: "selection",
            })
          : Promise.resolve({}),
        request("query.configuration_defaults", {
          project_id: project?.id,
          view: "selection",
        }).catch(() => undefined),
        project?.id
          ? request("query.project_test_configuration", {
              project_id: project.id,
            })
          : Promise.resolve(undefined),
      ]);
    if (ticket !== loadGeneration.current) return;
    const saved = configuration.standard;
    if (ticket !== loadGeneration.current) return;
    setProjects(workspace.projects || []);
    const source = configuration.configuration?.id || "";
    if (orchestrationSource.current !== source) {
      orchestrationSource.current = source;
      orchestrationEdited.current = false;
    }
    if (!orchestrationEdited.current)
      setOrchestration(
        configuration.configuration?.data.orchestration ||
          preset?.orchestration || { mode: "agent_auto" },
      );
    const harnessProfile =
      configuration.configuration?.data.harness_permission_ref ||
      preset?.harness_permission_ref ||
      "";
    const ids = new Set(records.map((row: Row) => row.id));
    const availableRecords = [
      ...records,
      ...(configuration.pinned_records ?? [])
        .filter((row: Row) => !ids.has(row.id))
        .map((row: Row) => ({
          ...decodeConfigurationIndex(row),
          pinnedOnly: true,
        })),
    ];
    setRecords(availableRecords);
    setConfiguration(
      configuration.configuration
        ? {
            ...configuration.configuration,
            uses_archived_templates: configuration.uses_archived_templates,
          }
        : undefined,
    );
    setDefaults(preset);
    setTestDiscovery(detectedTests);
    const data = configuration.configuration?.data || preset;
    const selection = {
      sandbox_ref: data?.sandbox_ref || "",
      sandbox_permission_ref: data?.sandbox_permission_ref || "",
      harness_permission_ref: harnessProfile,
      workflow_ref: data?.workflow_ref || "",
      standard_ref:
        saved?.provenance?.base_standard_ref || data?.standard_ref || "",
      standard_overrides: saved?.provenance?.overrides || [],
      role_agent_bindings: data?.role_agent_bindings || {},
      source_configuration_id: configuration.configuration?.id || "",
      manager_turn_timeout_minutes: String(
        configuration.configuration?.data.manager_turn_timeout_minutes ??
          preset?.manager_turn_timeout_minutes ??
          DEFAULT_MANAGER_TURN_TIMEOUT_MINUTES,
      ),
      test_configuration: configuration.configuration?.data.test_configuration
        ? JSON.stringify(
            configuration.configuration.data.test_configuration,
            null,
            2,
          )
        : detectedTests?.configuration
          ? JSON.stringify(detectedTests.configuration, null, 2)
          : "",
    };
    const standards = new Set(
      availableRecords
        .filter((row) => row.type === "standard")
        .map((row) => row.id),
    );
    if (selection.standard_ref && !standards.has(selection.standard_ref)) {
      selection.standard_ref = "";
      selection.workflow_ref = "";
      selection.standard_overrides = [];
    }
    setDraft((current) => {
      if (current.source_configuration_id !== selection.source_configuration_id)
        return selection;
      if (current.standard_ref && !standards.has(current.standard_ref))
        return {
          ...current,
          standard_ref: selection.standard_ref,
          workflow_ref: selection.workflow_ref,
          standard_overrides: selection.standard_overrides,
          role_agent_bindings: selection.role_agent_bindings,
          harness_permission_ref:
            current.harness_permission_ref || harnessProfile,
          source_configuration_id: selection.source_configuration_id,
          test_configuration: current.test_configuration?.trim()
            ? current.test_configuration
            : selection.test_configuration,
          manager_turn_timeout_minutes:
            current.manager_turn_timeout_minutes ??
            selection.manager_turn_timeout_minutes,
        };
      return current.workflow_ref
        ? {
            ...current,
            test_configuration: current.test_configuration?.trim()
              ? current.test_configuration
              : selection.test_configuration,
            harness_permission_ref:
              current.harness_permission_ref || harnessProfile,
            manager_turn_timeout_minutes:
              current.manager_turn_timeout_minutes ??
              selection.manager_turn_timeout_minutes,
          }
        : selection;
    });
    setSelectionReady(true);
  }, [request, project?.id, setDraft]);
  useEffect(() => {
    let active = true;
    void load().catch((e) => {
      if (active) setError(String(e));
    });
    return () => {
      active = false;
      loadGeneration.current += 1;
    };
  }, [load, project?.revision, directoryRevision, setError]);
  useEffect(() => {
    let active = true;
    const scope = JSON.stringify([
      project?.id,
      draft.standard_ref,
      draft.standard_overrides,
      draft.harness_permission_ref,
    ]);
    if (previewScope.current !== scope) {
      previewScope.current = scope;
      setRequirements(undefined);
      setPreview(undefined);
      setBaseline(undefined);
    }
    setPreviewError("");
    if (!selectionReady || !project?.id || !draft.standard_ref) return;
    void request("query.project_standard_preview", {
      project_id: project.id,
      standard_ref: draft.standard_ref,
      standard_overrides: draft.standard_overrides,
      harness_permission_ref: draft.harness_permission_ref || undefined,
      view: "summary",
    })
      .then((result) => {
        if (active) {
          setBaseline(result.baseline);
          setPreview(result);
          setRequirements(result.requirements);
        }
      })
      .catch((e) => {
        if (active) setPreviewError(String(e));
      });
    return () => {
      active = false;
    };
  }, [
    request,
    selectionReady,
    project?.id,
    draft.standard_ref,
    draft.standard_overrides,
    draft.harness_permission_ref,
  ]);
  const orchestrationRoles = new Map<
    string,
    { name: string; workflows: string[] }
  >();
  for (const workflow of requirements?.orchestration ?? []) {
    const role = orchestrationRoles.get(workflow.role_id);
    if (role) role.workflows.push(workflow.workflow_name);
    else
      orchestrationRoles.set(workflow.role_id, {
        name: workflow.role_name,
        workflows: [workflow.workflow_name],
      });
  }
  function bindAgent(role: string, agent: string) {
    captureFeedback();
    setDraft((current) => {
      const bindings = { ...current.role_agent_bindings };
      if (agent) bindings[role] = agent;
      else delete bindings[role];
      return { ...current, role_agent_bindings: bindings };
    });
  }
  const standards = records.filter(
    (r) =>
      r.type === "standard" &&
      !r.archived &&
      Array.isArray(r.root_workflow_refs),
  );
  const savedStandardRef = configuration?.data.standard_ref;
  const savedStandard = records.find(
    (record) => record.id === savedStandardRef,
  );
  const savedStandardLabel = savedStandard
    ? `${savedStandard.name} v${savedStandard.version}`
    : savedStandardRef;
  async function save() {
    captureFeedback();

    if (!project) return;
    loadGeneration.current += 1;
    beginFeedback();
    setBusy(true);
    setError("");
    try {
      const tests = draft.test_configuration?.trim()
        ? JSON.parse(draft.test_configuration)
        : null;
      if (tests?.waiver) {
        if (!tests.waiver.reason?.trim() || waiverConsent !== waiverKey)
          throw new Error("请为本项目明确签署探索回归豁免及理由。");
        delete tests.waiver.authorization;
      }
      const row = await request("project.configuration.update", {
        project_id: project.id,
        command_id: crypto.randomUUID(),
        target: project.id,
        expected_revision: project.revision,
        payload: {
          orchestration,
          manager_turn_timeout_minutes: Number(
            draft.manager_turn_timeout_minutes,
          ),
          test_configuration: tests,
          harness_permission_ref: draft.harness_permission_ref,
          sandbox_ref: draft.sandbox_ref || undefined,
          sandbox_permission_ref: draft.sandbox_permission_ref || undefined,
          standard_ref: draft.standard_ref,
          standard_overrides: draft.standard_overrides,
          standard_preview_hash: preview?.preview_hash,
          role_agent_bindings: draft.role_agent_bindings,
          source_configuration_id:
            draft.source_configuration_id || configuration?.id || null,
        },
      });
      setConfiguration(row);
      setDraft((current) => ({
        ...current,
        source_configuration_id: row.id,
        standard_ref: row.data.standard_ref,
        workflow_ref: row.data.workflow_ref,
        test_configuration:
          row.data.test_configuration?.regression &&
          current.test_configuration === draft.test_configuration
            ? JSON.stringify(row.data.test_configuration, null, 2)
            : current.test_configuration,
      }));
      await refresh();
      await load().catch(ignoreCancelledRefresh);
      setMessage(
        draft.standard_overrides.length
          ? "项目配置和覆盖项已保存。"
          : "项目配置已保存。",
      );
    } catch (e) {
      setError(String(e));
    } finally {
      endFeedback();
      setBusy(false);
    }
  }
  let testSummary: Row | undefined;
  try {
    testSummary = JSON.parse(draft.test_configuration || "null");
  } catch {
    // Keep the user's draft available for correction in advanced settings.
  }
  const waiverKey = JSON.stringify([
    project?.id,
    project?.revision,
    draft.test_configuration,
  ]);
  const usingDetectedTests =
    JSON.stringify(testSummary) ===
    JSON.stringify(testDiscovery?.configuration);
  const testCommand = Array.isArray(testSummary?.regression?.command?.argv)
    ? testSummary.regression.command.argv.join(" ")
    : "";
  const testFiles = Array.isArray(testSummary?.regression?.files)
    ? testSummary.regression.files.join("、")
    : "";
  return (
    <>
      <section className="panel">
        <div className="panel-heading">
          <div>
            <h2>项目管理</h2>
            <p>
              选择基础 Standard，按需覆盖规范版本，再为流程所需角色绑定 Agent。
              有覆盖时保存为项目专属快照；流程请在“执行与交付”启动。
            </p>
          </div>
        </div>
        {defaults && !configuration && (
          <div className="notice">
            <strong>默认配置已准备好</strong>
            <p>
              可按默认 Standard、角色和 Agent 初始化草稿，保存后应用到当前项目。
            </p>
            {project && (
              <ActionButton
                disabled={busy}
                onClick={() => {
                  captureFeedback();
                  setOverrideKind("");
                  setOverrideSource("");
                  setOverrideReplacement("");
                  orchestrationEdited.current = true;
                  setOrchestration(
                    defaults.orchestration || { mode: "agent_auto" },
                  );
                  return setDraft({
                    sandbox_ref: defaults.sandbox_ref || "",
                    sandbox_permission_ref:
                      defaults.sandbox_permission_ref || "",
                    harness_permission_ref:
                      defaults.harness_permission_ref || "",
                    workflow_ref: defaults.workflow_ref,
                    standard_ref: defaults.standard_ref,
                    standard_overrides: [],
                    role_agent_bindings: defaults.role_agent_bindings,
                    source_configuration_id: "",
                    manager_turn_timeout_minutes: String(
                      defaults.manager_turn_timeout_minutes ??
                        DEFAULT_MANAGER_TURN_TIMEOUT_MINUTES,
                    ),
                    test_configuration: draft.test_configuration || "",
                  });
                }}
              >
                采用默认配置
              </ActionButton>
            )}
          </div>
        )}
        {project && (
          <p className="sd-project-status">
            仓库：{displayText(health?.repository_ready ? "已接入" : "待接入")}{" "}
            · 项目配置：
            {displayText(
              health?.configuration_ready ? "已保存且有效" : "待保存或调整",
            )}{" "}
            · 运行环境：首次执行时核验安装与凭据
          </p>
        )}
        {health?.configuration_status?.issues?.map((issue: string) => (
          <p key={issue} className="muted">
            {displayText(issue)}
          </p>
        ))}
        <div className="configuration-list sd-project-list">
          {projects.map((row) => (
            <ActionButton
              key={row.id}
              className={row.id === project?.id ? "selected" : ""}
              disabled={busy}
              onClick={() => {
                captureFeedback();

                beginFeedback();
                setBusy(true);
                void onOpen(row.id)
                  .catch((e) => setError(String(e)))
                  .finally(() => {
                    endFeedback();
                    setBusy(false);
                  });
              }}
            >
              <strong>{displayText(row.title)}</strong>
              <span>
                {displayText(
                  row.workspace_definition?.repository || "待配置仓库",
                )}
              </span>
            </ActionButton>
          ))}
        </div>
        <details>
          <summary>集成新项目</summary>
          <ActionForm
            onSubmit={async (e) => {
              captureFeedback();

              e.preventDefault();
              beginFeedback();
              setBusy(true);
              setError("");
              try {
                const row = await register({ repository, mainline, title });
                await onOpen(row.id);
                setRepository("");
                setTitle("");
                setMessage("项目已登记，请完成下面的 Workflow 与角色配置。");
              } catch (e) {
                setError(String(e));
              } finally {
                endFeedback();
                setBusy(false);
              }
            }}
          >
            <div className="form-grid">
              <label>
                GitHub 仓库
                <input
                  required
                  value={repository}
                  onChange={(e) => {
                    captureFeedback();
                    return setRepository(e.target.value);
                  }}
                  placeholder="owner/repo"
                />
              </label>
              <label>
                主分支
                <input
                  required
                  value={mainline}
                  onChange={(e) => {
                    captureFeedback();
                    return setMainline(e.target.value);
                  }}
                />
              </label>
              <label>
                项目名称
                <input
                  value={title}
                  onChange={(e) => {
                    captureFeedback();
                    return setTitle(e.target.value);
                  }}
                />
              </label>
            </div>
            <ActionButton className="primary" disabled={busy}>
              登记项目并配置
            </ActionButton>
          </ActionForm>
        </details>
      </section>
      {project && (
        <section className="panel" aria-label="项目配置">
          <div className="panel-heading">
            <div>
              <h2>{displayText(project.title)} · 配置</h2>
              {configuration?.uses_archived_templates && (
                <p className="muted">
                  来自重置前定义：当前项目继续使用已保存的精确版本。重新选择并保存后采用新的定义。
                </p>
              )}
              <p>
                {configuration?.data.workflow_ref ? (
                  <>
                    已保存 v{displayText(configuration.version)} ·{" "}
                    {displayText(
                      savedStandardLabel || configuration.data.workflow_ref,
                    )}{" "}
                    <ConfigurationLink
                      href={configurationHref(
                        savedStandardRef
                          ? savedStandard || {
                              id: savedStandardRef,
                              type: "standard",
                            }
                          : {
                              id: configuration.data.workflow_ref,
                              type: "workflow",
                            },
                        project.id,
                      )}
                      label={`查看 ${savedStandardLabel || configuration.data.workflow_ref}`}
                    />
                  </>
                ) : (
                  "待配置：选择 Standard 并完成角色的 Agent 绑定"
                )}
              </p>
            </div>
          </div>
          <ActionForm
            className="sd-project-configuration-form"
            onSubmit={(e) => {
              captureFeedback();

              e.preventDefault();
              void save();
            }}
          >
            <RevisionSelect
              label="基础 Standard"
              records={standards}
              value={draft.standard_ref}
              required
              onChange={(standard_ref) => {
                captureFeedback();
                setOverrideKind("");
                setOverrideSource("");
                setOverrideReplacement("");
                setDraft({ ...draft, standard_ref, standard_overrides: [] });
              }}
            />
            <details>
              <summary>
                项目覆盖（{draft.standard_overrides.length} 项）
              </summary>
              <p>
                替换某个 Spec、Delivery 或 Workflow 的确切版本；该修订在此
                Standard 中的所有引用同步生效。
              </p>
              <div className="sd-project-configuration-row">
                <label>
                  规范类型
                  <ActionSelect
                    aria-label="规范类型"
                    value={overrideKind}
                    onChange={(e) => {
                      setOverrideKind(e.target.value);
                      setOverrideSource("");
                      setOverrideReplacement("");
                    }}
                  >
                    <option value="">请选择</option>
                    <option value="workflow">Workflow</option>
                    <option value="spec">Spec</option>
                    <option value="delivery_type">Delivery</option>
                  </ActionSelect>
                </label>
                <label>
                  <span className="configuration-field-title">
                    要覆盖的规范项
                    {overrideSource && overrideKind ? (
                      <ConfigurationLink
                        href={configurationHref(
                          { id: overrideSource, type: overrideKind },
                          project.id,
                        )}
                        label={`查看 ${overrideSource}`}
                      />
                    ) : null}
                  </span>
                  <ActionSelect
                    aria-label="要覆盖的规范项"
                    value={overrideSource}
                    disabled={!overrideKind}
                    onChange={(e) => {
                      setOverrideSource(e.target.value);
                      setOverrideReplacement("");
                    }}
                  >
                    <option value="">请选择</option>
                    {(baseline?.nodes || [])
                      .filter((node: Row) => node.kind === overrideKind)
                      .map((node: Row) => (
                        <option key={node.reference} value={node.reference}>
                          {displayText(node.name)} ·{" "}
                          {displayText(node.reference)}
                        </option>
                      ))}
                  </ActionSelect>
                </label>
                <RevisionSelect
                  label="替换为"
                  records={records.filter(
                    (r) => r.type === overrideKind && !r.pinnedOnly,
                  )}
                  accepts={(row) => row.id !== overrideSource}
                  value={overrideReplacement}
                  onChange={setOverrideReplacement}
                />
              </div>
              <ActionButton
                type="button"
                disabled={!overrideSource || !overrideReplacement}
                onClick={() => {
                  captureFeedback();
                  setDraft({
                    ...draft,
                    standard_overrides: [
                      ...draft.standard_overrides.filter(
                        (o) => o.source_ref !== overrideSource,
                      ),
                      {
                        source_ref: overrideSource,
                        replacement_ref: overrideReplacement,
                      },
                    ],
                  });
                  setOverrideSource("");
                  setOverrideReplacement("");
                }}
              >
                添加覆盖
              </ActionButton>
              {draft.standard_overrides.map((item) => {
                const sourceNode = (baseline?.nodes || []).find(
                  (node: Row) => node.reference === item.source_ref,
                );
                const replacementRecord = records.find(
                  (r) => r.id === item.replacement_ref,
                );
                const refType = sourceNode?.kind || replacementRecord?.type;
                return (
                  <div key={item.source_ref} className="setting-row">
                    <span>
                      {displayText(item.source_ref)}
                      {refType ? (
                        <>
                          {" "}
                          <ConfigurationLink
                            href={configurationHref(
                              { id: item.source_ref, type: refType },
                              project.id,
                            )}
                            label={`查看 ${item.source_ref}`}
                          />
                        </>
                      ) : null}{" "}
                      → {displayText(item.replacement_ref)}
                      {refType ? (
                        <>
                          {" "}
                          <ConfigurationLink
                            href={configurationHref(
                              replacementRecord || {
                                id: item.replacement_ref,
                                type: refType,
                              },
                              project.id,
                            )}
                            label={`查看 ${item.replacement_ref}`}
                          />
                        </>
                      ) : null}
                    </span>
                    <ActionButton
                      type="button"
                      aria-label={displayText(`移除覆盖 ${item.source_ref}`)}
                      onClick={() => {
                        captureFeedback();
                        setDraft({
                          ...draft,
                          standard_overrides: draft.standard_overrides.filter(
                            (o) => o.source_ref !== item.source_ref,
                          ),
                        });
                      }}
                    >
                      移除覆盖
                    </ActionButton>
                  </div>
                );
              })}
            </details>
            <fieldset aria-label="项目测试">
              <legend>项目测试</legend>
              <p>
                独立测试：
                {testSummary?.independent_runner === "python_unittest"
                  ? "Python unittest"
                  : "Node test"}
                {" · "} 回归入口：
                {testCommand ||
                  (testFiles
                    ? `测试文件（${testFiles}）`
                    : testSummary?.waiver
                      ? "探索回归豁免，未执行"
                      : "未配置，正式交付无法启动")}
              </p>
              {testSummary?.regression &&
                (configuration?.id &&
                testDiscovery?.revision &&
                JSON.stringify(testSummary) ===
                  JSON.stringify(configuration.data.test_configuration) ? (
                  <ProjectTestPreflight
                    key={JSON.stringify([
                      epoch,
                      project.id,
                      configuration.id,
                      testDiscovery.revision,
                    ])}
                    epoch={epoch}
                    request={request}
                    projectId={project.id}
                    repository={project.workspace_definition.repository}
                    saved={configuration}
                    revision={testDiscovery.revision}
                    disabled={busy}
                  />
                ) : (
                  <p>请连接仓库并保存当前测试配方，再运行项目回归预检。</p>
                ))}
              {testSummary && !testSummary.regression && (
                <fieldset>
                  <legend>无回归配方的探索项目</legend>
                  <label>
                    <input
                      type="checkbox"
                      checked={Boolean(testSummary.waiver)}
                      onChange={(event) => {
                        const next = { ...testSummary };
                        if (event.target.checked)
                          next.waiver = { mode: "exploration", reason: "" };
                        else delete next.waiver;
                        setWaiverConsent("");
                        setDraft({
                          ...draft,
                          test_configuration: JSON.stringify(next, null, 2),
                        });
                      }}
                    />
                    仅申请项目回归豁免，保留独立测试、评审与人工审批
                  </label>
                  {testSummary.waiver && (
                    <>
                      <label>
                        豁免理由
                        <textarea
                          value={testSummary.waiver.reason || ""}
                          onChange={(event) => {
                            setWaiverConsent("");
                            setDraft({
                              ...draft,
                              test_configuration: JSON.stringify(
                                {
                                  ...testSummary,
                                  waiver: {
                                    mode: "exploration",
                                    reason: event.target.value,
                                  },
                                },
                                null,
                                2,
                              ),
                            });
                          }}
                        />
                      </label>
                      <label>
                        <input
                          type="checkbox"
                          checked={waiverConsent === waiverKey}
                          onChange={(event) =>
                            setWaiverConsent(
                              event.target.checked ? waiverKey : "",
                            )
                          }
                        />
                        我确认签署此探索项目的回归豁免，结果会标明未执行
                      </label>
                    </>
                  )}
                </fieldset>
              )}
              <p className="muted">
                优先读取仓库中的 <code>.devdesk/tests.json</code>{" "}
                或标准测试入口。 Node.js 项目也可声明 <code>package.json</code>{" "}
                的 <code>scripts.test</code>。独立 Red/Green
                测试单独配置，测试镜像由运行环境自动绑定。
              </p>
              {usingDetectedTests && testDiscovery?.files?.length > 0 && (
                <p className="muted">
                  识别来源：{testDiscovery?.files.join("、")}
                </p>
              )}
              {usingDetectedTests &&
                testDiscovery?.notes?.map((note: string) => (
                  <p className="muted" key={note}>
                    {note}
                  </p>
                ))}
              <ActionButton
                type="button"
                disabled={busy}
                onClick={async () => {
                  captureFeedback();
                  setBusy(true);
                  setError("");
                  try {
                    const detected = await request(
                      "query.project_test_configuration",
                      { project_id: project.id },
                    );
                    setTestDiscovery(detected);
                    setDraft((current) => ({
                      ...current,
                      test_configuration: JSON.stringify(
                        detected.configuration,
                        null,
                        2,
                      ),
                    }));
                    setMessage("已重新识别测试入口，保存项目配置后生效。");
                  } catch (error) {
                    setError(String(error));
                  } finally {
                    setBusy(false);
                  }
                }}
              >
                重新从仓库识别
              </ActionButton>
              <details>
                <summary>手动调整测试配置</summary>
                <label>
                  项目测试配置（JSON）
                  <textarea
                    aria-label="项目测试配置"
                    rows={8}
                    value={draft.test_configuration || ""}
                    onChange={(event) =>
                      setDraft({
                        ...draft,
                        test_configuration: event.target.value,
                      })
                    }
                  />
                </label>
                <p className="muted">
                  仅在自动入口不适用时修改命令、目录或超时。清空后保存会重新自动识别。准备及构建输出使用
                  /state 或 /tmp。
                </p>
              </details>
            </fieldset>
            <p>
              <a
                href={`?tab=workflows&config_tab=workflow&project_id=${encodeURIComponent(project.id)}`}
              >
                新建或编辑 Workflow
              </a>{" "}
              ·{" "}
              <a
                href={`?tab=workflows&config_tab=spec&project_id=${encodeURIComponent(project.id)}`}
              >
                管理 Spec 与 Standard
              </a>{" "}
              ·{" "}
              <a
                href={`?tab=actors&project_id=${encodeURIComponent(project.id)}&config_tab=agent`}
              >
                新建或编辑 Agent
              </a>
            </p>
            <div className="sd-project-configuration-row project-orchestration-fields">
              <label>
                默认调度模式
                <ActionSelect
                  aria-label="默认调度模式"
                  value={orchestration.mode}
                  onChange={(e) => {
                    orchestrationEdited.current = true;
                    setOrchestration({
                      ...orchestration,
                      mode: e.target.value,
                    });
                  }}
                >
                  <SchedulingOptions />
                </ActionSelect>
              </label>
              <RevisionSelect
                label="Harness Profile"
                records={records.filter(isHarnessProfile)}
                accepts={isHarnessProfile}
                historyKind="permission_profile"
                value={draft.harness_permission_ref}
                onChange={(harness_permission_ref) =>
                  setDraft({
                    ...draft,
                    harness_permission_ref: harness_permission_ref,
                  })
                }
              />
              <RevisionSelect
                label="Sandbox"
                records={records.filter(isSandbox)}
                accepts={isSandbox}
                value={draft.sandbox_ref}
                onChange={(sandbox_ref) => setDraft({ ...draft, sandbox_ref })}
              />
              <RevisionSelect
                label="Sandbox Profile"
                records={records.filter(isSandboxProfile)}
                accepts={isSandboxProfile}
                historyKind="permission_profile"
                value={draft.sandbox_permission_ref}
                onChange={(sandbox_permission_ref) =>
                  setDraft({ ...draft, sandbox_permission_ref })
                }
              />
              {orchestrationRoles.size > 0 && (
                <div className="sd-project-configuration-row sd-project-orchestration-agent-fields">
                  {[...orchestrationRoles].map(([roleId, role]) => {
                    const accepts = agentForRole(roleId);
                    return (
                      <div key={roleId}>
                        <RevisionSelect
                          label={
                            orchestrationRoles.size === 1
                              ? "编排 Agent"
                              : `${role.workflows.join(" / ")} 编排 Agent`
                          }
                          records={records.filter(accepts)}
                          accepts={accepts}
                          historyKind="agent"
                          required={["agent", "agent_auto"].includes(
                            orchestration.mode,
                          )}
                          value={draft.role_agent_bindings[roleId] || ""}
                          onChange={(value) => bindAgent(roleId, value)}
                        />
                        <p className="muted">
                          {displayText(role.workflows.join(" / "))} ·{" "}
                          {displayText(role.name)}{" "}
                          <ConfigurationLink
                            href={configurationHref(
                              records.find((r) => r.id === roleId) || {
                                id: roleId,
                                type: "role",
                              },
                              project.id,
                            )}
                            label={`查看 ${role.name}`}
                          />
                        </p>
                      </div>
                    );
                  })}
                  <div className="sd-manager-turn-timeout">
                    <label>
                      主管单轮协调超时（分钟）
                      <input
                        type="number"
                        min={1}
                        max={60}
                        step={1}
                        required
                        value={draft.manager_turn_timeout_minutes}
                        onChange={(event) => {
                          captureFeedback();
                          setDraft({
                            ...draft,
                            manager_turn_timeout_minutes: event.target.value,
                          });
                        }}
                      />
                    </label>
                  </div>
                </div>
              )}
            </div>
            {requirements && (
              <>
                <h3>流程所需 Role → Agent</h3>
                <div
                  className="sd-project-configuration-row project-role-bindings"
                  role="group"
                  aria-label="流程所需 Role → Agent"
                >
                  {requirements.roles.map((item: Row) => {
                    const accepts = agentForRole(item.role_id);
                    return (
                      <RevisionSelect
                        key={item.role_id}
                        label={`${item.role.name} 的 Agent`}
                        records={records.filter(accepts)}
                        accepts={accepts}
                        historyKind="agent"
                        required
                        value={draft.role_agent_bindings[item.role_id] || ""}
                        onChange={(value) => bindAgent(item.role_id, value)}
                      />
                    );
                  })}
                </div>
                <p className="notice">
                  已解析 {displayText(requirements.specification_view.length)}{" "}
                  个规范节点（包含子流程）。
                </p>
                <p className="muted">
                  保存后固定项目规范、来源和差异；实际验收以执行证据为准。
                </p>
              </>
            )}
            <ActionButton
              className="primary"
              disabled={busy || !requirements || !preview}
            >
              保存项目配置
            </ActionButton>
            <DomainProjectActions />
          </ActionForm>
        </section>
      )}
      {(error || previewError) && (
        <p role="alert" className="error">
          {displayText(error || previewError)}
        </p>
      )}
      {message && (
        <p role="status" className="notice">
          {displayText(message)}
        </p>
      )}
      {project && (
        <ProjectImprovement request={request} projectId={project.id} />
      )}
      {project && (
        <ProjectIntegrationBindings
          request={request}
          project={project}
          catalog={records}
          agents={Object.values(draft.role_agent_bindings)}
        />
      )}
      {project && health?.repository_ready && (
        <RepositorySettings
          project={project}
          ready
          showMainlineSync
          request={request}
          refresh={refresh}
        />
      )}
    </>
  );
}
