// Small pieces every cluster page uses: a list of facts, what became of a command, and a
// confirmation that keeps the focus until it is answered.
import {
  useEffect,
  useId,
  useRef,
  type FormEvent,
  type ReactNode,
} from "react";
import type { Command } from "./command";
import type { Live, Snapshot } from "./live";
import type { Transport } from "./transport";
import { errorText, moment } from "./wording";

export type Session = {
  transport: Transport;
  actor: { principal: string; role: string; expires_at?: number | null };
  live: Live;
};

export type Fact = [string, ReactNode];

/** Facts without a value are left out. */
export function Facts({ items }: { items: Fact[] }) {
  const known = items.filter(
    ([, value]) => value !== undefined && value !== null && value !== "",
  );
  return (
    <dl className="cluster-facts">
      {known.map(([name, value]) => (
        <div key={name}>
          <dt>{name}</dt>
          <dd>{value}</dd>
        </div>
      ))}
    </dl>
  );
}

export function Moment({ at }: { at: unknown }) {
  if (typeof at !== "number" || at <= 0) return <>—</>;
  return <time dateTime={new Date(at).toISOString()}>{moment(at)}</time>;
}

export function Json({ title, value }: { title: string; value: unknown }) {
  if (value === undefined || value === null) return null;
  return (
    <details>
      <summary>{title}</summary>
      <pre tabIndex={0}>{JSON.stringify(value, null, 2)}</pre>
    </details>
  );
}

/** Loading, empty and failed reads. What was read before stays, and says that it is old. */
export function Reading<T>({
  snapshot,
  empty,
  children,
}: {
  snapshot: Snapshot<T>;
  empty?: ReactNode | false;
  children: (data: T) => ReactNode;
}) {
  const { data, code, loading, reload } = snapshot;
  return (
    <div aria-busy={loading}>
      {code && (
        <p role="alert">
          {data === undefined ? "读取失败" : "刷新失败，下面是之前的内容"}：
          {errorText(code)}{" "}
          <button type="button" onClick={reload} disabled={loading}>
            重新读取
          </button>
        </p>
      )}
      {data === undefined && !code && <p role="status">正在读取…</p>}
      {data !== undefined && (empty || children(data))}
    </div>
  );
}

/** What became of the last command. An unknown outcome is neither a success nor an error. */
export function Outcome({ command }: { command: Command }) {
  const { state, repeat, dismiss } = command;
  const { phase, label } = state;
  const bar = useRef<HTMLDivElement>(null);
  useEffect(() => {
    // The card a person has just decided about goes away, and the focus with it.
    if (phase === "sending" || phase === "idle") return;
    const lost =
      !document.activeElement || document.activeElement === document.body;
    if (lost) bar.current?.focus();
  }, [phase]);
  if (phase === "idle") return null;
  if (phase === "sending")
    return (
      <div className="cluster-outcome" role="status" ref={bar} tabIndex={-1}>
        正在提交{label ? `：${label}` : ""}…
      </div>
    );
  if (phase === "done")
    return (
      <div
        className="cluster-outcome"
        data-tone="done"
        role="status"
        ref={bar}
        tabIndex={-1}
      >
        <span>
          <strong>已生效</strong> {state.message}
        </span>
        <button type="button" onClick={dismiss}>
          知道了
        </button>
      </div>
    );
  const text = errorText(state.code ?? "");
  if (phase === "refused")
    return (
      <div
        className="cluster-outcome"
        data-tone="stopped"
        role="alert"
        ref={bar}
        tabIndex={-1}
      >
        <span>
          <strong>没有生效</strong> {label ? `${label}：` : ""}
          {text}
        </span>
        <button type="button" onClick={dismiss}>
          知道了
        </button>
      </div>
    );
  return (
    <div
      className="cluster-outcome"
      data-tone="attention"
      role="alert"
      ref={bar}
      tabIndex={-1}
    >
      <span>
        <strong>{phase === "unknown" ? "结果未知" : "暂时没有受理"}</strong>{" "}
        {label ? `${label}：` : ""}
        {phase === "unknown"
          ? "没有收到确定的答复，可能已经生效。再次提交用的是同一次操作的编号，已经生效时只会返回原来的结果。"
          : text}
      </span>
      <button type="button" className="primary" onClick={repeat}>
        再次提交同一操作
      </button>
      {phase === "not_applied" && (
        <button type="button" onClick={dismiss}>
          放弃
        </button>
      )}
    </div>
  );
}

/** Asks once more before something happens outside. Escape and “返回” leave everything as is. */
export function Confirm({
  title,
  action,
  danger,
  disabled,
  close,
  submit,
  children,
}: {
  title: string;
  action: string;
  danger?: boolean;
  disabled?: boolean;
  close: () => void;
  submit: (form: FormData) => void;
  children: ReactNode;
}) {
  const dialog = useRef<HTMLDialogElement>(null);
  const heading = useId();
  useEffect(() => {
    const shown = dialog.current;
    const before = document.activeElement;
    shown?.showModal();
    return () => {
      shown?.close();
      if (before instanceof HTMLElement && before.isConnected) before.focus();
    };
  }, []);
  return (
    <dialog
      ref={dialog}
      className="cluster-confirm"
      aria-labelledby={heading}
      onCancel={(event) => {
        event.preventDefault();
        close();
      }}
    >
      <form
        onSubmit={(event: FormEvent<HTMLFormElement>) => {
          event.preventDefault();
          submit(new FormData(event.currentTarget));
        }}
      >
        <h2 id={heading}>{title}</h2>
        {children}
        <div className="actions">
          <button type="button" onClick={close}>
            返回
          </button>
          <button
            type="submit"
            className={danger ? "danger" : "primary"}
            disabled={disabled}
          >
            {action}
          </button>
        </div>
      </form>
    </dialog>
  );
}

/** One line of text as the ledger stores it: at most 256 bytes, which is 85 Chinese characters. */
const TEXT_BYTES = 256;
function fits(value: string) {
  if (!value.trim()) return "请填写这一项";
  return new TextEncoder().encode(value.trim()).length > TEXT_BYTES
    ? "太长了，最多 256 字节（约 85 个汉字）"
    : "";
}
export function Words({
  name,
  label,
  hint,
}: {
  name: string;
  label: string;
  hint?: string;
}) {
  const note = useId();
  return (
    <label>
      {label}
      <input
        name={name}
        required
        onInput={(event) =>
          event.currentTarget.setCustomValidity(fits(event.currentTarget.value))
        }
        autoComplete="off"
        aria-describedby={hint ? note : undefined}
      />
      {hint && <small id={note}>{hint}</small>}
    </label>
  );
}
