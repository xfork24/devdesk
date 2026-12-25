import { useState, type ReactNode } from "react";
import "./manager-page.css";

/** The layout every package's manager page shares: where the work stands, what waits for the
 * person, and everything else folded away under a line that says what is inside. */
export type ManagerTone = "active" | "attention" | "done" | "stopped";

export interface ManagerStage {
  name: string;
  done?: boolean;
  current?: boolean;
}

interface SummaryProps {
  /** The accessible name of the region. */
  label: string;
  title: ReactNode;
  status?: ReactNode;
  tone?: ManagerTone;
  note?: ReactNode;
  stages?: ManagerStage[];
  /** Finished steps out of all, drawn as a bar where there are no stages. */
  progress?: { label: string; done: number; total: number };
  actions?: ReactNode;
  children?: ReactNode;
}

export function ManagerSummary({
  label,
  title,
  status,
  tone = "active",
  note,
  stages,
  progress,
  actions,
  children,
}: SummaryProps) {
  return (
    <section className="manager-summary" data-tone={tone} aria-label={label}>
      <div className="manager-summary-head">
        <h3>{title}</h3>
        {status && <span className="manager-badge">{status}</span>}
        {actions && <div className="manager-links">{actions}</div>}
      </div>
      {note && <p className="manager-note">{note}</p>}
      {progress && progress.total > 0 && (
        <progress
          aria-label={progress.label}
          value={progress.done}
          max={progress.total}
        />
      )}
      {stages && stages.length > 0 && (
        <ol className="manager-stages">
          {stages.map((stage, index) => (
            <li
              key={index}
              data-state={
                stage.done ? "done" : stage.current ? "current" : "ahead"
              }
              aria-current={stage.current ? "step" : undefined}
            >
              <span aria-hidden="true">{stage.done ? "✓" : index + 1}</span>
              <div>
                {stage.name}
                <small>
                  {stage.done
                    ? "已完成"
                    : stage.current
                      ? "当前阶段"
                      : "未开始"}
                </small>
              </div>
            </li>
          ))}
        </ol>
      )}
      {children}
    </section>
  );
}

/** What only the person can do. It is the one part of the page that stands out. */
export function ManagerTodo({
  title = "需要您处理",
  children,
}: {
  title?: string;
  children: ReactNode;
}) {
  return (
    <section className="manager-todo" aria-label={title}>
      <h3>{title}</h3>
      {children}
    </section>
  );
}

/** One folded part of the page. `note` says what is inside without opening it. */
export function ManagerSection({
  title,
  note,
  open = false,
  children,
}: {
  title: string;
  note?: ReactNode;
  open?: boolean;
  children: ReactNode;
}) {
  // A part that begins to matter opens itself; closing it stays the person's choice.
  const [wanted, setWanted] = useState(open);
  const [shown, setShown] = useState(open);
  if (wanted !== open) {
    setWanted(open);
    if (open) setShown(true);
  }
  return (
    <details
      className="manager-section"
      open={shown}
      onToggle={(event) => setShown(event.currentTarget.open)}
    >
      <summary>
        <strong>{title}</strong>
        {note && <span>{note}</span>}
      </summary>
      <div className="manager-section-body">{children}</div>
    </details>
  );
}

/** Files, one per line, with what can be done with each at its end. */
export function ManagerFiles({
  files,
}: {
  files: { id: string; name: string; actions: ReactNode }[];
}) {
  return (
    <ul className="manager-files">
      {files.map((file) => (
        <li key={file.id}>
          <span>{file.name}</span>
          <div className="manager-links">{file.actions}</div>
        </li>
      ))}
    </ul>
  );
}
