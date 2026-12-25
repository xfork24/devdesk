import { useCallback, useContext, useEffect, useRef, useState } from "react";
import { ConfigurationScope } from "./configuration-scope";
import {
  configurationIndexParams,
  getConfigurationSession,
} from "../sdk/configuration-client";
import { useCatalogGeneration } from "../sdk/template-catalog";
import { readCatalogPages } from "../sdk/catalog-pages";
import type { Row, Request } from "../sdk/rpc-types";
export const templateSourceLabel = (row?: Row) =>
  (
    ({
      default: "默认副本",
      modified: "已修改",
      custom: "自建",
      existing: "已有定义",
      archived: "来自重置前定义",
    }) as Record<string, string>
  )[row?.template_source?.origin as string] || "";
const configurationNames = new Intl.Collator("zh-CN", { sensitivity: "base" });
export function compareConfigurationRecords(
  left: { name?: string; id?: string; version?: number },
  right: { name?: string; id?: string; version?: number },
) {
  return (
    configurationNames.compare(
      left.name || left.id || "",
      right.name || right.id || "",
    ) ||
    (right.version || 0) - (left.version || 0) ||
    String(left.id).localeCompare(String(right.id))
  );
}
export function isPristineConfigurationDraft(draft: Row, empty: Row) {
  return JSON.stringify(draft) === JSON.stringify(empty);
}
/** Whether a draft is open for editing. A new record always is. A draft stored before there
 * was a view mode does not say, and counts as an edit when it differs from its record. */
