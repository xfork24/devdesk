import { createContext, useContext, useEffect, useMemo, useState } from "react";
import type { Request, Row } from "../sdk/rpc-types";
import { displayText } from "../sdk/display-text";
import { ActionButton } from "../sdk/ActionFeedback";
import { DeliveryOutput } from "./DeliveryContent";
import { MarkdownPreview } from "./configuration-ui";
import { RawJsonLink, ReadState, WorkflowMaterialLink } from "./reading";
import { useReading, navigateReading, executionUrl } from "./reading-state";
import { WorkflowReferences } from "./WorkflowReferences";
import {
  materialTitle,
  workflowReceiptSummary,
  workflowMaterialTitle,
} from "./workflow-material";
import { OutputFiles } from "./WorkflowOutputFiles";
import {
  readingTime,
  DIRECTORY_PAGE_SIZE,
  materialDirectoryParams,
} from "./workflow-record-data";
import { WorkflowReadingPane } from "./WorkflowReadingPane";
import { useRetainedReading } from "./useRetainedReading";

type Labels = {
  title: (row: Row, group?: boolean) => string;
  showOwner: (row: Row) => boolean;
};
const defaultLabels: Labels = {
  title: workflowMaterialTitle,
  showOwner: () => false,
};
const LabelContext = createContext<Labels>(defaultLabels);

const MATERIAL_PAGE_SIZE = 20;

function MaterialReader({
  projectId,
  ownerId,
  outputId,
  explicitTarget,
  directoryLoading,
  manual,
  preview,
  request,
}: {
  projectId: string;
  ownerId: string;
  outputId: string;
  explicitTarget?: string;
  directoryLoading: boolean;
  manual?: Row;
  preview?: Row;
  request: Request;
}) {
  const { title: materialDirectoryTitle } = useContext(LabelContext);
  const state = useReading(
    request,
    "query.workflow_materials",
    {
      project_id: projectId,
      owner_id: ownerId,
      output_id: outputId,
    },
    Boolean(outputId) && !preview && !manual,
  );
  const content = useMemo(() => {
    const value = manual ? { document: manual } : (preview ?? state.value);
    return value ? { outputId, value } : undefined;
  }, [manual, outputId, preview, state.value]);
  const loading = state.loading || (!outputId && directoryLoading);
  const visible = useRetainedReading(
    JSON.stringify([projectId, ownerId]),
    content,
    loading,
  );
  const value = visible?.value;
  const displayedId = visible?.outputId ?? outputId;
  const readyId = content?.outputId;
  useEffect(() => {
    if (
      readyId &&
      readyId === explicitTarget &&
      window.matchMedia("(max-width: 850px)").matches
    )
      document.getElementById(`material-${readyId}`)?.scrollIntoView({
        block: "nearest",
      });
  }, [explicitTarget, readyId]);
  return (
    <WorkflowReadingPane
      {...{ loading }}
      error={state.error}
      retry={state.retry}
      retained={Boolean(visible && !content)}
    >
      <article
        className="reading-body"
        aria-label="选中材料正文"
        id={displayedId ? `material-${displayedId}` : undefined}
      >
        {value?.document ? (
          <>
            <h3>{displayText(value.document.title)}</h3>
            <p>手工材料 · 修订 {displayText(value.document.version)}</p>
            <MarkdownPreview text={value.document.body} />
            <RawJsonLink
              source="material"
              params={{
                project_id: projectId,
                owner_id: ownerId,
                output_id: displayedId,
              }}
            />
          </>
        ) : value ? (
          <>
            <h3>{displayText(materialDirectoryTitle(value.record))}</h3>
            <p className="muted">
              {displayText(value.record.owner_title)} ·{" "}
              {displayText(value.record.step_name)} · 第{" "}
              {displayText(value.record.session_round ?? value.record.round)} 轮
              · {displayText(value.record.status)}
            </p>
            {workflowReceiptSummary(value.record.outcome) && (
              <p>{displayText(workflowReceiptSummary(value.record.outcome))}</p>
            )}
            {value.record.outcome?.base_revision &&
              value.record.outcome?.revision && (
                <p className="muted">
                  比较版本{" "}
                  {displayText(value.record.outcome.base_revision.slice(0, 8))}{" "}
                  → {displayText(value.record.outcome.revision.slice(0, 8))}
                </p>
              )}
            {value.record.input_materials?.length > 0 && (
              <details>
                <summary>输入材料</summary>
                <ul>
                  {value.record.input_materials.map((source: Row) => (
                    <li key={source.port}>
                      <WorkflowMaterialLink
                        direction="input"
                        name={materialTitle(
                          source.name,
                          undefined,
                          source.port,
                        )}
                        projectId={projectId}
                        ownerId={source.owner_id || ownerId}
                        target={{
                          feature_id: source.owner_id,
                          output_id: source.id,
                        }}
                      />
                    </li>
                  ))}
                </ul>
              </details>
            )}
            {value.record.historical && (
              <p className="muted">历史执行产物 · 保留产生时的来源与规范</p>
            )}
            <WorkflowReferences
              source={{ ...value.record, output_id: displayedId }}
              {...{ projectId, ownerId }}
              current="documents"
            />
            <RawJsonLink
              source="material"
              params={{
                project_id: projectId,
                owner_id: ownerId,
                output_id: displayedId,
              }}
            />
            <OutputFiles projectId={projectId} values={[value.output?.value]} />
            <DeliveryOutput
              key={displayedId}
              output={value.output}
              definitions={value.definitions}
            />
          </>
        ) : !outputId && !loading ? (
          <p className="muted">
            从目录选择材料，或从工作流程的“查看材料”进入。
          </p>
        ) : null}
      </article>
    </WorkflowReadingPane>
  );
}

