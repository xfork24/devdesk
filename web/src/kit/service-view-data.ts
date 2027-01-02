import { useEffect, useState } from "react";
import type { Request, Row } from "../sdk/rpc-types";

/** Keep the original filename and the file reference used by download/ack. */
export function serviceFileLabel(files: Row[], file: Row): string {
  const same = files.filter((entry) => entry.name === file.name);
  if (same.length < 2) return file.name;
  const versions = same.filter((entry) => entry.kind === file.kind);
  const stage =
    file.kind === "final"
      ? "正式稿"
      : file.kind === "input"
        ? "原件"
        : same.some((entry) => entry.kind === "final")
          ? "初稿"
          : "中间文件";
  const number =
    versions.length > 1
      ? ` ${versions.findIndex((entry) => entry.file_id === file.file_id) + 1}`
      : "";
  return `${stage}${number} · ${file.name}`;
}

/** What to call the files a service returned. Files its result lists only as evidence are a
 * receipt for the requesting system, not something a person asked for. */
export function deliveredFiles(item: Row): {
  title: string;
  receipt: boolean;
  files: Row[];
} {
  const files: Row[] = (item.files ?? []).filter(
    (file: Row) => file.kind === "final",
  );
  const evidence: unknown[] = item.result?.evidence_files ?? [];
  const receipt =
    files.length > 0 && files.every((file) => evidence.includes(file.file_id));
  return { title: receipt ? "交接回执" : "交付文件", receipt, files };
}

/** Whether the Host offers the operator to let a stopped request run on. */
export function canResume(item: Row): boolean {
  const actions: Row[] = item.handling?.actions ?? [];
  return actions.some(
    ({ action, method }) => action === "resume" && method === "service.resolve",
  );
}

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
export type Box = { x: number; y: number; w: number; h: number };
/** What the page knows about one cell ("<row>:<field>"). */
export type CellInfo = {
  confidence?: number;
  box?: Box;
  file?: number;
  flags: string[];
  pending: boolean;
  /** The service returned this cell without a confidence: nothing was read. */
  unread?: boolean;
};

/** Whether a cell is drawn for a person to look at. A cell nothing was read from
 * counts, as it does for the signed quality policy (`quality.py`). */
export const needsAttention = (cell?: CellInfo, threshold?: number) =>
  !!cell &&
  (cell.pending ||
    !!cell.unread ||
    cell.flags.length > 0 ||
    (threshold != null &&
      cell.confidence != null &&
      cell.confidence <= threshold));

/** The confidence a result states for one cell, or that it has none. */
export const statedConfidence = (cell: Row) =>
  cell.confidence == null
    ? { unread: true }
    : { confidence: Number(cell.confidence) };

const isObjectArray = (schema: Row | undefined) =>
  schema?.type === "array" && schema.items?.type === "object";
const isStringList = (schema: Row | undefined) =>
  schema?.type === "array" && schema.items?.type === "string";
export const percent = (value?: number) =>
  value == null || Number.isNaN(value) ? "" : `${Math.round(value * 100)}%`;
export const asBox = (value: unknown): Box | undefined => {
  const b = value as Row | undefined;
  return b &&
    [b.x, b.y, b.w, b.h].every((n) => typeof n === "number" && n >= 0 && n <= 1)
    ? { x: b.x, y: b.y, w: b.w, h: b.h }
    : undefined;
};

/** How a result is laid out: one table (an array of objects) with its
 * columns, the per-row lists that flag cells, an optional confidence list,
 * and the scalar fields the contract asks to show. */
