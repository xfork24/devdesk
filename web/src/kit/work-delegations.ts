import { useEffect, useState } from "react";
import type { Request, Row } from "../sdk/rpc-types";
export type RecordRow = {
  key: string;
  revision: number;
  value: Row;
  updated_at: number;
};
type Lists = { entries: RecordRow[]; received: RecordRow[]; sent: RecordRow[] };
export type Submit = (action: string, params: Row) => Promise<boolean>;
export type DelegationOptions = {
  projectId: string;
  request: Request;
  root?: string;
  questionsOnly?: boolean;
  managementOnly?: string;
  enabled?: boolean;
  embedded?: boolean;
  entriesEnabled?: boolean;
  afterChange?: () => void;
};
export function useDelegationRecords({
  projectId,
  request,
  root,
  questionsOnly,
  managementOnly,
  enabled = true,
  embedded = false,
  entriesEnabled = true,
  afterChange,
}: DelegationOptions) {
  const [rows, setRows] = useState<Lists>();
  const [readError, setReadError] = useState("");
  const [version, refresh] = useState(0);
  const [error, setError] = useState("");
  const [busy, setBusy] = useState(false);
  const [notice, setNotice] = useState("");
  useEffect(() => {
    if (!enabled) return;
    const lifetime = new AbortController();
    let timer: number;
    async function load() {
      try {
        const read = async (view: string) =>
          (
            await request(
              "query.workflow_delegation",
              {
                project_id: projectId,
                view,
                summary: true,
                ...(root ? { root } : {}),
              },
              { fresh: true, signal: lifetime.signal },
            )
          ).items as RecordRow[];
        const [entries, received, sent] = await Promise.all([
          root || !entriesEnabled ? [] : read("entries"),
          root ? [] : read("received"),
          read("sent"),
        ]);
        if (!lifetime.signal.aborted) {
          setReadError("");
          setRows({
            entries,
            received: managementOnly
              ? received.filter((row) => {
                  const entry = entries.find(
                    (item) => item.value.name === row.value.request?.entry,
                  );
                  return (
                    entry?.value.type_ref !== managementOnly ||
                    ["rejected", "cancelled", "expired"].includes(
                      row.value.status,
                    )
                  );
                })
              : received,
            sent: questionsOnly
              ? sent.filter((r) =>
                  ["waiting_input", "answer_pending"].includes(r.value.status),
                )
              : sent,
          });
        }
      } catch (error) {
        if (!lifetime.signal.aborted) setReadError(String(error));
      }
      if (!lifetime.signal.aborted && !embedded)
        timer = window.setTimeout(() => void load(), 15000);
    }
    void load();
    return () => {
      lifetime.abort();
      window.clearTimeout(timer);
    };
  }, [
    projectId,
    request,
    version,
    root,
    questionsOnly,
    managementOnly,
    enabled,
    embedded,
    entriesEnabled,
  ]);
  const submit: Submit = async (action, params) => {
    setError("");
    setNotice("");
    setBusy(true);
    try {
      await request("workflow.delegation." + action, {
        project_id: projectId,
        command_id: crypto.randomUUID(),
        ...params,
      });
      setNotice(
        action === "answer"
          ? params.intent === "change_requirements"
            ? "已请求停止旧委托，请在原事项重新确认业务需求"
            : "答复已收件，等待接收方应用"
          : "已提交，正在刷新委托状态",
      );
      refresh((n) => n + 1);
      afterChange?.();
      return true;
    } catch (e) {
      setError(String(e));
      return false;
    } finally {
      setBusy(false);
    }
  };
  /** List rows leave out the frozen request and its samples; read one on demand. */
  const original = async (row: RecordRow, incoming: boolean) =>
    (
      await request(
        "query.workflow_delegation",
        {
          project_id: projectId,
          view: incoming ? "received" : "sent",
          delegation_id: row.value.id,
        },
        { fresh: true },
      )
    ).value as Row;
  const reload = () => {
    setError("");
    setNotice("");
    refresh((n) => n + 1);
  };
  return {
    rows: enabled ? rows : undefined,
    error: error || readError,
    notice,
    busy,
    submit,
    original,
    reload,
  };
}

/**
 * Who the work came from or went to. The two projects of a commission usually
 * share a title, so the domain has to say which one is meant.
 */
export function delegationParty(
  { row, incoming }: LinkedTicket,
  names?: ReadonlyMap<string, string>,
) {
  const { source, request, peer } = row.value;
  const id = incoming ? source : request?.destination;
  const title = peer?.title ?? names?.get(id) ?? id;
  const party = [peer?.domain_id, title].filter(Boolean).join(" · ");
  const subject = request?.request_key ?? request?.entry;
  return subject && subject !== title ? `${party} · ${subject}` : party;
}

const encodedRun = /[A-Za-z0-9+/_=-]{1024,}/g;
/**
 * A record can embed whole images; showing them freezes the page. Only such
 * encoded runs are shortened, since a signer has to read every written word.
 */
export function recordText(value: Row) {
  return JSON.stringify(
    value,
    (_key, field: unknown) =>
      typeof field === "string"
        ? field.replace(
            encodedRun,
            (run) =>
              `${run.slice(0, 64)}…（编码内容共 ${run.length} 字符，此处只显示开头）`,
          )
        : field,
    2,
  );
}

export type LinkedTicket = { row: RecordRow; incoming: boolean };
export function groupDelegations(rows?: Lists) {
  const byRoot = new Map<string, LinkedTicket[]>();
  const awaiting: LinkedTicket[] = [];
  for (const incoming of [true, false]) {
    for (const row of (incoming ? rows?.received : rows?.sent) ?? []) {
      // 'root' always belongs to the commissioning project. On the receiving
      // side, 'target_root' is assigned only after a local workflow starts.
      const root = incoming ? row.value.target_root : row.value.root;
      const ticket = { row, incoming };
      if (!root) awaiting.push(ticket);
      else {
        if (!byRoot.has(root)) byRoot.set(root, []);
        byRoot.get(root)!.push(ticket);
      }
    }
  }
  return { byRoot, awaiting };
}
