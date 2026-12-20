import { useEffect, useState } from "react";
import type { Request, Row } from "../sdk/rpc-types";

/** Optional presentation hints a service may carry in its contract
 * (`services[].ui`). Data only: they choose among the platform's standard
 * views and never contain code. Every hint may be left out; the page then
 * infers the same views from the schemas. */
export type ServiceUi = {
  fields?: Record<
    string,
    { label?: string; order?: number; widget?: string; hidden?: boolean }
  >;
  files?: { label?: string; accept?: string[] };
  result?: {
    view?: "table" | "fields" | "raw";
    table?: string;
    columns?: string[];
    labels?: Record<string, string>;
    /** Scalar result fields worth showing; none are shown otherwise. */
    fields?: string[];
    confidence?: string;
    flags?: Record<string, string>;
    threshold?: number;
  };
  interaction?: {
    view?: "records" | "form";
    rows?: string;
    cells?: string;
    columns?: string[];
  };
  slots?: Record<string, { contribution: string }>;
};

/** A region of a source image, as fractions of its width and height. */
type Box = { x: number; y: number; w: number; h: number };
/** What the page knows about one cell ("<row>:<field>"). */
type CellInfo = {
  confidence?: number;
  box?: Box;
  file?: number;
  flags: string[];
  pending: boolean;
};

const isObjectArray = (schema: Row | undefined) =>
  schema?.type === "array" && schema.items?.type === "object";
const isStringList = (schema: Row | undefined) =>
  schema?.type === "array" && schema.items?.type === "string";
const percent = (value?: number) =>
  value == null || Number.isNaN(value) ? "" : `${Math.round(value * 100)}%`;
const asBox = (value: unknown): Box | undefined => {
  const b = value as Row | undefined;
  return b &&
    [b.x, b.y, b.w, b.h].every((n) => typeof n === "number" && n >= 0 && n <= 1)
    ? { x: b.x, y: b.y, w: b.w, h: b.h }
    : undefined;
};

/** How a result is laid out: one table (an array of objects) with its
 * columns, the per-row lists that flag cells, an optional confidence list,
 * and the scalar fields the contract asks to show. */
export function resultLayout(output: Row | undefined, ui?: ServiceUi) {
  const props: Row = output?.properties ?? {};
  const hint = ui?.result ?? {};
  const confidence =
    hint.confidence ??
    Object.keys(props).find(
      (key) =>
        isObjectArray(props[key]) &&
        "confidence" in (props[key].items?.properties ?? {}),
    );
  const table =
    hint.table ??
    Object.keys(props).find(
      (key) => isObjectArray(props[key]) && key !== confidence,
    );
  const item: Row = (table && props[table]?.items?.properties) ?? {};
  const flags = Object.keys(item).filter((key) => isStringList(item[key]));
  const columns =
    hint.columns ?? Object.keys(item).filter((key) => !flags.includes(key));
  return {
    table,
    columns,
    flags,
    confidence,
    fields: hint.fields ?? [],
    labels: hint.labels ?? {},
    flagLabels: hint.flags ?? {},
    threshold: hint.threshold ?? 0.9,
  };
}

/** The request's input files as previewable images, cached per file so a
 * refresh neither downloads them again nor invalidates a shown image. */
const previews = new Map<string, Promise<string | undefined>>();
export function useInputPreviews(item: Row, request: Request, scope: Row) {
  const inputs: Row[] = (item.files ?? []).filter(
    (file: Row) => file.kind === "input",
  );
  const keys = inputs.map(
    (file) => `${item.request_id}:${file.file_id}:${file.revision}`,
  );
  const [urls, setUrls] = useState<(string | undefined)[]>([]);
  const signature = keys.join("|");
  useEffect(() => {
    let live = true;
    void Promise.all(
      inputs.slice(0, 64).map((file, i) => {
        const key = keys[i];
        if (!previews.has(key))
          previews.set(
            key,
            request("bridge.service.preview", {
              ...scope,
              request_id: item.request_id,
              file_id: file.file_id,
              revision: file.revision,
            }).then(
              (preview) =>
                String(preview?.media_type ?? "").startsWith("image/")
                  ? URL.createObjectURL(
                      new Blob([preview.bytes], { type: preview.media_type }),
                    )
                  : undefined,
              () => {
                previews.delete(key);
                return undefined;
              },
            ),
          );
        return previews.get(key)!;
      }),
    ).then((found) => live && setUrls(found));
    return () => {
      live = false;
    };
    // The signature names exactly these files and revisions.
  }, [signature]);
  return { urls, names: inputs.map((file) => String(file.name ?? "")) };
}