export function resultLayout(
  output: Row | undefined,
  ui?: ServiceUi,
  result?: Row,
) {
  const props: Row = output?.properties ?? {};
  const hint = ui?.result ?? {};
  const arrays = Object.keys(props).filter((key) => isObjectArray(props[key]));
  // A name the output schema does not declare tells nothing, so the shape decides.
  const confidence =
    hint.confidence && hint.confidence in props
      ? hint.confidence
      : (arrays.find((key) => {
          const fields = props[key].items?.properties ?? {};
          return ["row", "field", "confidence"].every((name) => name in fields);
        }) ?? hint.confidence);
  // A response may include attachments and business rows in either order.
  // Prefer the columns referenced by cell metadata, unless the service
  // explicitly selected a table in its presentation contract.
  // The trial's page_layout.py follows the same rule: both are tested with
  // schemas/result-layout-cases.json.
  const tables = arrays.filter((key) => key !== confidence);
  const available = tables.filter(
    (key) => Array.isArray(result?.[key]) && result[key].length,
  );
  const candidates = available.length ? available : tables;
  const cells = confidence && result?.[confidence];
  const fields = new Set<string>();
  if (Array.isArray(cells)) {
    for (const cell of cells)
      if (typeof cell?.field === "string") fields.add(cell.field);
  }
  let table = hint.table;
  if (!table && hint.view !== "fields") {
    table = candidates.includes("rows") ? "rows" : candidates[0];
    let best = 0;
    for (const key of candidates) {
      const columns = Object.keys(props[key].items?.properties ?? {});
      const matches = columns.filter((column) => fields.has(column)).length;
      if (matches > best) {
        best = matches;
        table = key;
      }
    }
  }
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
    threshold: hint.threshold,
  };
}

/** The named fields shown as text. The table and its confidence are drawn by the
 * records board, also when the service lists them among its fields. */
export function plainFields(
  layout: ReturnType<typeof resultLayout>,
  result: Row,
): [string, string][] {
  return layout.fields
    .filter(
      (key: string) =>
        result[key] != null &&
        key !== layout.table &&
        key !== layout.confidence,
    )
    .map((key: string) => [
      key,
      typeof result[key] === "object"
        ? JSON.stringify(result[key])
        : String(result[key]),
    ]);
}

/** Inferred columns follow the OCR service's cell order. Preserve extra
 * business fields and explicit presentation hints. Do not duplicate the
 * row number or expose a list of pending field names as a data column. */
export function recordColumns(
  rows: Row[],
  inferred: string[],
  cells: Map<string, CellInfo>,
  explicit?: string[],
) {
  if (explicit) return explicit;
  const order = new Set<string>();
  for (const key of cells.keys()) {
    const field = key.match(/^\d+:(.+)$/)?.[1];
    if (field && inferred.includes(field)) order.add(field);
  }
  if (!order.size) return inferred;
  for (const field of inferred) {
    if (
      field === "row" &&
      (rows.every((v, i) => v?.row === i + 1) ||
        rows.every((v, i) => v?.row === i))
    )
      continue;
    if (
      field === "pending_fields" &&
      rows.every((v) => Array.isArray(v?.[field]))
    )
      continue;
    order.add(field);
  }
  return Array.from(order);
}

/** Keep wire keys intact when a service numbers its data from zero.
 * Display positions still count from one. Expand a values map only when
 * the row sequence and matching cell metadata identify the wire format. */
export function recordGrid(
  rows: Row[],
  inferred: string[],
  cells: Map<string, CellInfo>,
  explicit?: string[],
) {
  const zeroBased = rows.length > 0 && rows.every((v, i) => v?.row === i);
  const nested =
    rows.length > 0 &&
    rows.every(
      (v, i) =>
        v?.row === (zeroBased ? i : i + 1) &&
        v.values &&
        typeof v.values === "object" &&
        !Array.isArray(v.values),
    ) &&
    rows.some((v) =>
      Object.keys(v.values).some((field) => cells.has(`${v.row}:${field}`)),
    ) &&
    !explicit?.includes("values");
  const records = nested
    ? rows.map(({ values, ...metadata }) => ({
        ...Object.fromEntries(
          Object.entries(metadata).filter(
            ([k]) => !["file", "row"].includes(k) || explicit?.includes(k),
          ),
        ),
        ...values,
      }))
    : rows;
  const fields = nested
    ? Array.from(new Set(records.flatMap((r) => Object.keys(r))))
    : inferred;
  const columns = recordColumns(records, fields, cells, explicit);
  return { rows: records, columns, zeroBased };
}

