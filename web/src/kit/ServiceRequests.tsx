import { ServiceDecision, ServiceProgress } from "./ServiceDecision";
import { RecordsReview, ResultView } from "./ServiceViews";
import {
  recordsReview,
  resultLayout,
  serviceFileLabel,
  type ServiceUi,
} from "./service-view-data";
import { useEffect, useState, type ReactNode } from "react";
import {
  ManagerFiles,
  ManagerSection,
  ManagerSummary,
  ManagerTodo,
  type ManagerTone,
} from "./ManagerPage";
import type { Request, Row } from "../sdk/rpc-types";

const stages: Record<string, string> = {
  queued: "已受理",
  running: "办理中",
  waiting_interaction: "待补充",
  blocked: "办理中断",
  cancelling: "正在停止",
  cancelled: "已取消",
  completed: "已交付",
  failed: "未完成",
};

const tones: Record<string, ManagerTone> = {
  waiting_interaction: "attention",
  blocked: "stopped",
  failed: "stopped",
  cancelling: "stopped",
  cancelled: "stopped",
  completed: "done",
};

type Props = {
  request: Request;
  projectId: string;
  service: string;
  version: number;
  title?: string;
  /** Show this one request as a page of its own: its to-do, its deliveries, the rest folded. */
  selectedRequest?: string;
  /** With `selectedRequest`: nothing else on the page says what was submitted and where it stands. */
  showSubmission?: boolean;
  /** Start expanded, for a page whose purpose is these requests. */
  initiallyOpen?: boolean;
  onOpen?: (id: string) => void;
  onHistoryDeleted?: (id: string) => void;
  /** The service's public contract: with it each request shows its source
   * files, its result in the standard views and record reviews as a grid. */
  contract?: Row;
  /** A section the contract hands to the package's own component
   * (`ui.slots`); the host renders it. */
  renderSlot?: (slot: string, contribution: string, item: Row) => ReactNode;
};

/** A compact, opt-in inbox. A project switch remounts the component. Drafts
 * are keyed by the immutable prompt so a refresh cannot apply a stale reply. */
