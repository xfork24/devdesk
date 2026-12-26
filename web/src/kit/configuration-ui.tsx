import { displayText } from "../sdk/display-text";
import type { Row } from "../sdk/rpc-types";
import {
  ConfigurationScope,
  ConfigurationViewing,
} from "./configuration-scope";
import { configurationHref } from "./configuration-links";
import { ConfigurationLink } from "./ConfigurationLink";
import { CatalogSource } from "./catalog-source-context";
import { sourceOf } from "./catalog-source";
import {
  compareConfigurationRecords,
  loadCatalog,
} from "./configuration-state";
import { ActionSelect } from "../sdk/ActionFeedback";
import { deferPage } from "../sdk/deferred-page";
import {
  useEffect,
  useId,
  useRef,
  useState,
  useContext,
  useCallback,
  type ReactNode,
} from "react";

// Not React.lazy: once a Suspense placeholder shows, React keeps it for 300 ms
// however quickly the code arrives, and a domain page already holds this module.
const { Page: RenderMarkdown } = deferPage(() =>
  import("./MarkdownPreview").then((module) => module.default),
);

export function ConfigurationDisclosure({
  id,
  name,
  description,
  defaultOpen = false,
  children,
}: {
  id?: string;
  name: string;
  description?: string;
  defaultOpen?: boolean;
  children: ReactNode;
}) {
  // After mount, leave expansion to the browser so edits keep the row open.
  const [initiallyOpen] = useState(defaultOpen);
  return (
    <details
      id={id}
      className="configuration-disclosure"
      open={initiallyOpen}
      onInvalid={(event) => {
        event.currentTarget.open = true;
      }}
    >
      <summary>
        <span title={displayText(name)}>{displayText(name)}</span>
        {description && (
          <span title={displayText(description)}>
            {displayText(description)}
          </span>
        )}
      </summary>
      <div className="form-grid configuration-disclosure-fields">
        {children}
      </div>
    </details>
  );
}

/** The fields of one record. They answer only while it is being edited. */
export function ConfigurationFields({
  viewing,
  disabled = false,
  className = "form-grid",
  children,
}: {
  viewing: boolean;
  disabled?: boolean;
  className?: string;
  children: ReactNode;
}) {
  return (
    <ConfigurationViewing.Provider value={viewing}>
      <fieldset
        className={`${className} configuration-fields`}
        disabled={viewing || disabled}
      >
        {children}
      </fieldset>
    </ConfigurationViewing.Provider>
  );
}

/** What was chosen, without what could have been: a field shown while nothing is being edited. */
export function ChosenList({
  label,
  items,
}: {
  label: string;
  items: { key: string; name: string; href?: string }[];
}) {
  const id = useId();
  return (
    <div className="configuration-chosen">
      <span className="configuration-field-title" id={id}>
        {displayText(label)}
      </span>
      {items.length > 0 ? (
        <ul aria-labelledby={id}>
          {items.map(({ key, name, href }) => (
            <li key={key}>
              {name}
              <ConfigurationLink href={href} label={`查看 ${name}`} />
            </li>
          ))}
        </ul>
      ) : (
        <p>未选择</p>
      )}
    </div>
  );
}

