import type { ReactNode } from "react";
import { ReadState } from "@devdesk/web-kit";

export function WorkflowReadingPane({
  loading,
  error,
  retry,
  retained,
  children,
}: {
  loading: boolean;
  error?: string;
  retry: () => void;
  retained: boolean;
  children: ReactNode;
}) {
  return (
    <div className="sd-reading-pane">
      {loading && retained ? (
        <p className="sd-reading-pending" role="status">
          正在读取所选内容…
        </p>
      ) : (
        <ReadState {...{ loading, error, retry }} />
      )}
      <div inert={loading && retained}>{children}</div>
    </div>
  );
}
