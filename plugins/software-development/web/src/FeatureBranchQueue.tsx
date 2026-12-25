import { useId, useState } from "react";
import { ChevronRight, GitBranch, GitPullRequest, Layers3 } from "lucide-react";
import { ActionButton, type Request, displayText } from "@devdesk/web-sdk";

import { ReadState } from "@devdesk/web-kit";
import { useReading } from "@devdesk/web-kit";
import { PendingFeature } from "./FeatureDelegations";
import type { Delegation } from "./useFeatureDelegations";

export type FeatureQueueItem = {
  id: string;
  title: string;
  status: string;
  revision?: number;
};
type PullRequest = {
  pull_request_number: number | null;
  pull_request_url: string | null;
};
function ReceiptLink({
  github,
  receipt,
}: {
  github: string;
  receipt: PullRequest;
}) {
  const { pull_request_number: number, pull_request_url: url } = receipt;
  if (!number) return null;
  if (!github || url !== `${github}/pull/${number}`)
    return <span>PR 与当前仓库不符</span>;
  return (
    <a
      className="sd-queue-branch-pr"
      href={url}
      target="_blank"
      rel="noreferrer"
    >
      PR #{number}
    </a>
  );
}

type BranchPage = {
  candidate:
    | (PullRequest & {
        branch: string;
        status: string;
        revision: string;
      })
    | null;
  feature_branch: string | null;
  tasks: (Omit<FeatureQueueItem, "revision"> &
    PullRequest & {
      branch: string | null;
      revision?: string | null;
    })[];
  next_after: string | null;
  unavailable?: string | null;
};
type BranchSource = {
  epoch: number;
  projectId: string;
  github: string;
  request: Request;
  revision: number;
};

const terminalLabels: Record<string, string> = {
  completed: "已完成",
  cancelled: "已取消",
  failed: "失败",
  interrupted: "已中断",
  published: "已发布",
  merged: "已合入",
};

function BranchStatus({ status }: { status: string }) {
  const terminalLabel = terminalLabels[status];
  return (
    <span
      className={`sd-badge sd-queue-branch-status sd-status-${terminalLabel ? status : "sd-running"}`}
    >
      {terminalLabel || "工作中"}
    </span>
  );
}

function BranchToggle({
  label,
  open,
  controls,
  toggle,
}: {
  label: string;
  open: boolean;
  controls: string;
  toggle: () => void;
}) {
  return (
    <button
      type="button"
      className="sd-queue-branch-toggle"
      aria-label={displayText(`${open ? "折叠" : "展开"} ${label}`)}
      aria-expanded={open}
      aria-controls={controls}
      onClick={toggle}
    >
      <ChevronRight size={16} aria-hidden="true" />
    </button>
  );
}

function BranchName({ branch }: { branch?: string | null }) {
  return branch ? (
    <code className="sd-queue-branch-ref" title={branch}>
      {displayText(branch)}
    </code>
  ) : (
    <span className="sd-queue-branch-ref">尚无分支记录</span>
  );
}

function FeatureBranches({
  feature,
  source,
}: {
  feature: FeatureQueueItem;
  source: BranchSource;
}) {
  const [tasksOpen, setTasksOpen] = useState(false);
  const taskList = useId();
  const [cursors, setCursors] = useState<(string | null)[]>([null]);
  const state = useReading(
    source.request,
    "query.domain.invoke",
    {
      epoch: source.epoch,
      project_id: source.projectId,
      handler: "software-development.branches.list",
      input: {
        feature_id: feature.id,
        after: cursors.at(-1),
      },
    },
    true,
    source.revision,
  );
  const page: BranchPage | undefined = state.value as BranchPage | undefined;
  if (!page)
    return (
      <li className="sd-queue-branch-message">
        <ReadState {...state} />
        {state.error && cursors.length > 1 && (
          <button type="button" onClick={() => setCursors([null])}>
            从首页重新加载 Tasks
          </button>
        )}
      </li>
    );
  const { candidate, tasks, next_after: next } = page;
  return (
    <>
      <li>
        <div className="sd-queue-branch-row">
          <GitPullRequest size={17} aria-hidden="true" />
          <span className="sd-queue-branch-label">
            <strong>Candidate 分支</strong>
            {page.unavailable ? (
              <span>{page.unavailable}</span>
            ) : (
              <BranchName branch={candidate?.branch} />
            )}
            {candidate?.revision && (
              <code title={candidate.revision}>
                {candidate.revision.slice(0, 12)}
              </code>
            )}
          </span>
          {candidate && (
            <ReceiptLink github={source.github} receipt={candidate} />
          )}
          {candidate ? <BranchStatus status={candidate.status} /> : null}
        </div>
      </li>
      <li>
        <div className="sd-queue-branch-row">
          <BranchToggle
            label="Feature 分支的 Tasks"
            open={tasksOpen}
            controls={taskList}
            toggle={() => setTasksOpen((open) => !open)}
          />
          <GitBranch size={17} aria-hidden="true" />
          <span className="sd-queue-branch-label">
            <strong>Feature 分支</strong>
            <BranchName branch={page.feature_branch} />
          </span>
          <BranchStatus status={feature.status} />
        </div>
        <ul id={taskList} hidden={!tasksOpen}>
          {tasksOpen &&
            (tasks.length ? (
              tasks.map((task) => (
                <li key={task.id}>
                  <div className="sd-queue-branch-row">
                    <GitBranch size={16} aria-hidden="true" />
                    <span className="sd-queue-branch-label">
                      <strong>{displayText(task.title)}</strong>
                      <BranchName branch={task.branch} />
                    </span>
                    <ReceiptLink github={source.github} receipt={task} />
                    <BranchStatus status={task.status} />
                  </div>
                </li>
              ))
            ) : (
              <li className="sd-queue-branch-message">暂无 Task</li>
            ))}
          {tasksOpen && (cursors.length > 1 || next != null) && (
            <li className="sd-queue-branch-message sd-queue-task-pagination">
              <button
                type="button"
                disabled={cursors.length === 1}
                onClick={() => setCursors((items) => items.slice(0, -1))}
              >
                上一页 Tasks
              </button>
              <button
                type="button"
                disabled={next == null}
                onClick={() => {
                  if (next != null) setCursors((items) => [...items, next]);
                }}
              >
                下一页 Tasks
              </button>
            </li>
          )}
        </ul>
      </li>
    </>
  );
}