export function ServiceRequests({
  request,
  projectId,
  service,
  version,
  onOpen,
  onHistoryDeleted,
  title = "服务请求与交付",
  selectedRequest,
  showSubmission,
  initiallyOpen,
  contract,
  renderSlot,
}: Props) {
  const ui: ServiceUi | undefined = contract?.ui;
  const slot = (name: string) =>
    renderSlot && ui?.slots?.[name]?.contribution
      ? ui.slots[name].contribution
      : undefined;
  const [open, setOpen] = useState(!!selectedRequest || !!initiallyOpen);
  const [items, setItems] = useState<Row[]>([]);
  const [cursor, setCursor] = useState<number>();
  const [history, setHistory] = useState<(number | undefined)[]>([]);
  const [next, setNext] = useState<number>();
  const [refresh, setRefresh] = useState(0);
  const [failure, setFailure] = useState("");
  const [offline, setOffline] = useState("");
  const [busy, setBusy] = useState(false);
  const [answers, setAnswers] = useState<Record<string, string>>({});
  const [cancel, setCancel] = useState("");
  useEffect(() => {
    if (!open) return;
    const controller = new AbortController();
    let timer: ReturnType<typeof setTimeout>;
    const load = async () => {
      try {
        const page = selectedRequest
          ? {
              items: [
                await request(
                  "service.get",
                  {
                    project_id: projectId,
                    service,
                    version,
                    request_id: selectedRequest,
                  },
                  { fresh: true, signal: controller.signal },
                ),
              ],
            }
          : await request(
              "service.list_requests",
              { project_id: projectId, service, version, cursor, limit: 10 },
              { fresh: true, signal: controller.signal },
            );
        if (controller.signal.aborted) return;
        if (!page.items.length && history.length) {
          setCursor(history.at(-1));
          setHistory(history.slice(0, -1));
          return;
        }
        setItems(page.items);
        setNext(page.next_cursor ?? undefined);
        setOffline("");
      } catch (error) {
        if (!controller.signal.aborted) setOffline(String(error));
      }
      if (!controller.signal.aborted) timer = setTimeout(load, 5000);
    };
    void load();
    return () => {
      controller.abort();
      clearTimeout(timer);
    };
  }, [
    open,
    request,
    projectId,
    service,
    version,
    refresh,
    cursor,
    history,
    selectedRequest,
  ]);

  async function act(method: string, id: string, payload: Row) {
    if (busy) return;
    setBusy(true);
    setFailure("");
    try {
      const receipt = await request(method, {
        project_id: projectId,
        service,
        version,
        request_id: id,
        ...payload,
      });
      if (method === "service.history.purge") {
        if (receipt?.cancelled) return;
        if (!receipt?.deleted || receipt.request_id !== id)
          throw new Error("未收到删除回执，请刷新服务请求。");
        setItems((current) => current.filter((item) => item.request_id !== id));
        onHistoryDeleted?.(id);
      }
      setCancel("");
      setRefresh((n) => n + 1);
    } catch (error) {
      setFailure(String(error));
    } finally {
      setBusy(false);
    }
  }
  async function downloadAll(id: string, files: Row[]) {
    if (busy) return;
    setBusy(true);
    setFailure("");
    try {
      for (const file of files)
        await request("bridge.service.download", {
          project_id: projectId,
          service,
          version,
          request_id: id,
          file_id: file.file_id,
          revision: file.revision,
        });
    } catch (error) {
      setFailure(String(error));
    } finally {
      setBusy(false);
    }
  }
  /** What one request shows, shared by the list and by the page of one request. */
  function parts(item: Row) {
    const id: string = item.request_id;
    const prompt = item.interaction;
    const finished = ["completed", "cancelled", "failed"].includes(item.status);
    const active = !finished && item.status !== "cancelling";
    const fields = Object.keys(prompt?.schema?.properties ?? {});
    const field = fields[0];
    const canReply =
      prompt?.role === "reviewer" &&
      prompt.actions?.includes("confirm") &&
      fields.length === 1 &&
      prompt.schema.properties[field].type === "string";
    const key = prompt?.interaction_id;
    const answer = answers[key] ?? "";
    const custom = prompt ? slot("interaction") : undefined;
    const review =
      contract && prompt && !custom ? recordsReview(prompt, ui) : undefined;
    const resultSlot = item.result ? slot("result") : undefined;
    const delivered: Row[] = (item.files ?? []).filter(
      (file: Row) => file.kind === "final",
    );
    const work = (
      <>
        {custom && renderSlot!("interaction", custom, item)}
        {review && (
          <RecordsReview
            key={key}
            item={item}
            ui={ui}
            busy={busy}
            request={request}
            scope={{ project_id: projectId, service, version }}
            labels={resultLayout(contract?.output_schema, ui).labels}
            submit={(payload) => act("service.respond", id, payload)}
          />
        )}
        {contract &&
          item.result &&
          (resultSlot ? (
            renderSlot!("result", resultSlot, item)
          ) : (
            <ResultView
              item={item}
              output={contract.output_schema}
              ui={ui}
              request={request}
              scope={{ project_id: projectId, service, version }}
            />
          ))}
        {prompt && !canReply && !custom && !review && (
          <ServiceDecision
            key={key}
            request={request}
            scope={{ project_id: projectId, service, version }}
            item={item}
            busy={busy}
            submit={(payload) => act("service.respond", id, payload)}
          />
        )}
        {canReply && !custom && (
          <form
            onSubmit={(event) => {
              event.preventDefault();
              void act("service.respond", id, {
                interaction_id: key,
                revision: prompt.revision,
                command_id: "reply-" + key,
                action: "confirm",
                answer: { [field]: answer.trim() },
              });
            }}
          >
            <p>{prompt.data.request}</p>
            <label>
              {prompt.data.question}
              <textarea
                value={answer}
                maxLength={prompt.schema.properties[field].maxLength}
                onChange={(event) =>
                  setAnswers({ ...answers, [key]: event.target.value })
                }
              />
            </label>
            <button type="submit" disabled={busy || !answer.trim()}>
              确认受理并启动
            </button>
          </form>
        )}
      </>
    );
    const cancelling = (
      <>
        {active &&
          (cancel !== id ? (
            <button type="button" disabled={busy} onClick={() => setCancel(id)}>
              取消请求
            </button>
          ) : (
            <>
              <button
                type="button"
                disabled={busy}
                onClick={() =>
                  void act("service.cancel", id, {
                    command_id: "cancel-" + id,
                  })
                }
              >
                确认停止本次请求
              </button>
              <button
                type="button"
                disabled={busy}
                onClick={() => setCancel("")}
              >
                继续办理请求
              </button>
            </>
          ))}
      </>
    );
    const fetchFile = (file: Row) =>
      void act("bridge.service.download", id, {
        file_id: file.file_id,
        revision: file.revision,
      });
    const acknowledge = (file: Row) =>
      void act("service.acknowledge", id, {
        command_id: "ack-" + file.file_id,
        file_id: file.file_id,
        revision: file.revision,
        sha256: file.sha256,
      });
    return {
      id,
      prompt,
      finished,
      delivered,
      work,
      cancelling,
      fetchFile,
      acknowledge,
    };
  }
  /** One request as a page: the to-do first, then the deliveries, then the folded rest. */
  function focused(item?: Row) {
    if (!item)
      return offline ? (
        <p role="alert">{offline}</p>
      ) : (
        <p role="status">正在读取办理进度…</p>
      );
    const { id, prompt, delivered, work, cancelling, fetchFile, acknowledge } =
      parts(item);
    const held = Boolean(item.progress?.held?.length);
    const submitted: Row[] = (item.files ?? []).filter(
      (file: Row) => file.kind !== "final",
    );
    const label = (file: Row) => serviceFileLabel(item.files, file);
    const download = (file: Row) => (
      <button
        type="button"
        disabled={busy}
        aria-label={`下载 ${label(file)}`}
        onClick={() => fetchFile(file)}
      >
        下载
      </button>
    );
    return (
      <div className="manager-request" role="group" aria-label={title}>
        {offline && <p role="alert">{offline}</p>}
        {failure && <p role="alert">{failure}</p>}
        {showSubmission && (
          <ManagerSummary
            label="办理状态"
            title={item.progress?.title ?? item.input?.title ?? "服务请求"}
            status={stages[item.status] ?? item.status}
            tone={tones[item.status]}
            note={
              <span role="status">
                {item.input?.title && `已提交 ${item.input.title}`}
                {item.progress?.stage && ` · ${item.progress.stage}`}
              </span>
            }
            actions={
              onOpen &&
              item.progress?.workflow_status && (
                <button type="button" onClick={() => onOpen(id)}>
                  查看办理记录
                </button>
              )
            }
          />
        )}
        {item.error && (
          <p role="alert">
            {item.error.message} · {item.error.code}
          </p>
        )}
        {item.last_step_error && (
          <p role="status">
            平台正在重试当前步骤 · {item.last_step_error.message}
          </p>
        )}
        {prompt ? <ManagerTodo>{work}</ManagerTodo> : work}
        {delivered.length > 0 && (
          <ManagerSection
            title="交付文件"
            note={`${delivered.length} 份`}
            open={item.status === "completed"}
          >
            <ManagerFiles
              files={delivered.map((file) => ({
                id: file.file_id,
                name: label(file),
                actions: (
                  <>
                    {download(file)}
                    {item.acknowledged?.[file.file_id] ? (
                      <span className="muted">已签收</span>
                    ) : (
                      <button
                        type="button"
                        disabled={busy}
                        aria-label={`签收 ${label(file)}`}
                        title="可选，仅记录已收到文件"
                        onClick={() => acknowledge(file)}
                      >
                        签收
                      </button>
                    )}
                  </>
                ),
              }))}
            />
            {delivered.length > 1 && (
              <button
                type="button"
                disabled={busy}
                onClick={() => void downloadAll(id, delivered)}
              >
                下载全部（{delivered.length}）
              </button>
            )}
          </ManagerSection>
        )}
        {showSubmission && submitted.length > 0 && (
          <ManagerSection title="提交的材料" note={`${submitted.length} 份`}>
            <ManagerFiles
              files={submitted.map((file) => ({
                id: file.file_id,
                name: label(file),
                actions: download(file),
              }))}
            />
          </ManagerSection>
        )}
        <ManagerSection
          title="办理记录"
          note={held && "有条件未满足"}
          open={held}
        >
          <p className="muted">请求编号 {id}</p>
          <ServiceProgress item={item} />
          <div className="actions">{cancelling}</div>
        </ManagerSection>
      </div>
    );
  }
  if (selectedRequest) return focused(items[0]);
  return (
    <details
      open={open}
      onToggle={(event) => setOpen(event.currentTarget.open)}
    >
      <summary>{title}</summary>
      {offline && <p role="alert">{offline}</p>}
      {failure && <p role="alert">{failure}</p>}
      {!offline && !items.length && <p>暂无服务请求</p>}
      {items.map((item) => {
        const {
          id,
          prompt,
          finished,
          delivered,
          work,
          cancelling,
          fetchFile,
          acknowledge,
        } = parts(item);
        return (
          <article key={id}>
            <div className="actions service-request-heading">
              <p>
                <strong>
                  {prompt?.data?.title ??
                    item.progress?.title ??
                    id.slice(0, 8)}
                </strong>{" "}
                · {stages[item.status] ?? item.status} {item.progress?.stage}
              </p>
              {finished && !selectedRequest && onHistoryDeleted && (
                <button
                  className="service-history-delete"
                  type="button"
                  title={`永久删除提交及其专属数据 ${id}`}
                  disabled={busy}
                  onClick={() =>
                    void act("service.history.purge", id, {
                      expected_revision: item.revision,
                    })
                  }
                >
                  删除
                </button>
              )}
            </div>
            {showSubmission && item.input?.title ? (
              <p role="status">
                已提交 {item.input.title} · {id}
              </p>
            ) : (
              <small>{id}</small>
            )}
            {item.error && (
              <p role="alert">
                {item.error.message} · {item.error.code}
              </p>
            )}
            {item.last_step_error && (
              <p role="status">
                平台正在重试当前步骤 · {item.last_step_error.message}
              </p>
            )}
            <ServiceProgress item={item} />
            {work}
            <div className="actions">
              {onOpen && item.progress?.workflow_status && (
                <button type="button" onClick={() => onOpen(id)}>
                  查看办理记录
                </button>
              )}
              {delivered.length > 1 && (
                <button
                  type="button"
                  disabled={busy}
                  onClick={() => void downloadAll(id, delivered)}
                >
                  下载全部交付文件（{delivered.length}）
                </button>
              )}
              {item.files?.map((file: Row) => (
                <button
                  type="button"
                  key={file.file_id}
                  disabled={busy}
                  onClick={() => fetchFile(file)}
                >
                  下载 {serviceFileLabel(item.files, file)}
                </button>
              ))}
              {item.files
                ?.filter((file: Row) => file.kind === "final")
                .map((file: Row) =>
                  item.acknowledged?.[file.file_id] ? (
                    <span key={"ack-" + file.file_id}>
                      已签收 {serviceFileLabel(item.files, file)}
                    </span>
                  ) : (
                    <button
                      type="button"
                      key={"ack-" + file.file_id}
                      disabled={busy}
                      onClick={() => acknowledge(file)}
                    >
                      签收 {serviceFileLabel(item.files, file)}
                      （可选，仅记录收件）
                    </button>
                  ),
                )}
              {cancelling}
            </div>
          </article>
        );
      })}
      <div className="actions">
        {history.length > 0 && (
          <button
            type="button"
            onClick={() => {
              setCursor(history.at(-1));
              setHistory(history.slice(0, -1));
            }}
          >
            上一页
          </button>
        )}
        {next !== undefined && (
          <button
            type="button"
            onClick={() => {
              setHistory([...history, cursor]);
              setCursor(next);
            }}
          >
            下一页
          </button>
        )}
        <button type="button" onClick={() => setRefresh((n) => n + 1)}>
          刷新服务请求
        </button>
      </div>
    </details>
  );
}
