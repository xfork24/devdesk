// The agent list: roles that open onto their harness and model combinations.
import { useEffect, useRef, useState, type ReactNode } from "react";
import { ActionButton } from "../sdk/ActionFeedback";
import { displayText } from "../sdk/display-text";
import type { Row } from "../sdk/rpc-types";
import { agentGroups } from "./agent-groups";
import { SourceBadge } from "./catalog-filter";
import { useCatalogFilter } from "./catalog-source-context";
import { ConfigurationListHeader } from "./ConfigurationList";

type Props = {
  /** The whole catalog, to name roles, harnesses and models. */
  records: Row[];
  agents: Row[];
  selectedId?: string;
  onSelect: (record: Row) => void | Promise<void>;
  ready?: boolean;
  autoSelectFirst?: boolean;
  newAction?: { label: string; onClick: () => void; selected: boolean };
  actions?: ReactNode;
};

// An agent keeps its identity across revisions, so saving a linked one keeps it open.
const identityOf = (id: string | null) => id?.replace(/:[1-9]\d*$/, "") ?? null;

export function AgentTree({
  records,
  agents,
  selectedId,
  onSelect,
  ready = true,
  autoSelectFirst = true,
  newAction,
  actions,
}: Props) {
  const initialized = useRef(false);
  const [query, setQuery] = useState("");
  // A link to an agent opens its role; otherwise every role starts closed.
  const [linked] = useState(() =>
    identityOf(new URLSearchParams(location.search).get("config_object")),
  );
  // The groups a person opened or closed.
  const [toggled, setToggled] = useState<Record<string, boolean>>({});
  const { tagOf, kept, bar } = useCatalogFilter(agents);
  const tokens = query.trim().toLowerCase().split(/\s+/).filter(Boolean);
  const groups = agentGroups(records, kept)
    .map((group) => ({
      ...group,
      agents: group.agents.filter(({ record, label }) => {
        const tag = tagOf(record);
        const haystack = [
          group.name,
          label,
          record.name,
          tag?.label,
          tag?.title,
        ]
          .filter(Boolean)
          .join(" ")
          .toLowerCase();
        return tokens.every((token) => haystack.includes(token));
      }),
    }))
    .filter((group) => group.agents.length);
  const first = groups[0]?.agents[0]?.record;
  useEffect(() => {
    if (initialized.current || !ready || !first) return;
    initialized.current = true;
    if (autoSelectFirst && !selectedId) void onSelect(first);
  }, [ready, autoSelectFirst, selectedId, first, onSelect]);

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
        newAction={newAction}
        actions={actions}
        bar={bar}
      />
      {groups.map((group) => {
        const key = group.key || "unassigned";
        const holdsLink = group.agents.some(
          ({ record }) => identityOf(record.id) === linked,
        );
        const open = tokens.length > 0 || (toggled[key] ?? holdsLink);
        return (
          <section className="configuration-group" key={key}>
            <button
              type="button"
              className="configuration-group-toggle"
              aria-expanded={open}
              onClick={() =>
                setToggled((previous) => ({ ...previous, [key]: !open }))
              }
            >
              <strong>{displayText(group.name)}</strong>
              <span>{group.agents.length}</span>
              <SourceBadge tag={group.role && tagOf(group.role)} />
            </button>
            {open &&
              group.agents.map(({ record, label }) => (
                <ActionButton
                  type="button"
                  key={record.id}
                  title={record.name}
                  aria-pressed={selectedId === record.id}
                  className={selectedId === record.id ? "selected" : ""}
                  onClick={() => {
                    void onSelect(record);
                  }}
                >
                  <strong>{displayText(label)}</strong>
                  <span>
                    {displayText(`v${record.version}`)}
                    {record.scope &&
                      ` · ${displayText(record.scope === "global" ? "Global" : "项目")}`}
                  </span>
                  <SourceBadge tag={tagOf(record)} />
                </ActionButton>
              ))}
          </section>
        );
      })}
      {ready && agents.length > 0 && !groups.length && (
        <p className="muted configuration-list-empty">没有匹配的配置项。</p>
      )}
    </div>
  );
}
