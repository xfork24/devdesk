import { useState } from "react";
import {
  curlExample,
  pythonExample,
  rpcExample,
  type CallShape,
} from "./examples";

const formats = [
  ["python", "Python", pythonExample],
  ["curl", "cURL", curlExample],
  ["rpc", "JSON-RPC", rpcExample],
] as const;

/** The same call for a program, written from what the form holds now. */
export function CallExamples({ call }: { call: CallShape }) {
  const [format, setFormat] = useState<string>("python");
  const [copied, setCopied] = useState("");
  const [, , write] = formats.find(([id]) => id === format)!;
  const text = write(call);
  return (
    <section aria-label="代码示例">
      <details className="service-examples">
        <summary>代码示例</summary>
        <div className="actions">
          <div role="tablist" aria-label="示例格式">
            {formats.map(([id, title]) => (
              <button
                type="button"
                role="tab"
                key={id}
                aria-selected={format === id}
                className={format === id ? "active" : ""}
                onClick={() => setFormat(id)}
              >
                {title}
              </button>
            ))}
          </div>
          <button
            type="button"
            onClick={() =>
              void navigator.clipboard.writeText(text).then(
                () => setCopied(text),
                () => setCopied(""),
              )
            }
          >
            {copied === text ? "已复制" : "复制"}
          </button>
        </div>
        <p className="muted">
          随上方表单更新。外部程序用操作员签发的服务令牌调用，令牌放在环境变量
          DEVDESK_SERVICE_TOKEN 中，不要写进代码或网页。
        </p>
        <pre>{text}</pre>
      </details>
    </section>
  );
}