function MaterialEntry({
  item,
  selected,
  select,
}: {
  item: Row;
  selected: string;
  select: (id: string) => void;
}) {
  const { title: materialDirectoryTitle, showOwner } = useContext(LabelContext);
  const subtitle = [
    item.created_at && readingTime(item.created_at),
    workflowReceiptSummary(item.outcome),
    item.historical && "历史产物",
    showOwner(item) && item.owner_title,
  ]
    .filter(Boolean)
    .join(" · ");
  return (
    <button
      className="wf-reading-entry"
      aria-current={selected === item.id}
      onClick={() => select(item.id)}
    >
      {displayText(materialDirectoryTitle(item))}
      {subtitle && <small>{displayText(subtitle)}</small>}
    </button>
  );
}

function Pager({
  page,
  pages,
  change,
}: {
  page: number;
  pages: number;
  change: (page: number) => void;
}) {
  if (pages < 2 && !page) return null;
  return (
    <div className="pager">
      <ActionButton disabled={!page} onClick={() => change(page - 1)}>
        上一页
      </ActionButton>
      <span>第 {page + 1} 页</span>
      <ActionButton
        disabled={page + 1 >= pages}
        onClick={() => change(page + 1)}
      >
        下一页
      </ActionButton>
    </div>
  );
}

function MaterialGroup({
  group,
  scope,
  request,
  open,
  changeOpen,
  selected,
  select,
}: {
  group: Row;
  scope: Row;
  request: Request;
  open: boolean;
  changeOpen: (open: boolean) => void;
  selected: string;
  select: (id: string) => void;
}) {
  const { title: materialDirectoryTitle, showOwner } = useContext(LabelContext);
  const [memberPage, setMemberPage] = useState<number>();
  const page =
    memberPage ??
    Math.floor(((group.selected_position || 1) - 1) / MATERIAL_PAGE_SIZE);
  const state = useReading(
    request,
    "query.workflow_materials",
    {
      ...scope,
      group_id: group.group_id,
      offset: page * MATERIAL_PAGE_SIZE,
      limit: MATERIAL_PAGE_SIZE,
    },
    open,
  );
  return (
    <details
      className="wf-material-group"
      open={open}
      onToggle={(event) => {
        const next = event.currentTarget.open;
        if (next !== open) changeOpen(next);
      }}
    >
      <summary>
        {displayText(materialDirectoryTitle(group, true))}{" "}
        <span>{group.group_size} 份</span>
        {showOwner(group) && <small>{displayText(group.owner_title)}</small>}
      </summary>
      <div className="wf-material-group-entries">
        <ReadState {...state} />
        {(state.value?.records || []).map((item: Row) => (
          <MaterialEntry key={item.id} {...{ item, selected, select }} />
        ))}
        <Pager
          page={page}
          pages={Math.ceil(group.group_size / MATERIAL_PAGE_SIZE)}
          change={setMemberPage}
        />
      </div>
    </details>
  );
}

