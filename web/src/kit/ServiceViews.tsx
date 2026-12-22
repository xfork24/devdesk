import { useRef, useState } from "react";
import type { Request, Row } from "../sdk/rpc-types";
import {
  asBox,
  percent,
  recordCorrections,
  recordsReview,
  resultLayout,
  useInputPreview,
  recordGrid,
  type Box,
  type CellInfo,
  type ServiceUi,
} from "./service-view-data";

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
            aria-label={label}
            key={key}
            title={`${key} ${label}`}
            onClick={() => onPick(key)}
            style={{
              position: "absolute",
              minHeight: 0,
              minWidth: 0,
              borderRadius: 2,
              boxSizing: "border-box",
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
                top: "50%",
                transform: "translateY(-50%)",
                ...(box.x + box.w / 2 > 0.5
                  ? { right: "calc(100% + 4px)" }
                  : { left: "calc(100% + 4px)" }),
                lineHeight: "13px",
                borderRadius: 3,
                fontVariantNumeric: "tabular-nums",
                fontSize: 11,
                padding: "0 3px",
                color: "#fff",
                background: attention ? "#d93025" : "#1e8e3e",
                whiteSpace: "nowrap",
              }}
            >
              {label.match(/\d+%$/)?.[0] ?? "待核"}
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
  zeroBased,
  columns,
  cells,
  item,
  request,
  scope,
  labels,
  threshold,
  values,
  onChange,
}: {
  rows: Row[];
  zeroBased: boolean;
  columns: string[];
  cells: Map<string, CellInfo>;
  item: Row;
  request: Request;
  scope: Row;
  labels: Record<string, string>;
  threshold?: number;
  values?: Record<string, string>;
  onChange?: (key: string, value: string) => void;
}) {
  const keyOf = (r: number, c: string) => `${zeroBased ? r - 1 : r}:${c}`;
  const firstPending =
    rows.findIndex((_, i) =>
      columns.some((c) => cells.get(keyOf(i + 1, c))?.pending),
    ) + 1 || 1;
  const [row, setRow] = useState(firstPending);
  const [active, setActive] = useState<string>();
  const attention = (cell?: CellInfo) =>
    !!cell &&
    (cell.pending ||
      cell.flags.length > 0 ||
      (threshold != null &&
        cell.confidence != null &&
        cell.confidence <= threshold));
  const fileOf = (r: number) => {
    const first = columns
      .map((c) => cells.get(keyOf(r, c))?.file)
      .find((f) => f != null);
    return first ?? r - 1;
  };
  const file = fileOf(row);
  const preview = useInputPreview(item, request, scope, file);
  const tableRef = useRef<HTMLTableElement>(null);
  const pick = (key: string) => {
    setActive(key);
    const cell = tableRef.current?.querySelector<HTMLElement>(
      `[data-cell="${CSS.escape(key)}"]`,
    );
    cell?.scrollIntoView({ block: "nearest", inline: "nearest" });
    cell?.querySelector("input")?.focus({ preventScroll: true });
  };
  const boxes = columns.flatMap((c) => {
    const key = keyOf(row, c);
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
  const renderCell = (record: Row, r: number, c: string) => {
    const key = keyOf(r, c);
    const cell = cells.get(key);
    const editing = !!(values && onChange && cell?.pending);
    return (
      <td
        key={c}
        data-cell={key}
        onClick={() => {
          setRow(r);
          setActive(key);
        }}
        title={[
          ...(cell?.flags ?? []),
          cell?.confidence != null ? "置信度 " + percent(cell.confidence) : "",
        ]
          .filter(Boolean)
          .join(" · ")}
        style={{
          padding: "5px 8px",
          borderBottom: "1px solid #dfe5ed",
          background: attention(cell) ? "#fdecea" : undefined,
          boxShadow: active === key ? "inset 0 0 0 2px #4285c5" : undefined,
        }}
      >
        {editing ? (
          <input
            aria-label={`第 ${r} 行 ${labels[c] ?? c}`}
            value={values![key] ?? ""}
            placeholder="留空待复核"
            style={{ maxWidth: "100%", width: "9.5em", padding: "6px 8px" }}
            onFocus={() => {
              setRow(r);
              setActive(key);
            }}
            onChange={(event) => onChange!(key, event.target.value)}
          />
        ) : (
          String(record[c] ?? "")
        )}
        {cell?.flags.map((flag) => (
          <small key={flag} style={{ marginInlineStart: 8, color: "#a02b1b" }}>
            {flag}
          </small>
        ))}
        {cell?.confidence != null && (
          <small
            style={{
              marginInlineStart: 8,
              whiteSpace: "nowrap",
              color: attention(cell) ? "#a02b1b" : "#12652d",
            }}
          >
            {percent(cell.confidence)}
          </small>
        )}
      </td>
    );
  };
  const vertical = rows.length === 1 && boxes.length > 0;
  const heading = (c: string) => labels[c] ?? c.replaceAll("_", " ");
  return (
    <div
      style={{
        display: "flex",
        gap: 16,
        alignItems: "flex-start",
        flexWrap: "wrap",
      }}
    >
      {preview.name && (
        <div style={{ flex: "0 0 420px", maxWidth: "100%" }}>
          <BoxedImage
            url={preview.url}
            name={preview.name}
            boxes={boxes}
            active={active}
            onPick={pick}
          />
        </div>
      )}
      <div style={{ flex: "1 1 340px", minWidth: 0, overflowX: "auto" }}>
        {vertical ? (
          <table
            ref={tableRef}
            style={{
              width: "100%",
              borderCollapse: "collapse",
              textAlign: "left",
            }}
          >
            <thead>
              <tr>
                <th style={{ padding: 8 }}>字段</th>
                <th style={{ padding: 8 }}>识别值与置信度</th>
              </tr>
            </thead>
            <tbody>
              {columns.map((c) => (
                <tr key={c}>
                  <th
                    scope="row"
                    style={{
                      padding: "8px",
                      fontWeight: 500,
                      borderBottom: "1px solid #dfe5ed",
                    }}
                  >
                    {heading(c)}
                  </th>
                  {renderCell(rows[0], 1, c)}
                </tr>
              ))}
            </tbody>
          </table>
        ) : (
          <table ref={tableRef}>
            <thead>
              <tr>
                <th>#</th>
                {columns.map((c) => (
                  <th key={c} style={{ padding: "4px 8px" }}>
                    {heading(c)}
                  </th>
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
                      return renderCell(record, r, c);
                    })}
                  </tr>
                );
              })}
            </tbody>
          </table>
        )}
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
  const layout = resultLayout(output, ui, result);
  if (ui?.result?.view === "raw" || !result || typeof result !== "object")
    return <pre>{JSON.stringify(result, null, 2)}</pre>;
  const rows: Row[] = (layout.table && result[layout.table]) || [];
  const cells = new Map<string, CellInfo>();
  const at = (key: string) => {
    if (!cells.has(key)) cells.set(key, { flags: [], pending: false });
    return cells.get(key)!;
  };
  for (const c of (layout.confidence && result[layout.confidence]) || [])
    if (c.row != null && c.field != null) {
      const cell = at(`${c.row}:${c.field}`);
      if (c.confidence != null) cell.confidence = Number(c.confidence);
      cell.box = asBox(c.box);
      if (typeof c.file === "number") cell.file = c.file;
    }
  const base = rows.every((v, i) => v?.row === i) ? 0 : 1;
  rows.forEach((row, i) => {
    for (const flag of layout.flags)
      for (const field of row[flag] ?? [])
        at(`${i + base}:${field}`).flags.push(layout.flagLabels[flag] ?? flag);
  });
  if (Array.isArray(result.pending)) {
    for (const mark of result.pending) {
      if (Number.isInteger(mark?.row) && typeof mark?.field === "string")
        at(`${mark.row}:${mark.field}`).flags.push(
          layout.flagLabels.pending ?? "待人工复核",
        );
    }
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
          {...recordGrid(rows, layout.columns, cells, ui?.result?.columns)}
          cells={cells}
          item={item}
          request={request}
          scope={scope}
          labels={layout.labels}
          threshold={layout.threshold}
        />
      ) : (
        !layout.fields.length && <pre>{JSON.stringify(result, null, 2)}</pre>
      )}
    </section>
  );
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
            answer: {
              [review.answer]: recordCorrections(
                interaction,
                review,
                values,
                ui,
              ),
            },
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
        zeroBased={review.zeroBased}
        columns={review.columns}
        cells={review.cells}
        item={item}
        request={request}
        scope={scope}
        labels={labels}
        threshold={ui?.result?.threshold}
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