/** An image with its regions drawn on top: each box shows its confidence;
 * boxes needing attention are red, the selected one is emphasised. */
function BoxedImage({
  url,
  name,
  boxes,
  active,
  onPick,
}: {
  url?: string;
  name: string;
  boxes: { key: string; box: Box; label: string; attention: boolean }[];
  active?: string;
  onPick: (key: string) => void;
}) {
  if (!url) return <p role="status">正在载入 {name}…</p>;
  return (
    <figure style={{ margin: 0 }}>
      <div style={{ position: "relative", display: "inline-block" }}>
        <img
          src={url}
          alt={name}
          style={{ display: "block", maxWidth: "100%", maxHeight: 560 }}
        />
        {boxes.map(({ key, box, label, attention }) => (
          <button
            type="button"
            key={key}
            title={`${key} ${label}`}
            onClick={() => onPick(key)}
            style={{
              position: "absolute",
              left: `${box.x * 100}%`,
              top: `${box.y * 100}%`,
              width: `${box.w * 100}%`,
              height: `${box.h * 100}%`,
              border: `${key === active ? 3 : 2}px solid ${attention ? "#d93025" : "#1e8e3e"}`,
              background:
                key === active ? "rgba(217,48,37,0.12)" : "transparent",
              padding: 0,
              cursor: "pointer",
            }}
          >
            <span
              style={{
                position: "absolute",
                top: -18,
                left: 0,
                fontSize: 11,
                padding: "0 3px",
                color: "#fff",
                background: attention ? "#d93025" : "#1e8e3e",
                whiteSpace: "nowrap",
              }}
            >
              {label}
            </span>
          </button>
        ))}
      </div>
      <figcaption>{name}</figcaption>
    </figure>
  );
}

/** One board for extracted records, used while reviewing and after delivery:
 * the selected row's source image with its boxes, and the table of values.
 * Only pending cells are editable (while reviewing); others are read only. */
