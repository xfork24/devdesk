import { ImageViewport } from "./ImageViewport";
import { useState } from "react";
import "./material-review.css";

export interface MaterialReviewField {
  key: string;
  label: string;
  value: string;
  candidate?: string;
  status?: "pending" | "confirmed" | "blank" | "automatic";
  /** Normalized coordinates in the displayed source, top-left origin. */
  rect?: readonly [number, number, number, number];
  confidence?: number;
  confidenceSource?: string;
  disagreement?: boolean;
}

export interface MaterialReviewProps {
  name: string;
  src?: string;
  fields: readonly MaterialReviewField[];
  onEdit: (key: string, value: string) => void;
  onDecide: (key: string, decision: "confirmed" | "blank") => void;
  disabled?: boolean;
  showScores?: boolean;
  /** Compare raw OCR scores (0–1) independently of later human decisions. */
  confidenceThreshold?: number;
  onRetry?: () => void;
  onCancel?: () => void;
}

function validBox(
  box: MaterialReviewField["rect"],
): box is NonNullable<MaterialReviewField["rect"]> {
  return (
    !!box &&
    box.length === 4 &&
    box.every((n) => Number.isFinite(n) && n >= 0 && n <= 1) &&
    box[2] > 0 &&
    box[3] > 0 &&
    box[0] + box[2] <= 1.000001 &&
    box[1] + box[3] <= 1.000001
  );
}
const percent = (n: number) => n * 100 + "%";

function meetsThreshold(field: MaterialReviewField, threshold?: number) {
  if (threshold == null || !(threshold > 0 && threshold <= 1)) return undefined;
  const value = field.confidence;
  return (
    value != null && Number.isFinite(value) && value >= threshold && value <= 1
  );
}

function score(field: MaterialReviewField, threshold?: number) {
  const value = field.confidence;
  if (value == null || !Number.isFinite(value) || value < 0 || value > 1)
    return "无评分";
  const prefix = field.confidenceSource === "model_estimate" ? "估 " : "";
  const display = (value * 100).toFixed(1);
  // A score just below the cutoff can round up to the displayed threshold.
  const below =
    threshold != null &&
    value < threshold &&
    Number(display) / 100 >= threshold;
  return prefix + (below ? "<" : "") + display + "%";
}

function ScoreMarks({
  fields,
  confidenceThreshold,
}: Pick<MaterialReviewProps, "fields" | "confidenceThreshold">) {
  return fields.map((field) => {
    const box = field.rect;
    if (!validBox(box)) return null;
    const [x, y, width, height] = box;
    const value = score(field, confidenceThreshold);
    const label =
      field.label + " · " + value + (field.disagreement ? " · 识别有分歧" : "");
    return (
      <span
        key={field.key}
        className="mr-score"
        data-status={field.status ?? "pending"}
        data-meets-threshold={meetsThreshold(field, confidenceThreshold)}
        data-side={
          Math.max(x, 1 - x - width) < 0.22
            ? "inside"
            : x + width / 2 > 0.5
              ? "left"
              : "right"
        }
        style={{
          left: percent(x),
          top: percent(y),
          width: percent(width),
          height: percent(height),
        }}
      >
        <span aria-label={label} title={label}>
          {value}
        </span>
      </span>
    );
  });
}

export function MaterialReview({
  src,
  name,
  fields,
  onEdit,
  onDecide,
  disabled,
  showScores,
  confidenceThreshold,
  onRetry,
  onCancel,
}: MaterialReviewProps) {
  const [selection, setSelection] = useState<{ name: string; key: string }>();
  const [hideScores, setHideScores] = useState(false);
  const current =
    fields.find((f) => selection?.name === name && selection.key === f.key) ??
    fields.find((f) => !f.status || f.status === "pending") ??
    fields[0];
  const pending = fields.filter(
    (f) => !f.status || f.status === "pending",
  ).length;
  const box = current?.rect;
  const valid = validBox(box);
  const marked = showScores && fields.some((field) => validBox(field.rect));
  return (
    <section className="material-review" aria-label={name + " 字段复核"}>
      <div>
        <header>
          <strong>{name}</strong>
          <span aria-live="polite">
            待复核 {pending} / {fields.length}
          </span>
        </header>
        {src ? (
          <>
            <ImageViewport key={src} focus={valid ? box : undefined}>
              <img src={src} alt={name + " 原件"} draggable={false} />
              {marked && !hideScores && (
                <ScoreMarks
                  fields={fields}
                  confidenceThreshold={confidenceThreshold}
                />
              )}
              {valid && (
                <span
                  className="mr-region"
                  data-meets-threshold={meetsThreshold(
                    current,
                    confidenceThreshold,
                  )}
                  style={{
                    left: percent(box[0]),
                    top: percent(box[1]),
                    width: percent(box[2]),
                    height: percent(box[3]),
                  }}
                />
              )}
            </ImageViewport>
            <footer>
              {marked && (
                <button
                  type="button"
                  aria-pressed={!hideScores}
                  onClick={() => setHideScores(!hideScores)}
                >
                  {hideScores ? "显示分值" : "隐藏分值"}
                </button>
              )}
              {current?.label}
              {!valid && " · 无区域定位"}
            </footer>
          </>
        ) : (
          <p>暂无原件预览</p>
        )}
        <footer>
          {onRetry && (
            <button type="button" disabled={disabled} onClick={onRetry}>
              重新识别
            </button>
          )}
          {onCancel && (
            <button type="button" onClick={onCancel}>
              取消识别
            </button>
          )}
        </footer>
      </div>
      <div>
        {fields.map((f) => {
          const select = () => setSelection({ name, key: f.key });
          return (
            <div
              key={f.key}
              className="mr-row"
              data-automatic={f.status === "automatic"}
              data-meets-threshold={meetsThreshold(f, confidenceThreshold)}
              data-current={current === f}
              onFocus={select}
              onClick={select}
            >
              <label>
                {f.label}
                <input
                  disabled={disabled}
                  data-ocr-value={!!f.candidate && f.value === f.candidate}
                  value={f.value}
                  onChange={(e) => onEdit(f.key, e.currentTarget.value)}
                />
              </label>
              <small>
                <span className="mr-candidate">
                  候选 {f.candidate || "未识别"}
                  {(f.confidence != null || showScores) &&
                    " · " + score(f, confidenceThreshold)}
                </span>
                {f.disagreement && " · 识别有分歧"}
                {f.status === "automatic"
                  ? " · 自动通过"
                  : f.status === "blank"
                    ? " · 已留空"
                    : f.status === "confirmed"
                      ? f.value === f.candidate
                        ? " · 已确认"
                        : " · 已修正"
                      : " · 待复核"}
              </small>
              {f.status !== "automatic" && (
                <footer>
                  <button
                    type="button"
                    disabled={disabled || !f.value.trim()}
                    onClick={() => onDecide(f.key, "confirmed")}
                  >
                    确认
                  </button>
                  <button
                    type="button"
                    disabled={disabled}
                    onClick={() => onDecide(f.key, "blank")}
                  >
                    留空
                  </button>
                </footer>
              )}
            </div>
          );
        })}
      </div>
    </section>
  );
}
