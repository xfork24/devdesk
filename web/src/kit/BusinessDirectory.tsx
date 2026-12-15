import { useId, type KeyboardEvent, type ReactNode } from "react";
import { useDomain } from "../sdk/context";
import "./business-directory.css";

export type BusinessDirectoryProps = {
  title: string;
  receiver: string;
  overviewLabel: string;
  businesses: ReadonlyArray<{
    id: string;
    label: string;
    workflowRefs?: string[];
  }>;
  current?: string;
  select: (id?: string) => void;
  children: ReactNode;
  before?: ReactNode;
  descriptions?: Readonly<Record<string, string>>;
  workflowLabels?: Readonly<Record<string, string>>;
};

export function BusinessDirectory({
  title,
  receiver,
  overviewLabel,
  businesses,
  current,
  select,
  children,
  before,
  descriptions,
  workflowLabels,
}: BusinessDirectoryProps) {
  const domain = useDomain();
  const uid = useId();
  const target = domain.receivers?.find((r) => r.id === receiver);
  const tabs = [{ id: undefined, label: overviewLabel }, ...businesses];
  function move(event: KeyboardEvent<HTMLButtonElement>, index: number) {
    const next: Record<string, number> = {
      ArrowLeft: (index + tabs.length - 1) % tabs.length,
      ArrowRight: (index + 1) % tabs.length,
      Home: 0,
      End: tabs.length - 1,
    };
    if (!Object.hasOwn(next, event.key)) return;
    event.preventDefault();
    const position = next[event.key];
    event.currentTarget.parentElement
      ?.querySelectorAll("button")
      [position]?.focus();
    select(tabs[position].id);
  }
  return (
    <div className="business-directory">
      <header className="business-directory-head">
        <h2>{title}</h2>
        <button
          type="button"
          className="business-add"
          disabled={!target || !domain.openReceiver}
          onClick={() => target && domain.openReceiver?.(target.id)}
        >
          <span aria-hidden="true">+ </span>添加新业务
        </button>
      </header>
      {(!target || !domain.openReceiver) && (
        <p className="business-receiver-note">
          请在领域管理中启用领域接入包后添加新业务。
        </p>
      )}
      <div className="business-tabs" role="tablist" aria-label="已接入业务">
        {tabs.map(({ id, label }, i) => (
          <button
            key={id ?? "business-overview"}
            type="button"
            role="tab"
            id={uid + "-tab-" + (id ?? "")}
            aria-selected={current === id}
            aria-controls={uid + "-panel"}
            tabIndex={current === id ? 0 : -1}
            onClick={() => select(id)}
            onKeyDown={(e) => move(e, i)}
          >
            {label}
          </button>
        ))}
      </div>
      <div
        role="tabpanel"
        id={uid + "-panel"}
        aria-labelledby={uid + "-tab-" + (current ?? "")}
      >
        {before}
        {!current && (
          <section className="business-overview">
            <h2>
              已接入业务<span>{businesses.length}</span>
            </h2>
            {businesses.map(({ id, label, workflowRefs = [] }) => (
              <article key={id} className="business-entry">
                <div className="business-card-copy">
                  <h3>{label}</h3>
                  {descriptions && Object.hasOwn(descriptions, id) && (
                    <p>{descriptions[id]}</p>
                  )}
                  {workflowRefs.length > 0 && (
                    <ul aria-label={label + "的流程"}>
                      {workflowRefs.map((ref) => (
                        <li key={ref} title={ref}>
                          {workflowLabels?.[ref.split(":")[0]] ?? ref}
                        </li>
                      ))}
                    </ul>
                  )}
                </div>
                <button
                  type="button"
                  onClick={() => select(id)}
                  aria-label={"进入" + label}
                >
                  进入业务<span aria-hidden="true"> →</span>
                </button>
              </article>
            ))}
          </section>
        )}
        {children}
      </div>
    </div>
  );
}
