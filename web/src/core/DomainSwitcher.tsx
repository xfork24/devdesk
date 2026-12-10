import {
  useId,
  useLayoutEffect,
  useRef,
  useState,
  type ReactNode,
} from "react";
import { ChevronDown, LayoutDashboard, PackageOpen } from "lucide-react";
import { ActionButton } from "../sdk/ActionFeedback";
import type { DomainView } from "./workbench-domain";

export function DomainSwitcher({
  domains,
  activeId,
  management,
  onManagement,
  onSelect,
  domainNavigation,
}: {
  domains: DomainView[];
  activeId?: string;
  management: boolean;
  onManagement: () => void;
  onSelect: (domain: DomainView) => void;
  domainNavigation: ReactNode;
}) {
  const [open, setOpen] = useState(false);
  const [query, setQuery] = useState("");
  const [collapsedId, setCollapsedId] = useState<string>();
  const optionsId = useId();
  const navigationId = useId();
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
  const activate = (domain: DomainView) => {
    setCollapsedId(undefined);
    onSelect(domain);
  };
  const choices = (entries: DomainView[]) =>
    entries.map((domain) => {
      const active = activeId === domain.id;
      const expanded = active && collapsedId !== domain.id;
      return (
        <div className="domain-sidebar-group" key={domain.id}>
          <ActionButton
            className={active ? "nav active" : "nav"}
            aria-expanded={expanded}
            aria-controls={active ? navigationId : undefined}
            onClick={() => {
              if (active) setCollapsedId(expanded ? domain.id : undefined);
              else activate(domain);
            }}
          >
            <LayoutDashboard size={18} aria-hidden="true" />
            <span>{domain.id}</span>
            <ChevronDown
              className="domain-sidebar-chevron"
              size={16}
              aria-hidden="true"
            />
          </ActionButton>
          {active && (
            <div
              id={navigationId}
              className="domain-sidebar-children"
              hidden={!expanded}
            >
              {domainNavigation}
            </div>
          )}
        </div>
      );
    });
  return (
    <nav className="domain-sidebar" aria-label="工作台管理">
      <ActionButton
        className={management ? "nav active" : "nav"}
        aria-current={management ? "page" : undefined}
        onClick={onManagement}
      >
        <PackageOpen size={18} aria-hidden="true" /> 领域管理
      </ActionButton>
      {domains.length > 4 && (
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
                    {matching.map((domain) => (
                      <ActionButton
                        className="nav"
                        key={domain.id}
                        onClick={() => {
                          close();
                          activate(domain);
                        }}
                      >
                        {domain.id}
                      </ActionButton>
                    ))}
                  </div>
                ) : (
                  <p role="status">没有匹配的领域。</p>
                )}
              </>
            )}
          </div>
        </div>
      )}
      {choices(
        domains.length > 4
          ? domains.filter(({ id }) => id === activeId)
          : domains,
      )}
    </nav>
  );
}
