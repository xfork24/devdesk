import { Search } from "lucide-react";
import { useEffect, useRef, useState, type ReactNode } from "react";
import { displayText } from "../sdk/display-text";
import { ActionButton } from "../sdk/ActionFeedback";
import { compareConfigurationRecords } from "./configuration-state";
import { SourceBadge } from "./catalog-filter";
import { useCatalogFilter } from "./catalog-source-context";
import type { SourceTag } from "./catalog-source";
import type { Row } from "../sdk/rpc-types";

type Props = {
  records: Row[];
  selectedId?: string;
  onSelect: (record: Row) => void | Promise<void>;
  ready?: boolean;
  autoSelectFirst?: boolean;
  disabled?: boolean;
  newAction?: { label: string; onClick: () => void; selected: boolean };
  actions?: ReactNode;
  description?: (row: Row) => ReactNode;
  rowActions?: (row: Row) => ReactNode;
  emptyMessage?: string;
  filterLabel?: string;
  filterPlaceholder?: string;
};

function matchesConfigurationQuery(
  row: Row,
  tokens: string[],
  tag?: SourceTag,
) {
  if (!tokens.length) return true;
  const haystack = [
    tag?.label,
    tag?.title,
    row.name,
    row.data?.qualified_name,
    row.data?.model,
    row.data?.provider,
    row.data?.harness_provider,
    row.id,
  ]
    .filter(
      (part): part is string => typeof part === "string" && part.length > 0,
    )
    .join(" ")
    .toLowerCase();
  return tokens.every((token) => haystack.includes(token));
}

/** Search, the new-entry action and the source filter above a catalog list. */
export function ConfigurationListHeader({
  query,
  onQuery,
  filterLabel = "搜索列表",
  filterPlaceholder = "搜索…",
  newAction,
  actions,
  disabled = false,
  bar,
}: Pick<
  Props,
  "newAction" | "actions" | "disabled" | "filterLabel" | "filterPlaceholder"
> & {
  query: string;
  onQuery: (value: string) => void;
  bar?: ReactNode;
}) {
  return (
    <div className="configuration-list-header">
      <div className="configuration-list-search">
        <Search aria-hidden="true" />
        <input
          type="search"
          value={query}
          placeholder={filterPlaceholder}
          aria-label={displayText(filterLabel)}
          autoComplete="off"
          spellCheck={false}
          onChange={(event) => onQuery(event.target.value)}
        />
      </div>
      {newAction && (
        <ActionButton
          type="button"
          className={
            newAction.selected ? "new-resource selected" : "new-resource"
          }
          aria-pressed={newAction.selected}
          disabled={disabled}
          onClick={newAction.onClick}
        >
          {displayText(newAction.label)}
        </ActionButton>
      )}
      {actions}
      {bar}
    </div>
  );
}

export function ConfigurationList({
  records,
  selectedId,
  onSelect,
  ready = true,
  autoSelectFirst = true,
  disabled = false,
  newAction,
  actions,
  rowActions,
  description,
  emptyMessage,
  filterLabel = "搜索列表",
  filterPlaceholder = "搜索…",
}: Props) {
  const initialized = useRef(false);
  const [query, setQuery] = useState("");
  const rows = [...records].sort(compareConfigurationRecords);
  const { tagOf, kept, bar } = useCatalogFilter(rows);
  const tokens = query.trim().toLowerCase().split(/\s+/).filter(Boolean);
  const visible = tokens.length
    ? kept.filter((row) => matchesConfigurationQuery(row, tokens, tagOf(row)))
    : kept;
  useEffect(() => {
    if (initialized.current || !ready) return;
    initialized.current = true;
    if (autoSelectFirst && !selectedId && kept[0]) void onSelect(kept[0]);
  }, [ready, autoSelectFirst, selectedId, kept, onSelect]);

  return (
    <div
      className="configuration-list"
      onClickCapture={(event) => {
        if (event.target instanceof Element && event.target.closest("button"))
          initialized.current = true;
      }}
    >
      <ConfigurationListHeader
        query={query}
        onQuery={setQuery}
        filterLabel={filterLabel}
        filterPlaceholder={filterPlaceholder}
        newAction={newAction}
        actions={actions}
        disabled={disabled}
        bar={bar}
      />
      {visible.map((row) => {
        const action = rowActions?.(row);
        const selection = (
          <ActionButton
            type="button"
            key={row.id}
            disabled={disabled}
            aria-pressed={selectedId === row.id}
            className={selectedId === row.id ? "selected" : ""}
            onClick={() => {
              void onSelect(row);
            }}
          >
            <strong>{displayText(row.name)}</strong>
            <span>
              {displayText(
                row.type === "workflow_draft" ? "草稿" : `v${row.version}`,
              )}
              {row.scope &&
                ` · ${displayText(row.scope === "global" ? "Global" : "项目")}`}
            </span>
            {description?.(row)}
            <SourceBadge tag={tagOf(row)} />
          </ActionButton>
        );
        return action ? (
          <div className="configuration-list-row" key={row.id}>
            {selection}
            {action}
          </div>
        ) : (
          selection
        );
      })}
      {ready && rows.length > 0 && !visible.length && (
        <p className="muted configuration-list-empty">没有匹配的配置项。</p>
      )}
      {ready && !rows.length && emptyMessage && (
        <p>{displayText(emptyMessage)}</p>
      )}
    </div>
  );
}