export function isEditingDraft(draft: Row, record?: Row) {
  if (!draft.selected) return true;
  if (typeof draft.editing === "boolean") return draft.editing;
  return (
    !!record &&
    !isPristineConfigurationDraft(
      { ...draft, editing: undefined },
      { ...record, editing: undefined },
    )
  );
}
export function latest(records: Row[]) {
  const map = new Map<string, Row>();
  for (const r of records) {
    const key = `${r.type}:${r.definition_id}`;
    if (!map.has(key) || map.get(key)!.version < r.version) map.set(key, r);
  }
  return [...map.values()].sort(compareConfigurationRecords);
}
export function mergeConfigurationRecords(records: Row[], updates: Row[]) {
  // Updating a record's details must retain its position in the catalog.
  return [
    ...new Map([...records, ...updates].map((row) => [row.id, row])).values(),
  ];
}
export async function loadCatalog(
  request: Request,
  projectId?: string,
  includeArchived = false,
  kind?: string,
  includeHistory = false,
  signal?: AbortSignal,
) {
  return readCatalogPages<Row>(async (offset, generation) => {
    const page = await request(
      "query.configuration_index",
      configurationIndexParams(projectId, {
        archived: includeArchived,
        history: includeHistory,
        kind,
        offset,
        version: generation as string | undefined,
      }),
      { signal },
    );
    return {
      records: page.records.map(decodeConfigurationIndex),
      total: page.total,
      version: page.index_version,
    };
  }, signal);
}
export async function loadCatalogWithStandardHistory(
  request: Request,
  projectId?: string,
  includeArchived = false,
) {
  // Standards may pin an older revision even when the catalog lists newer heads.
  const [records, standards] = await Promise.all([
    loadCatalog(request, projectId, includeArchived),
    loadCatalog(request, projectId, true, "standard", true),
  ]);
  return mergeConfigurationRecords(records, standards);
}
export function decodeConfigurationIndex(row: Row): Row {
  if (!row.hash) return row; // Structural RPC fixtures and existing complete records retain their wire shape.
  return {
    ...row,
    definition_id: row.identity || row.id.replace(/:[1-9]\d*$/, ""),
    content_hash: row.hash,
    data: row.data || {},
    template_source: { origin: row.origin },
    template_archived: !!row.archived,
    _index: true,
  };
}
export async function loadConfigurationRecord(
  request: Request,
  row: Row,
  projectId?: string,
  signal?: AbortSignal,
): Promise<Row> {
  if (!row._index && row.data) return row;
  const result = await request(
    "query.configuration_records",
    { refs: [row.id], project_id: projectId, local: !!projectId },
    { signal },
  );
  const record = result.records.find((r: Row) => r.id === row.id);
  if (!record) throw new Error("配置修订已不可用");
  return record;
}
export async function loadIntegrationRecords(
  request: Request,
  projectId?: string,
) {
  return readCatalogPages<Row>(async (offset) => {
    const page = await request("query.integrations", {
      local: !!projectId,
      project_id: projectId,
      include_history: true,
      offset,
      limit: 100,
    });
    return {
      records: page.records.map((row: Row) => ({
        ...row,
        template_source: page.template_sources?.[row.id],
      })),
      total: page.total,
      version: page.catalog_generation,
    };
  });
}
export function useDraft<T>(key: string, initial: () => T) {
  const namespace = useContext(ConfigurationScope)?.storageNamespace;
  if (namespace) key = `${namespace}:${key}`;
  const generation = useCatalogGeneration();
  key = generation > 1 ? `${key}:catalog:${generation}` : key;
  const session = getConfigurationSession();
  try {
    const ownerKey = `${key}:dataset-owner`;
    const owner = localStorage.getItem(ownerKey);
    if (!owner) localStorage.setItem(ownerKey, session);
    else if (owner !== session) key = `${key}:dataset:${session}`;
  } catch {
    key = `${key}:dataset:${session}`;
  }
  const cache = useRef<Record<string, T>>({});
  const [value, rawSet] = useState<T>(() => {
    try {
      const saved = JSON.parse(localStorage.getItem(key) || "null");
      if (saved?.version === 3) {
        cache.current = saved.drafts || {};
        return saved.value;
      }
      if (saved?.version === 2) return saved.value;
    } catch {}
    return initial();
  });
  const setValue = useCallback((next: T | ((previous: T) => T)) => {
    rawSet((previous) => {
      const result =
        typeof next === "function" ? (next as (p: T) => T)(previous) : next;
      const before = (previous as Row).selected;
      const after = (result as Row).selected;
      if (before !== undefined && after !== undefined && before !== after) {
        cache.current[before || "new"] = previous;
        const cached = after ? cache.current[after] : undefined;
        return cached
          ? (result as Row).view
            ? { ...cached, view: (result as Row).view }
            : cached
          : result;
      }
      return result;
    });
  }, []);
  useEffect(() => {
    try {
      const selected = (value as Row).selected;
      if (selected !== undefined) cache.current[selected || "new"] = value;
      localStorage.setItem(
        key,
        JSON.stringify({ version: 3, value, drafts: cache.current }),
      );
    } catch {}
  }, [key, value]);
  return [value, setValue] as const;
}
export function readGroupTab(group: string, allowed: string[]) {
  const url = new URLSearchParams(location.search).get("config_tab");
  let stored: string | null = null;
  try {
    stored = localStorage.getItem(`devdesk:v2:tab:${group}`);
  } catch {}
  return allowed.includes(url || "")
    ? url!
    : allowed.includes(stored || "")
      ? stored!
      : allowed[0];
}
export function useGroupTab(group: string, allowed: string[]) {
  const namespace = useContext(ConfigurationScope)?.storageNamespace;
  if (namespace) group = `${namespace}:${group}`;
  const allowedKey = JSON.stringify(allowed);
  const read = useCallback(
    () => readGroupTab(group, JSON.parse(allowedKey) as string[]),
    [group, allowedKey],
  );
  const [tab, setTab] = useState(read);
  useEffect(() => {
    const pop = () => setTab(read());
    window.addEventListener("popstate", pop);
    return () => window.removeEventListener("popstate", pop);
  }, [read]);
  const choose = (value: string) => {
    setTab(value);
    const params = new URLSearchParams(location.search);
    params.set("config_tab", value);
    params.delete("config_object");
    params.delete("workflow_node");
    params.delete("workflow_port");
    params.delete("tool_ref");
    history.pushState(null, "", `?${params}`);
    try {
      localStorage.setItem(`devdesk:v2:tab:${group}`, value);
    } catch {}
  };
  return [tab, choose] as const;
}
// References are edited with payload fields, and written directly on the source envelope.
const sourceReferenceFields: Record<string, string[]> = {
  capability: [
    "harness_ref",
    "model_ref",
    "skills",
    "tools",
    "spec_refs",
    "role_refs",
  ],
  agent: ["role_ref", "capability_ref", "rsi_agent_ref"],
  delivery_type: ["spec_refs"],
  harness: ["model_providers", "model_catalog_ref"],
  standard: ["root_workflow_refs"],
};
export function sourceContent(record: Row): Row {
  return structuredClone({
    ...record.data,
    ...Object.fromEntries(
      (sourceReferenceFields[record.type] || [])
        .filter((key) => key in record)
        .map((key) => [key, record[key]]),
    ),
  });
}
export function sourcePayload(type: string, content: Row): Row {
  const data = { ...content };
  const refs: Row = {};
  for (const key of sourceReferenceFields[type] || []) {
    if (key in data) {
      if (key !== "role_refs" || data[key].length) refs[key] = data[key];
      delete data[key];
    }
  }
  return { ...refs, data };
}