export function WorkflowMaterials({
  projectId,
  ownerId,
  request,
  target = {},
  documents = [],
  labels = defaultLabels,
  navigation,
}: {
  projectId: string;
  ownerId: string;
  request: Request;
  target?: Row;
  documents?: Row[];
  labels?: Labels;
  navigation?: {
    page: number;
    search: string;
    changePage: (page: number) => void;
    changeSearch: (term: string) => void;
    select: (id: string) => void;
  };
}) {
  const [localSearch, setSearch] = useState(""),
    [localPage, setPage] = useState(0),
    [groupOpen, setGroupOpen] = useState<Record<string, boolean>>({});
  const search = navigation?.search ?? localSearch;
  const page = navigation?.page ?? localPage;
  const scope = {
    project_id: projectId,
    owner_id: ownerId,
    search: search.trim(),
    execution_id: target.execution_id || undefined,
  };
  const state = useReading(
    request,
    "query.workflow_materials",
    materialDirectoryParams(
      projectId,
      ownerId,
      scope.search,
      page * DIRECTORY_PAGE_SIZE,
      target,
    ),
  );
  useEffect(() => {
    setPage(0);
    setSearch("");
    setGroupOpen({});
  }, [projectId, ownerId, target.execution_id]);
  const directory = useRetainedReading(
    JSON.stringify([
      projectId,
      ownerId,
      scope.search,
      scope.execution_id,
      page,
    ]),
    state.value,
    state.loading,
  );
  const groups: Row[] = directory?.groups || [];
  const manualDocuments = documents.filter((doc) =>
    String(doc.title || "")
      .toLowerCase()
      .includes(scope.search.toLowerCase()),
  );
  const selected =
    target.output_id || groups[0]?.id || manualDocuments[0]?.id || "";
  const manual = documents.find((d) => d.id === selected);
  const bundled = directory?.selected;
  const preview = bundled?.record?.id === selected ? bundled : undefined;
  function select(id: string) {
    if (navigation) return navigation.select(id);
    navigateReading(
      executionUrl("documents", projectId, ownerId, {
        output_id: id,
        execution_id: target.execution_id,
      }),
    );
  }
  return (
    <LabelContext.Provider value={labels}>
      <section aria-label="工作流产物" className="wf-workflow-materials">
        <div className="panel-heading">
          <div>
            <h3>材料目录</h3>
            <p className="muted">
              当前范围内的流程产物与历史材料；每份材料可追溯到产生它的步骤和上下文。
            </p>
          </div>
          <ActionButton onClick={state.retry} disabled={state.loading}>
            刷新产物
          </ActionButton>
        </div>
        {target.execution_id && (
          <p>
            正在查看指定执行的材料。{" "}
            <a
              href={executionUrl("documents", projectId, ownerId)}
              onClick={(e) => {
                e.preventDefault();
                navigateReading(executionUrl("documents", projectId, ownerId));
              }}
            >
              返回全部材料
            </a>
          </p>
        )}
        <div className="wf-material-search">
          <label>
            搜索工作流产物
            <input
              type="search"
              value={search}
              maxLength={200}
              onChange={(e) => {
                if (navigation) navigation.changeSearch(e.currentTarget.value);
                else {
                  setSearch(e.currentTarget.value);
                  setPage(0);
                }
                setGroupOpen({});
              }}
            />
          </label>
        </div>
        <div className="wf-reading-layout">
          <nav
            className="wf-reading-directory"
            aria-label="材料目录"
            aria-busy={state.loading}
          >
            <ReadState {...state} loading={state.loading && !directory} />
            {directory && (
              <p role="status">
                共 {displayText(directory.total)} 项工作流产物
              </p>
            )}
            {groups.map((group) =>
              group.group_size === 1 ? (
                <MaterialEntry
                  key={group.group_id}
                  item={group}
                  {...{ selected, select }}
                />
              ) : (
                <MaterialGroup
                  key={group.group_id}
                  {...{ group, scope, request, selected, select }}
                  open={
                    groupOpen[group.group_id] ??
                    Boolean(group.selected_position || group.id === selected)
                  }
                  changeOpen={(open) =>
                    setGroupOpen((old) => ({ ...old, [group.group_id]: open }))
                  }
                />
              ),
            )}
            {manualDocuments.length > 0 && (
              <details
                className="wf-material-group"
                open={manualDocuments.some((doc) => doc.id === selected)}
              >
                <summary>
                  手工材料修订 <span>{manualDocuments.length} 份</span>
                </summary>
                <div className="wf-material-group-entries">
                  {manualDocuments.map((doc) => (
                    <button
                      key={doc.id}
                      className="wf-reading-entry"
                      aria-current={selected === doc.id}
                      onClick={() => select(doc.id)}
                    >
                      {displayText(doc.title)}
                      <small>修订 {displayText(doc.version)}</small>
                    </button>
                  ))}
                </div>
              </details>
            )}
            {directory && !groups.length && !manualDocuments.length && (
              <p>
                {displayText(
                  search ? "没有匹配的工作流产物。" : "当前范围尚无产物。",
                )}
              </p>
            )}
            <Pager
              page={page}
              pages={Math.ceil(
                (directory?.group_count || 0) / DIRECTORY_PAGE_SIZE,
              )}
              change={navigation?.changePage ?? setPage}
            />
          </nav>
          <MaterialReader
            {...{ projectId, ownerId, request, preview, manual }}
            outputId={selected}
            explicitTarget={target.output_id}
            directoryLoading={state.loading}
          />
        </div>
      </section>
    </LabelContext.Provider>
  );
}