function RecordsBoard({
  rows,
  columns,
  cells,
  images,
  names,
  labels,
  threshold,
  values,
  onChange,
}: {
  rows: Row[];
  columns: string[];
  cells: Map<string, CellInfo>;
  images: (string | undefined)[];
  names: string[];
  labels: Record<string, string>;
  threshold: number;
  values?: Record<string, string>;
  onChange?: (key: string, value: string) => void;
}) {
  const firstPending =
    rows.findIndex((_, i) =>
      columns.some((c) => cells.get(`${i + 1}:${c}`)?.pending),
    ) + 1 || 1;
  const [row, setRow] = useState(firstPending);
  const [active, setActive] = useState<string>();
  const attention = (cell?: CellInfo) =>
    !!cell &&
    (cell.pending ||
      cell.flags.length > 0 ||
      (cell.confidence != null && cell.confidence <= threshold));
  const fileOf = (r: number) => {
    const first = columns
      .map((c) => cells.get(`${r}:${c}`)?.file)
      .find((f) => f != null);
    return first ?? r - 1;
  };
  const file = fileOf(row);
  const boxes = columns.flatMap((c) => {
    const key = `${row}:${c}`;
    const cell = cells.get(key);
    return cell?.box
      ? [
          {
            key,
            box: cell.box,
            label: `${labels[c] ?? c} ${percent(cell.confidence)}`.trim(),
            attention: attention(cell),
          },
        ]
      : [];
  });
  return (
    <div
      style={{
        display: "flex",
        gap: 16,
        alignItems: "flex-start",
        flexWrap: "wrap",
      }}
    >
      {images.length > 0 && (
        <div style={{ flex: "0 0 420px", maxWidth: "100%" }}>
          <BoxedImage
            url={images[file]}
            name={names[file] ?? `第 ${row} 行`}
            boxes={boxes}
            active={active}
            onPick={setActive}
          />
        </div>
      )}
      <div style={{ flex: "1 1 0", minWidth: 320, overflowX: "auto" }}>
        <table>
          <thead>
            <tr>
              <th>#</th>
              {columns.map((c) => (
                <th key={c}>{labels[c] ?? c}</th>
              ))}
            </tr>
          </thead>
          <tbody>
            {rows.map((record, i) => {
              const r = i + 1;
              return (
                <tr
                  key={r}
                  onClick={() => setRow(r)}
                  style={{
                    cursor: "pointer",
                    outline: r === row ? "2px solid #8ab4f8" : undefined,
                  }}
                >
                  <td>{r}</td>
                  {columns.map((c) => {
                    const key = `${r}:${c}`;
                    const cell = cells.get(key);
                    const editing = !!(values && onChange && cell?.pending);
                    return (
                      <td
                        key={c}
                        onClick={() => {
                          setRow(r);
                          setActive(key);
                        }}
                        title={[
                          ...(cell?.flags ?? []),
                          cell?.confidence != null
                            ? "置信度 " + percent(cell.confidence)
                            : "",
                        ]
                          .filter(Boolean)
                          .join(" · ")}
                        style={
                          attention(cell)
                            ? { background: "#fdecea" }
                            : undefined
                        }
                      >
                        {editing ? (
                          <input
                            aria-label={`第 ${r} 行 ${labels[c] ?? c}`}
                            value={values![key] ?? ""}
                            placeholder="请填写"
                            onFocus={() => {
                              setRow(r);
                              setActive(key);
                            }}
                            onChange={(event) =>
                              onChange!(key, event.target.value)
                            }
                          />
                        ) : (
                          String(record[c] ?? "")
                        )}
                        {cell?.confidence != null && (
                          <small> {percent(cell.confidence)}</small>
                        )}
                      </td>
                    );
                  })}
                </tr>
              );
            })}
          </tbody>
        </table>
      </div>
    </div>
  );
}

/** A completed (or partial) result: the records board (read only) when the
 * result has a table, and only the scalar fields the contract names. */
export function ResultView({
  item,
  output,
  ui,
  request,
  scope,
}: {
  item: Row;
  output?: Row;
  ui?: ServiceUi;
  request: Request;
  scope: Row;
}) {
  const result: Row = item.result;
  const layout = resultLayout(output, ui);
  const previews = useInputPreviews(item, request, scope);
  if (ui?.result?.view === "raw" || !result || typeof result !== "object")
    return <pre>{JSON.stringify(result, null, 2)}</pre>;
  const rows: Row[] = (layout.table && result[layout.table]) || [];
  const cells = new Map<string, CellInfo>();
  const at = (key: string) => {
    if (!cells.has(key)) cells.set(key, { flags: [], pending: false });
    return cells.get(key)!;
  };
  rows.forEach((row, i) => {
    for (const flag of layout.flags)
      for (const field of row[flag] ?? [])
        at(`${i + 1}:${field}`).flags.push(layout.flagLabels[flag] ?? flag);
  });
  for (const c of (layout.confidence && result[layout.confidence]) || [])
    if (c.row != null && c.field != null) {
      const cell = at(`${c.row}:${c.field}`);
      cell.confidence = Number(c.confidence);
      cell.box = asBox(c.box);
      if (typeof c.file === "number") cell.file = c.file;
    }
  return (
    <section aria-label="结果">
      {layout.fields
        .filter((key) => result[key] != null)
        .map((key) => (
          <p key={key}>
            {layout.labels[key] ?? key}：{String(result[key])}
          </p>
        ))}
      {rows.length > 0 ? (
        <RecordsBoard
          rows={rows}
          columns={layout.columns}
          cells={cells}
          images={previews.urls}
          names={previews.names}
          labels={layout.labels}
          threshold={layout.threshold}
        />
      ) : (
        !layout.fields.length && <pre>{JSON.stringify(result, null, 2)}</pre>
      )}
    </section>
  );
}

/** Whether an interaction is a review of extracted records: its answer is a
 * map of text values and its data carries the rows being reviewed. */