/** Fetch just the selected file, even for rows beyond the first 64. Revoke
 * the blob when leaving the row. A normal poll keeps the same reference. */
export function useInputPreview(
  item: Row,
  request: Request,
  scope: Row,
  index: number,
) {
  const file = (item.files ?? []).filter((f: Row) => f.kind === "input")[index];
  const signature = file
    ? [scope.project_id, item.request_id, file.file_id, file.revision].join(":")
    : "";
  const [image, setImage] = useState<{ key: string; url: string }>();
  useEffect(() => {
    if (!signature) return;
    let live = true;
    let url: string | undefined;
    void request("bridge.service.preview", {
      ...scope,
      request_id: item.request_id,
      file_id: file.file_id,
      revision: file.revision,
    }).then(
      (preview) => {
        if (!live || !String(preview?.media_type ?? "").startsWith("image/"))
          return;
        url = URL.createObjectURL(
          new Blob([preview.bytes], { type: preview.media_type }),
        );
        setImage({ key: signature, url });
      },
      () => {
        if (live) setImage(undefined);
      },
    );
    return () => {
      live = false;
      if (url) URL.revokeObjectURL(url);
    };
    // The signature identifies the project, request, file and revision.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [signature]);
  return {
    name: file?.name,
    url: image?.key === signature ? image.url : undefined,
  };
}

/** The cells to confirm. A contract may name the list `cells`, which is also
 * where all cells go. When none of them carries a key and `keys` is there,
 * `keys` holds the cells to confirm. */
function pendingCells(data: Row | undefined, ui?: ServiceUi): Row[] {
  const named = data?.[ui?.interaction?.cells ?? "keys"];
  const list: Row[] = Array.isArray(named) ? named : [];
  const keyed = list.some((cell) => typeof cell?.key === "string");
  return !keyed && Array.isArray(data?.keys) ? data.keys : list;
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
  const pendingList = pendingCells(interaction.data, ui);
  const all: Row[] = Array.isArray(interaction.data?.cells)
    ? interaction.data.cells
    : [];
  const cells = new Map<string, CellInfo>();
  const at = (key: string) => {
    if (!cells.has(key)) cells.set(key, { flags: [], pending: false });
    return cells.get(key)!;
  };
  for (const c of [...all, ...pendingList]) {
    const key =
      typeof c?.key === "string"
        ? c.key
        : Number.isInteger(c?.row) && typeof c?.field === "string"
          ? `${c.row}:${c.field}`
          : undefined;
    if (!key) continue;
    const cell = at(key);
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
  const grid = recordGrid(
    rows,
    Array.from(new Set(rows.flatMap((row: Row) => Object.keys(row ?? {})))),
    cells,
    ui?.interaction?.columns,
  );
  return { answer, ...grid, prefill, cells };
}

/** A confirmation accepts the current reading. Send corrections only,
 * preserving explicit blanks and form fields without a known reading. */
export function recordCorrections(
  interaction: Row,
  review: NonNullable<ReturnType<typeof recordsReview>>,
  values: Record<string, string>,
  ui?: ServiceUi,
) {
  const spec = interaction.schema?.properties?.[review.answer];
  if (spec?.minProperties || spec?.required?.length) return values;
  const keys = pendingCells(interaction.data, ui);
  const readings = new Map(
    keys
      .filter((c) => c && typeof c.key === "string" && "current" in c)
      .map((c) => [c.key, String(c.current ?? "")]),
  );
  return Object.fromEntries(
    Object.entries(values).filter(
      ([key, value]) => readings.get(key) !== value,
    ),
  );
}
