import { useEffect, useId, useState } from "react";
import type { Row } from "../../sdk/rpc-types";
import { useForm, type FieldProps } from "./form-context";

type Target = {
  id: string;
  digest: string;
  version: string;
  title?: string;
  active?: boolean;
  businesses?: { id: string; title?: string }[];
};

/** `{business_id, baseline_ref}`: an installed package and one of its
 * businesses. The digest nobody can type comes from the choice of package. */
export function ServiceTarget({ path, value, onChange }: FieldProps) {
  const { request, epoch, disabled } = useForm();
  const [targets, setTargets] = useState<Target[]>([]);
  const [chosen, setChosen] = useState<Target>();
  const [failure, setFailure] = useState("");
  const listId = useId();
  const current = (value ?? {}) as Row;
  const digest: string = current.baseline_ref ?? "";
  useEffect(() => {
    if (epoch === undefined) return;
    const controller = new AbortController();
    const read = (extra: Row) =>
      request(
        "query.domain.extension_targets",
        { epoch, ...extra },
        { signal: controller.signal },
      );
    read({})
      .then(async (list: Target[]) => {
        setTargets(list);
        setChosen(
          list.some((item) => item.digest === digest)
            ? await read({ target_digest: digest })
            : undefined,
        );
        setFailure("");
      })
      .catch((error) => {
        if (!controller.signal.aborted) setFailure(String(error));
      });
    return () => controller.abort();
  }, [request, epoch, digest]);
  const set = (change: Row) => {
    const next = { ...current, ...change };
    onChange(next.baseline_ref || next.business_id ? next : undefined);
  };
  const businesses = chosen?.businesses ?? [];
  return (
    <div className="service-list">
      <label>
        领域包
        {targets.length ? (
          <select
            name={`input:${path}.baseline_ref`}
            value={digest}
            disabled={disabled}
            onChange={(event) =>
              set({ baseline_ref: event.target.value || undefined })
            }
          >
            <option value="">选择已安装的领域包</option>
            {targets.map((item) => (
              <option key={item.digest} value={item.digest}>
                {[item.title, item.id, item.version, item.active && "已激活"]
                  .filter(Boolean)
                  .join(" · ")}
              </option>
            ))}
          </select>
        ) : (
          <input
            name={`input:${path}.baseline_ref`}
            value={digest}
            placeholder="领域包摘要"
            disabled={disabled}
            onChange={(event) => set({ baseline_ref: event.target.value })}
          />
        )}
      </label>
      <label>
        业务标识
        <input
          name={`input:${path}.business_id`}
          value={current.business_id ?? ""}
          list={listId}
          disabled={disabled}
          onChange={(event) => set({ business_id: event.target.value })}
        />
      </label>
      <datalist id={listId}>
        {businesses.map((item) => (
          <option key={item.id} value={item.id}>
            {item.title}
          </option>
        ))}
      </datalist>
      {businesses.length > 0 && (
        <small className="muted">
          此包已有业务 {businesses.map(({ id }) => id).join("、")}
        </small>
      )}
      {failure && <small className="error">{failure}</small>}
    </div>
  );
}

/** The id of an earlier request to this service that was delivered. */
export function RequestReference({
  path,
  value,
  required,
  onChange,
}: FieldProps) {
  const { request, scope, disabled } = useForm();
  const [items, setItems] = useState<Row[]>([]);
  const listId = useId();
  useEffect(() => {
    const controller = new AbortController();
    request(
      "service.list_requests",
      { ...scope, limit: 50 },
      { signal: controller.signal },
    ).then(
      (page: Row) =>
        setItems(
          (page.items ?? []).filter((item: Row) => item.status === "completed"),
        ),
      // The id can still be typed.
      () => {},
    );
    return () => controller.abort();
  }, [request, scope]);
  return (
    <>
      <input
        name={"input:" + path}
        value={(value as string | undefined) ?? ""}
        list={listId}
        required={required}
        disabled={disabled}
        placeholder="选择或填写请求编号"
        onChange={(event) => onChange(event.target.value)}
      />
      <datalist id={listId}>
        {items.map((item) => (
          <option key={item.request_id} value={item.request_id}>
            {item.input?.title ?? new Date(item.created_at).toLocaleString()}
          </option>
        ))}
      </datalist>
    </>
  );
}
