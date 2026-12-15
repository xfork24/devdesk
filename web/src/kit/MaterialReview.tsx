import { useState } from "react";
import "./material-review.css";

export interface MaterialReviewField {
  key: string;
  label: string;
  value: string;
  candidate?: string;
  status?: "pending" | "confirmed" | "blank";
  /** Normalized coordinates in the displayed source, top-left origin. */
  rect?: readonly [number, number, number, number];
  confidence?: number;
}

export interface MaterialReviewProps {
  name: string;
  src?: string;
  fields: readonly MaterialReviewField[];
  onEdit: (key: string, value: string) => void;
  onDecide: (key: string, decision: "confirmed" | "blank") => void;
  disabled?: boolean;
  onRetry?: () => void;
  onCancel?: () => void;
}

export function MaterialReview({
  src,
  name,
  fields,
  onEdit,
  onDecide,
  disabled,
  onRetry,
  onCancel,
}: MaterialReviewProps) {
  const [selection, setSelection] = useState<{ name: string; key: string }>();
  const [zoom, setZoom] = useState(false);
  const current =
    fields.find((f) => selection?.name === name && selection.key === f.key) ??
    fields.find((f) => !f.status || f.status === "pending") ??
    fields[0];
  const pending = fields.filter(
    (f) => !f.status || f.status === "pending",
  ).length;
  const box = current?.rect;
  const valid =
    box &&
    box.every((n) => Number.isFinite(n) && n >= 0 && n <= 1) &&
    box[2] > 0 &&
    box[3] > 0 &&
    box[0] + box[2] <= 1.000001 &&
    box[1] + box[3] <= 1.000001;
  const percent = (n: number) => n * 100 + "%";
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
            <div className="mr-scroll">
              <div
                className={zoom ? "mr-source mr-zoom" : "mr-source"}
                style={
                  zoom && valid
                    ? {
                        transformOrigin:
                          percent(box[0] + box[2] / 2) +
                          " " +
                          percent(box[1] + box[3] / 2),
                      }
                    : undefined
                }
              >
                <img src={src} alt={name + " 原件"} />
                {valid && (
                  <span
                    className="mr-region"
                    style={{
                      left: percent(box[0]),
                      top: percent(box[1]),
                      width: percent(box[2]),
                      height: percent(box[3]),
                    }}
                  />
                )}
              </div>
            </div>
            <footer>
              <button
                type="button"
                aria-pressed={zoom}
                onClick={() => setZoom(!zoom)}
              >
                {zoom ? "查看全图" : "放大查看"}
              </button>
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
              data-current={current === f}
              onFocus={select}
              onClick={select}
            >
              <label>
                {f.label}
                <input
                  disabled={disabled}
                  value={f.value}
                  onChange={(e) => onEdit(f.key, e.currentTarget.value)}
                />
              </label>
              <small>
                候选 {f.candidate || "未识别"}
                {f.confidence != null &&
                  Number.isFinite(f.confidence) &&
                  " · " + (f.confidence * 100).toFixed(1) + "%"}
                {f.status === "blank"
                  ? " · 已留空"
                  : f.status === "confirmed"
                    ? f.value === f.candidate
                      ? " · 已确认"
                      : " · 已修正"
                    : " · 待复核"}
              </small>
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
            </div>
          );
        })}
      </div>
    </section>
  );
}
