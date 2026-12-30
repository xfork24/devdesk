import type { Row } from "../sdk/rpc-types";

const lanes = { platform: "平台问题", process: "流程问题" };

/** Which project repairs which kind of finding, as the Host reads it from the repositories. */
export function SourceProjects({
  value,
  error,
}: {
  value?: Row;
  error?: string;
}) {
  return (
    <section className="improvement-receiver" aria-label="源码项目">
      {error && <p role="alert">{error}</p>}
      {value &&
        Object.entries(lanes).map(([key, name]) => {
          const { repository, title, reason } = value[key];
          return (
            <p key={key}>
              {name}
              {repository && (
                <>
                  的源码在 <code>{repository}</code>
                </>
              )}
              {reason ? (
                <> · {reason}</>
              ) : (
                <>
                  {" "}
                  · 由项目 <strong>{title}</strong> 修复
                </>
              )}
            </p>
          );
        })}
      <p className="muted">
        仓库由平台和所属的包声明，项目按仓库自动查找。每次转交仍由您确认。
      </p>
    </section>
  );
}
