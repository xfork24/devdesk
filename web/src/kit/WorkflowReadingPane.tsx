import type { ReactNode } from "react";
import { ReadState } from "./reading";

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
    <div className="wf-reading-pane">
      {loading && retained ? (
        <p className="wf-reading-pending" role="status">
          正在读取所选内容…
        </p>
      ) : (
        <ReadState {...{ loading, error, retry }} />
      )}
      <div inert={loading && retained}>{children}</div>
    </div>
  );
}
