import {
  useId,
  useLayoutEffect,
  useRef,
  useState,
  type ReactNode,
} from "react";
import { Boxes, ChevronDown, LayoutDashboard, PackageOpen } from "lucide-react";
import { ActionButton } from "../sdk/ActionFeedback";
import { domainTitle, type DomainView } from "./workbench-domain";

/** Package management and, below it, every loaded package in one group. The
 * group starts closed. It opens when the person goes to a package, or follows
 * a link to one, because the package's own menu is inside it. */
export function DomainSwitcher({
  domains,
  activeId,
  landing,
  returnToOverview,
  management,
  onManagement,
  onSelect,
  domainNavigation,
}: {
  domains: DomainView[];
  activeId?: string;
  /** The first page was opened without naming a package. */
  landing: boolean;
  returnToOverview: boolean;
  management: boolean;
  onManagement: () => void;
  onSelect: (domain: DomainView) => void;
  domainNavigation: ReactNode;
}) {
  const [open, setOpen] = useState(false);
  const [query, setQuery] = useState("");
  const [collapsedId, setCollapsedId] = useState<string>();
  const [packagesOpen, setPackagesOpen] = useState(false);
  // The package last shown: undefined before the first one, "" after leaving it.
  const [shown, setShown] = useState<string>();
  if (activeId ? activeId !== shown : shown) {
    setShown(activeId ?? "");
    if (activeId && (shown !== undefined || !landing)) setPackagesOpen(true);
  }
  const packagesId = useId();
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
  const matching = domains.filter(
    ({ id, title }) =>
      id.toLowerCase().includes(needle) ||
      !!title?.toLowerCase().includes(needle),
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
              if (active && !returnToOverview)
                setCollapsedId(expanded ? domain.id : undefined);
              else activate(domain);
            }}
          >
            <LayoutDashboard size={18} aria-hidden="true" />
            <span>{domainTitle(domain)}</span>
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
      {domains.length > 0 && (
        <ActionButton
          className={activeId && !packagesOpen ? "nav active" : "nav"}
          aria-expanded={packagesOpen}
          aria-controls={packagesId}
          onClick={() => setPackagesOpen(!packagesOpen)}
        >
          <Boxes size={18} aria-hidden="true" />
          <span>已加载领域包</span>
          <ChevronDown
            className="domain-sidebar-chevron"
            size={16}
            aria-hidden="true"
          />
        </ActionButton>
      )}
      <div id={packagesId} className="loaded-packages" hidden={!packagesOpen}>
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
                          {domainTitle(domain)}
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
        {choices(domains)}
      </div>
    </nav>
  );
}