function FeatureNode({
  feature,
  source,
  selected,
  select,
  delegation,
  onOpenSource,
}: {
  feature: FeatureQueueItem;
  source: BranchSource;
  selected: boolean;
  select: (id: string) => void;
  delegation?: Delegation["value"];
  onOpenSource: (project: string, root: string) => void;
}) {
  const [open, setOpen] = useState(false);
  const branchList = useId();
  return (
    <li>
      <div className={`sd-queue-branch-row${selected ? " selected" : ""}`}>
        <BranchToggle
          label={feature.title}
          open={open}
          controls={branchList}
          toggle={() => setOpen((previous) => !previous)}
        />
        <button
          type="button"
          className="sd-queue-feature-select"
          aria-pressed={selected}
          onClick={() => {
            select(feature.id);
            setOpen(true);
          }}
        >
          <Layers3 size={17} aria-hidden="true" />
          <strong>{displayText(feature.title)}</strong>
        </button>
        {delegation && (
          <ActionButton
            className="sd-badge sd-queue-delegated"
            title="打开来源事项"
            aria-label={`打开委托来源 ${feature.title}`}
            onClick={() => onOpenSource(delegation.source, delegation.root)}
          >
            跨项目委托
          </ActionButton>
        )}
        <BranchStatus status={feature.status} />
      </div>
      <ul id={branchList} hidden={!open}>
        {open && <FeatureBranches feature={feature} source={source} />}
      </ul>
    </li>
  );
}

export function FeatureBranchQueue({
  epoch,
  features,
  selectedId,
  onSelect,
  projectId,
  repository,
  mainline,
  request,
  revision,
  delegations,
  pendingDelegations,
  onDelegationChanged,
  onOpenSource,
}: {
  epoch: number;
  features: FeatureQueueItem[];
  selectedId: string;
  onSelect: (id: string) => void;
  projectId: string;
  repository: string;
  mainline: string;
  request: Request;
  revision: number;
  delegations: Delegation[];
  pendingDelegations: Delegation[];
  onDelegationChanged: () => void;
  onOpenSource: (project: string, root: string) => void;
}) {
  const github = repository
    ? `https://github.com/${repository.split("/").map(encodeURIComponent).join("/")}`
    : "";
  const source = { epoch, projectId, github, request, revision };
  return (
    <ul className="sd-feature-branch-queue" aria-label="项目分支结构">
      <li>
        <div className="sd-queue-branch-row sd-queue-mainline">
          <GitBranch size={18} aria-hidden="true" />
          <strong>{displayText(mainline || "尚未连接仓库")}</strong>
          {mainline && <span>主分支</span>}
        </div>
        <ul>
          {pendingDelegations.map((delegation) => (
            <PendingFeature
              key={delegation.value.id}
              delegation={delegation}
              projectId={projectId}
              request={request}
              onChanged={onDelegationChanged}
              onOpenSource={onOpenSource}
            />
          ))}
          {features.map((feature) => (
            <FeatureNode
              key={feature.id}
              feature={feature}
              source={source}
              selected={feature.id === selectedId}
              select={onSelect}
              delegation={
                delegations.find(
                  ({ value }) => value.target_owner === feature.id,
                )?.value
              }
              onOpenSource={onOpenSource}
            />
          ))}
        </ul>
      </li>
    </ul>
  );
}