export function recordsReview(interaction: Row, ui?: ServiceUi) {
  if (ui?.interaction?.view === "form") return undefined;
  const props: Row = interaction?.schema?.properties ?? {};
  const answer = Object.keys(props).find(
    (key) =>
      props[key]?.type === "object" &&
      !props[key].properties &&
      props[key].additionalProperties?.type === "string",
  );
  const rows = interaction?.data?.[ui?.interaction?.rows ?? "rows"];
  if (!answer || !Array.isArray(rows)) return undefined;
  const pendingList: Row[] = Array.isArray(
    interaction.data?.[ui?.interaction?.cells ?? "keys"],
  )
    ? interaction.data[ui?.interaction?.cells ?? "keys"]
    : [];
  const all: Row[] = Array.isArray(interaction.data?.cells)
    ? interaction.data.cells
    : [];
  const cells = new Map<string, CellInfo>();
  const at = (key: string) => {
    if (!cells.has(key)) cells.set(key, { flags: [], pending: false });
    return cells.get(key)!;
  };
  for (const c of [...all, ...pendingList])
    if (typeof c.key === "string") {
      const cell = at(c.key);
      if (c.confidence != null) cell.confidence = Number(c.confidence);
      cell.box = asBox(c.box) ?? cell.box;
      if (typeof c.file === "number") cell.file = c.file;
    }
  const prefill: Record<string, string> = {
    ...Object.fromEntries(
      pendingList
        .filter((c) => typeof c.key === "string")
        .map((c) => [c.key, String(c.current ?? "")]),
    ),
    ...(interaction.data?.prefill?.[answer] ?? {}),
  };
  for (const key of Object.keys(prefill)) at(key).pending = true;
  const columns: string[] =
    ui?.interaction?.columns ??
    Array.from(new Set(rows.flatMap((row: Row) => Object.keys(row ?? {}))));
  return { answer, rows: rows as Row[], columns, prefill, cells };
}

/** Review in place: the records board with only the cells needing a person
 * editable and prefilled; confirming sends `{[answer]: {"<row>:<field>":
 * value}}`, exactly the signed answer schema. */
export function RecordsReview({
  item,
  ui,
  busy,
  request,
  scope,
  labels,
  submit,
}: {
  item: Row;
  ui?: ServiceUi;
  busy: boolean;
  request: Request;
  scope: Row;
  labels: Record<string, string>;
  submit: (payload: Row) => Promise<void>;
}) {
  const interaction: Row = item.interaction;
  const review = recordsReview(interaction, ui)!;
  const [values, setValues] = useState<Record<string, string>>(review.prefill);
  const [error, setError] = useState("");
  const [attempt] = useState(() => crypto.randomUUID());
  const previews = useInputPreviews(item, request, scope);
  const pending = Object.keys(review.prefill).length;
  return (
    <form
      onSubmit={async (event) => {
        event.preventDefault();
        const action = (
          event.nativeEvent as SubmitEvent
        ).submitter?.getAttribute("value");
        setError("");
        try {
          await submit({
            interaction_id: interaction.interaction_id,
            revision: interaction.revision,
            action,
            command_id: attempt + "-" + action,
            answer: { [review.answer]: values },
            sha256: interaction.data?.sha256,
          });
        } catch (e) {
          setError(String(e));
        }
      }}
    >
      <p role="status">
        {pending
          ? `有 ${pending} 个值需要确认，请在表格中核对或修改后确认。`
          : "所有值已自动接纳。"}
      </p>
      <RecordsBoard
        rows={review.rows}
        columns={review.columns}
        cells={review.cells}
        images={previews.urls}
        names={previews.names}
        labels={labels}
        threshold={ui?.result?.threshold ?? 0.9}
        values={values}
        onChange={(key, value) => setValues({ ...values, [key]: value })}
      />
      {error && <p role="alert">{error}</p>}
      <div className="actions">
        {(interaction.actions ?? []).map((action: string) => (
          <button type="submit" key={action} value={action} disabled={busy}>
            {action === "confirm" ? "确认" : action}
          </button>
        ))}
      </div>
    </form>
  );
}
