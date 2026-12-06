import { displayText } from "../sdk/display-text";
import { type Row } from "../sdk/rpc-types";
import { LazyDetails } from "./reading";

const failureLabels: Record<string, string> = {
  assertion: "业务断言失败",
  environment: "脚本或环境错误",
};

function reportEvent(line: string): Row | undefined {
  try {
    const event = JSON.parse(line);
    return event?.devdesk_test_report === 1 ? event : undefined;
  } catch {
    return undefined;
  }
}

export function TestReport({ value }: { value: Row }) {
  const report = typeof value.report === "string" ? value.report : "";
  const events = report.split("\n").map(reportEvent);
  const cases = events.filter((event) =>
    ["fail", "pass", "skip"].includes(event?.event),
  );
  const diagnostics = events.filter((event) => event?.event === "diagnostic");
  const { counts } = value;
  return (
    <section aria-label="详细测试报告">
      {counts && (
        <p>
          {displayText(
            [
              ["总数", counts.tests],
              ["通过", counts.passed],
              ["失败", counts.failed],
              ["跳过", counts.skipped],
              ["取消", counts.cancelled],
            ]
              .filter(([, count]) => typeof count === "number")
              .map(([label, count]) => `${label} ${count}`)
              .join(" · "),
          )}
        </p>
      )}
      {cases.length > 0 ? (
        <>
          <h4>逐项测试结果</h4>
          <ol>
            {cases.map((row, index) => {
              const diagnostic = row?.diagnostic || {};
              const error = diagnostic.details?.error;
              const stack = error?.cause?.stack || error?.stack;
              const status =
                row?.event === "fail"
                  ? failureLabels[row.classification] || "失败"
                  : row?.event === "pass"
                    ? "通过"
                    : "跳过";
              const message =
                error?.cause?.message || error?.message || diagnostic.message;
              return (
                <li key={index}>
                  <strong>
                    {displayText(diagnostic.name || "未命名用例")}
                  </strong>
                  <p>
                    {displayText(
                      [
                        status,
                        diagnostic.file &&
                          `${diagnostic.file}${diagnostic.line ? `:${diagnostic.line}` : ""}`,
                        typeof diagnostic.details?.duration_ms === "number" &&
                          `${diagnostic.details.duration_ms.toFixed(2)} ms`,
                      ]
                        .filter(Boolean)
                        .join(" · "),
                    )}
                  </p>
                  {message && <pre>{displayText(message)}</pre>}
                  {stack && (
                    <LazyDetails summary="查看错误堆栈">
                      <pre>{displayText(stack)}</pre>
                    </LazyDetails>
                  )}
                </li>
              );
            })}
          </ol>
        </>
      ) : (
        <p className="muted">回执没有记录逐项用例结果。</p>
      )}
      {diagnostics.length > 0 && (
        <LazyDetails summary="测试运行诊断">
          {diagnostics.map((event, index) => (
            <pre key={index}>{displayText(event?.diagnostic?.message)}</pre>
          ))}
        </LazyDetails>
      )}
      {report && (cases.length > 0 || diagnostics.length > 0) && (
        <LazyDetails summary="查看原始测试日志">
          <pre>{displayText(report)}</pre>
        </LazyDetails>
      )}
      {report && cases.length === 0 && diagnostics.length === 0 && (
        <pre aria-label="原始测试日志">{displayText(report)}</pre>
      )}
    </section>
  );
}