type RevisionSelectProps = {
  emptyLabel?: string;
  catalogHistory?: boolean;
  label: string;
  records: Row[];
  accepts?: (row: Row) => boolean;
  historyKind?: string;
  required?: boolean;
  showReferenceLinks?: boolean;
  /** Name each option's source, where the selector is itself the list of records. */
  tagged?: boolean;
} & (
  | { multiple: true; value: string[]; onChange: (value: string[]) => void }
  | { multiple?: false; value: string; onChange: (value: string) => void }
);
export function RevisionSelect(props: RevisionSelectProps) {
  const {
    label,
    records,
    accepts,
    historyKind,
    value,
    multiple = false,
    required = false,
    showReferenceLinks = true,
    tagged = false,
  } = props;
  const viewing = useContext(ConfigurationViewing) && multiple;
  const scope = useContext(ConfigurationScope);
  const source = useContext(CatalogSource);
  const family =
    props.catalogHistory === false
      ? undefined
      : (historyKind ?? records[0]?.type);
  const [focused, setFocused] = useState(false);
  const [history, setHistory] = useState<Row[]>([]);
  const [historyError, setHistoryError] = useState("");
  const historyOwner = useRef({
    active: true,
    loaded: false,
    ticket: 0,
    controller: undefined as AbortController | undefined,
  });
  useEffect(() => {
    const owner = {
      active: true,
      loaded: false,
      ticket: 0,
      controller: undefined as AbortController | undefined,
    };
    historyOwner.current = owner;
    setHistory([]);
    setHistoryError("");
    return () => {
      owner.active = false;
      owner.controller?.abort();
    };
  }, [scope?.request, scope?.projectId, family]);
  const loadHistory = useCallback(async () => {
    if (
      !scope ||
      !family ||
      historyOwner.current.loaded ||
      historyOwner.current.controller
    )
      return;
    const owner = historyOwner.current;
    const controller = new AbortController();
    owner.controller = controller;
    const ticket = ++owner.ticket;
    try {
      const rows = await loadCatalog(
        (method, params, options) =>
          scope.request(method, params, {
            ...options,
            signal: controller.signal,
          }),
        scope.projectId,
        records.some((r) => r.archived || r.template_archived),
        family,
        true,
      );
      if (owner.active && ticket === owner.ticket) {
        owner.loaded = true;
        setHistory(rows);
      }
    } catch (error) {
      if (
        owner.active &&
        !controller.signal.aborted &&
        (!(error instanceof Error) || error.name !== "AbortError")
      )
        setHistoryError(String(error));
    } finally {
      owner.controller = undefined;
    }
  }, [scope, records, family]);
  const ids = Array.isArray(value) ? value : [value];
  const options = [
    ...new Map([...history, ...records].map((row) => [row.id, row])).values(),
  ]
    .filter((row) => !accepts || accepts(row))
    .sort(compareConfigurationRecords);
  const hasUnresolvedId = ids.some(
    (id) => id && !options.some((row) => row.id === id),
  );
  useEffect(() => {
    if (focused || hasUnresolvedId) void loadHistory();
  }, [focused, hasUnresolvedId, loadHistory]);
  const selectValue = multiple
    ? ids.filter((id) => options.some((row) => row.id === id))
    : options.some((row) => row.id === value)
      ? value
      : "";
  if (viewing)
    return (
      <ChosenList
        label={label}
        items={ids.filter(Boolean).map((id) => {
          const row = options.find((row) => row.id === id);
          return row
            ? {
                key: id,
                name: `${displayText(row.name)} · v${displayText(row.version)}`,
                href: configurationHref(row, scope?.projectId),
              }
            : { key: id, name: displayText(id) };
        })}
      />
    );
  return (
    <label>
      <span className="configuration-field-title">
        <span>{displayText(label)}</span>
        {showReferenceLinks && (
          <span className="configuration-reference-links">
            {ids.filter(Boolean).map((id) => {
              const row = options.find((row) => row.id === id);
              if (!row) return null;
              return (
                <ConfigurationLink
                  key={id}
                  href={configurationHref(row, scope?.projectId)}
                  label={`查看 ${row.name}${row.version ? ` · v${row.version}` : ""}`}
                />
              );
            })}
          </span>
        )}
      </span>
      <ActionSelect
        aria-label={displayText(label)}
        multiple={multiple}
        required={required}
        value={selectValue}
        onFocus={() => setFocused(true)}
        onBlur={() => setFocused(false)}
        onChange={(e) => {
          if (props.multiple) {
            props.onChange(
              Array.from(e.target.selectedOptions, (o) => o.value),
            );
          } else {
            props.onChange(e.target.value);
          }
        }}
      >
        {!multiple && <option value="">{props.emptyLabel ?? "请选择"}</option>}
        {options.map((r) => (
          <option key={r.id} value={r.id}>
            {displayText(r.name)} · v{displayText(r.version)}
            {displayText(r.scope?.startsWith("project:") ? " · 项目" : "")}
            {tagged && source ? ` · ${sourceOf(r, source).label}` : ""}
          </option>
        ))}
      </ActionSelect>
      {historyError && <span role="alert">{displayText(historyError)}</span>}
    </label>
  );
}
export function MarkdownPreview({
  text,
  trailing,
  remarkPlugins,
}: {
  text: string;
  trailing?: ReactNode;
  remarkPlugins?: import("unified").PluggableList;
}) {
  return (
    <div className="markdown-preview" aria-label="内容预览">
      <RenderMarkdown
        text={text}
        trailing={trailing}
        remarkPlugins={remarkPlugins}
      />
    </div>
  );
}

