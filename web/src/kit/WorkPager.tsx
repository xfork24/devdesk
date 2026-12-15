import { Children, useState, type ReactNode } from "react";
import { ActionButton } from "../sdk/ActionFeedback";

export function WorkPager({
  label,
  page,
  count,
  more,
  change,
}: {
  label: string;
  page: number;
  count?: number;
  more?: boolean;
  change: (page: number) => void;
}) {
  const next = count == null ? more : page + 1 < count;
  if (!page && !next) return null;
  return (
    <nav className="work-pager" aria-label={label + "翻页"}>
      <ActionButton disabled={!page} onClick={() => change(page - 1)}>
        上一页{label}
      </ActionButton>
      <span>
        第 {page + 1} 页{count != null && ` / 共 ${count} 页`}
      </span>
      <ActionButton disabled={!next} onClick={() => change(page + 1)}>
        下一页{label}
      </ActionButton>
    </nav>
  );
}

/** Page only the detail rows the Host released for this execution. */
export function WorkItems({
  children,
  label,
}: {
  children: ReactNode;
  label: string;
}) {
  const rows = Children.toArray(children);
  const [index, setIndex] = useState(0);
  const count = Math.ceil(rows.length / 10);
  const page = Math.min(index, Math.max(0, count - 1));
  return (
    <>
      {rows.slice(page * 10, (page + 1) * 10)}
      <WorkPager label={label} count={count} page={page} change={setIndex} />
    </>
  );
}
