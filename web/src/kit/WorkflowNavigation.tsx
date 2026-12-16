import { useLayoutEffect, useRef, type ReactNode } from "react";
import { ActionButton, ActionSelect } from "../sdk/ActionFeedback";
import { displayText } from "../sdk/display-text";

type Work = { id: string; name?: string; title?: string };

/** The caller owns the list, current selection and browser history. */
export function WorkflowPicker({
  label,
  placeholder,
  value,
  current,
  items,
  onSelect,
  children,
}: {
  label: string;
  placeholder: string;
  value: string;
  current?: Work;
  items: Work[];
  onSelect: (id: string) => void;
  children?: ReactNode;
}) {
  return (
    <div className="wf-picker">
      <label>
        {label}
        <ActionSelect
          aria-label={label}
          value={value}
          onChange={(event) => onSelect(event.target.value)}
        >
          <option value="">{placeholder}</option>
          {current && !items.some((x) => x.id === current.id) && (
            <option value={current.id}>
              {displayText(current.title || current.name)}
            </option>
          )}
          {items.map((item) => (
            <option key={item.id} value={item.id}>
              {displayText(item.title || item.name)}
            </option>
          ))}
        </ActionSelect>
      </label>
      {children}
    </div>
  );
}

export function WorkflowTabs<T extends string>({
  tabs,
  value,
  onSelect,
  panel,
  reveal,
}: {
  tabs: readonly (readonly [T, string])[];
  value: string;
  onSelect: (key: T) => void;
  panel?: string;
  reveal?: string;
}) {
  const bar = useRef<HTMLDivElement>(null);
  useLayoutEffect(() => {
    if (
      reveal !== undefined &&
      bar.current &&
      bar.current.getBoundingClientRect().top < 0
    )
      bar.current.scrollIntoView({ block: "start" });
  }, [value, reveal]);
  return (
    <div className="wf-tabs" role="tablist" aria-label="执行详情" ref={bar}>
      {tabs.map(([key, label], index) => (
        <ActionButton
          key={key}
          type="button"
          role="tab"
          tabIndex={value === key ? 0 : -1}
          aria-selected={value === key}
          aria-controls={panel}
          onKeyDown={(event) => {
            const next =
              event.key === "ArrowRight"
                ? (index + 1) % tabs.length
                : event.key === "ArrowLeft"
                  ? (index + tabs.length - 1) % tabs.length
                  : event.key === "Home"
                    ? 0
                    : event.key === "End"
                      ? tabs.length - 1
                      : undefined;
            if (next === undefined) return;
            event.preventDefault();
            bar.current
              ?.querySelectorAll<HTMLButtonElement>('[role="tab"]')
              [next]?.focus();
            onSelect(tabs[next][0]);
          }}
          onClick={() => onSelect(key)}
        >
          {displayText(label)}
        </ActionButton>
      ))}
    </div>
  );
}