export function MarkdownField({
  label,
  value,
  onChange,
  readOnly = false,
  disabled = false,
  maxLength,
  required = false,
  rows = 10,
}: {
  label: string;
  value: string;
  onChange: (value: string) => void;
  readOnly?: boolean;
  disabled?: boolean;
  maxLength?: number;
  required?: boolean;
  rows?: number;
}) {
  const [editing, setEditing] = useState(false);
  const field = useRef<HTMLDivElement>(null);
  const outsidePointer = useRef(false);
  const id = useId();
  useEffect(() => {
    if (!editing) return;
    const pointerDown = (event: PointerEvent) => {
      outsidePointer.current = !field.current?.contains(event.target as Node);
    };
    const finishClick = () => {
      if (outsidePointer.current) {
        outsidePointer.current = false;
        setEditing(false);
      }
    };
    // Let the outside control handle its click before changing the editor's height.
    document.addEventListener("pointerdown", pointerDown, true);
    document.addEventListener("click", finishClick);
    document.addEventListener("pointercancel", finishClick);
    return () => {
      outsidePointer.current = false;
      document.removeEventListener("pointerdown", pointerDown, true);
      document.removeEventListener("click", finishClick);
      document.removeEventListener("pointercancel", finishClick);
    };
  }, [editing]);
  return (
    <div
      ref={field}
      className="markdown-field full-width"
      role="group"
      aria-label={displayText(label)}
      aria-disabled={disabled || undefined}
      onBlur={(event) => {
        if (
          !outsidePointer.current &&
          !event.currentTarget.contains(event.relatedTarget as Node | null)
        )
          setEditing(false);
      }}
    >
      <div className="markdown-field-heading">
        {editing && !readOnly && !disabled ? (
          <label htmlFor={id}>{displayText(label)}</label>
        ) : (
          <span>{displayText(label)}</span>
        )}
      </div>
      {editing && !readOnly && !disabled ? (
        <textarea
          id={id}
          aria-label={displayText(label)}
          autoFocus
          required={required}
          maxLength={maxLength}
          rows={rows}
          value={value}
          onChange={(event) => onChange(event.target.value)}
        />
      ) : readOnly || disabled ? (
        value.trim() ? (
          <MarkdownPreview text={value} />
        ) : (
          <p className="markdown-empty">暂无内容</p>
        )
      ) : (
        <div
          className="markdown-editor-preview"
          role="button"
          tabIndex={0}
          aria-label={displayText(label)}
          onClick={(event) => {
            event.preventDefault();
            setEditing(true);
          }}
          onKeyDown={(event) => {
            if (event.key === "Enter" || event.key === " ") {
              event.preventDefault();
              setEditing(true);
            }
          }}
        >
          {value.trim() ? (
            <MarkdownPreview text={value} />
          ) : (
            <p className="muted">点击填写内容</p>
          )}
        </div>
      )}
    </div>
  );
}
