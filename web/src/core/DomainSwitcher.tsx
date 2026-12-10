import { useId, useLayoutEffect, useRef, useState } from "react";
import { LayoutDashboard, PackageOpen } from "lucide-react";
import { ActionButton } from "../sdk/ActionFeedback";
import type { DomainView } from "./workbench-domain";

export function DomainSwitcher({
  domains,
  activeId,
  management,
  onManagement,
  onSelect,
}: {
  domains: DomainView[];
  activeId?: string;
  management: boolean;
  onManagement: () => void;
  onSelect: (domain: DomainView) => void;
}) {
  const [open, setOpen] = useState(false);
  const [query, setQuery] = useState("");
  const optionsId = useId();
  const trigger = useRef<HTMLButtonElement>(null);
  const search = useRef<HTMLInputElement>(null);
  useLayoutEffect(() => {
    if (open) search.current?.focus();
  }, [open]);
  const close = () => {
    setOpen(false);
    setQuery("");
    trigger.current?.focus();
  };
  const needle = query.trim().toLowerCase();
  const matching = domains.filter(({ id }) =>
    id.toLowerCase().includes(needle),
  );
  const choices = (entries: DomainView[]) =>
    entries.map((domain) => (
      <ActionButton
        key={domain.id}
        className={activeId === domain.id ? "nav active" : "nav"}
        aria-current={activeId === domain.id ? "page" : undefined}
        onClick={() => {
          close();
          onSelect(domain);
        }}
      >
        <LayoutDashboard size={18} aria-hidden="true" /> {domain.id}
      </ActionButton>
    ));
  return (
    <nav aria-label="工作台管理">
      <ActionButton
        className={management ? "nav active" : "nav"}
        aria-current={management ? "page" : undefined}
        onClick={onManagement}
      >
        <PackageOpen size={18} aria-hidden="true" /> 领域管理
      </ActionButton>
      {domains.length > 4 ? (
        <div
          className="domain-switcher"
          onKeyDown={(event) => {
            if (open && event.key === "Escape") {
              event.preventDefault();
              close();
            }
          }}
        >
          <ActionButton
            ref={trigger}
            className="nav"
            aria-label="切换领域"
            aria-expanded={open}
            aria-controls={optionsId}
            onClick={() => (open ? close() : setOpen(true))}
          >
            <LayoutDashboard size={18} aria-hidden="true" />
            {activeId ? `${activeId} · ` : ""}已激活 {domains.length} 个领域
          </ActionButton>
          <div
            id={optionsId}
            className="domain-switcher-options"
            hidden={!open}
          >
            {open && (
              <>
                <label>
                  搜索领域
                  <input
                    ref={search}
                    type="search"
                    value={query}
                    onChange={(event) => setQuery(event.currentTarget.value)}
                  />
                </label>
                {matching.length ? (
                  <div className="domain-switcher-list">
                    {choices(matching)}
                  </div>
                ) : (
                  <p role="status">没有匹配的领域。</p>
                )}
              </>
            )}
          </div>
        </div>
      ) : domains.length > 1 ? (
        choices(domains)
      ) : null}
    </nav>
  );
}
