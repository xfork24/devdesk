import { useEffect, useState, type ReactNode } from "react";
import type { Request, Row } from "../../sdk/rpc-types";
import { servicePath } from "./examples";
import { describeFields } from "./schema-shape";

/** Everything a caller may want to know about one service, read from its
 * contract, the package that carries it and its measured history. */

const modeNames: Record<string, string> = {
  none: "直接交付",
  interactive: "交互确认后交付",
};

const metrics = [
  ["completion_p50", "完成耗时 P50"],
  ["completion_p95", "完成耗时 P95"],
  ["success_rate", "成功率"],
] as const;

const states = [
  ["queued", "已受理，等待办理"],
  ["running", "办理中"],
  ["waiting_interaction", "等待有人补充或确认"],
  ["blocked", "办理中断，等待处理"],
  ["cancelling", "正在停止"],
  ["completed", "已交付（终态）"],
  ["failed", "未完成，带原因（终态）"],
  ["cancelled", "已取消（终态）"],
];

/** The table of docs/design/reference/domain-service-api.md. */
const errors = [
  ["unauthenticated", 401, "没带令牌，或令牌不存在"],
  ["grant_expired", 401, "令牌已撤销、已过期或轮换后失效"],
  ["invalid_params", 400, "参数或输入不符合契约"],
  ["permission_denied", 403, "令牌不覆盖这个服务、角色或请求"],
  ["not_found", 404, "对象不存在"],
  ["idempotency_conflict", 409, "同一个幂等键提交了不同内容"],
  ["revision_conflict", 409, "数据已被别人更新，重读后再试"],
  ["interaction_closed", 409, "待办已经处理"],
  ["interaction_expired", 410, "待办已过期"],
  ["rate_limited", 429, "请求过多，按 Retry-After 重试"],
  ["storage_busy", 503, "暂时繁忙，可以重试"],
  ["internal", 500, "Host 内部错误，可以重试"],
] as const;

function duration(seconds: number): string {
  if (seconds < 1) return "不到 1 秒";
  const total = Math.round(seconds);
  const parts = [
    [Math.floor(total / 86400), "天"],
    [Math.floor(total / 3600) % 24, "小时"],
    [Math.floor(total / 60) % 60, "分"],
    [total % 60, "秒"],
  ] as const;
  const first = parts.findIndex(([value]) => value > 0);
  return parts
    .slice(first, first + 2)
    .filter(([value]) => value > 0)
    .map(([value, unit]) => `${value} ${unit}`)
    .join(" ");
}

const show = (metric: string, value: number | null | undefined) =>
  value == null
    ? undefined
    : metric === "success_rate"
      ? `${Math.round(value * 1000) / 10}%`
      : duration(value);

function Table({
  label,
  head,
  children,
}: {
  label: string;
  head: string[];
  children: ReactNode;
}) {
  return (
    <div className="service-table">
      <table aria-label={label}>
        <thead>
          <tr>
            {head.map((name) => (
              <th key={name} scope="col">
                {name}
              </th>
            ))}
          </tr>
        </thead>
        <tbody>{children}</tbody>
      </table>
    </div>
  );
}

const required = { yes: "是", no: "否", conditional: "视条件" };

function Fields({
  label,
  schema,
  hints = {},
}: {
  label: string;
  schema?: Row;
  hints?: Row;
}) {
  const rows = schema ? describeFields(schema) : [];
  if (!rows.length)
    return <p className="muted">契约没有列出字段，见下方原始契约。</p>;
  return (
    <Table label={label} head={["字段", "类型", "必填", "约束", "说明"]}>
      {rows.map((row) => {
        const name = hints[row.path.replaceAll("[]", "")]?.label;
        return (
          <tr key={row.path}>
            <th scope="row">
              <code>{row.path}</code>
            </th>
            <td>{row.type}</td>
            <td>{required[row.required]}</td>
            <td>
              {[
                ...row.constraints,
                ...(row.fallback === undefined ? [] : [`默认 ${row.fallback}`]),
              ].join("；") || "—"}
            </td>
            <td>
              {(name && row.description?.startsWith(name)
                ? row.description
                : [name, row.description].filter(Boolean).join("：")) || "—"}
            </td>
          </tr>
        );
      })}
    </Table>
  );
}

function Levels({
  contract,
  modes,
  measured,
  failure,
}: {
  contract: Row;
  modes: string[];
  measured?: Row;
  failure: string;
}) {
  const promised: Row[] = contract.slo ?? [];
  const of = (metric: string, mode: string) =>
    promised.find((item) => item.metric === metric && item.mode === mode) ??
    promised.find((item) => item.metric === metric && !item.mode);
  const history = (metric: string, mode: string) =>
    failure
      ? "读取失败"
      : !measured
        ? "正在读取…"
        : (show(metric, measured.modes?.[mode]?.[metric]) ?? "暂无数据");
  return (
    <>
      <Table
        label="服务水平"
        head={["交付方式", "指标", "承诺值", "实测值", "说明"]}
      >
        {modes.flatMap((mode) =>
          metrics.map(([metric, title]) => {
            const promise = of(metric, mode);
            return (
              <tr key={mode + metric}>
                <td>{modeNames[mode] ?? mode}</td>
                <th scope="row">{title}</th>
                <td>{show(metric, promise?.target) ?? "未声明"}</td>
                <td>{history(metric, mode)}</td>
                <td>{promise?.note ?? "—"}</td>
              </tr>
            );
          }),
        )}
      </Table>
      {failure && <p role="alert">读取历史实测失败 · {failure}</p>}
      {measured && (
        <ul className="muted">
          {modes.map((mode) => {
            const row: Row = measured.modes?.[mode] ?? {};
            const waited = show("waiting_p50", row.waiting_p50);
            return (
              <li key={mode}>
                近 {measured.window_days} 天{modeNames[mode] ?? mode}：完成{" "}
                {row.completed ?? 0}，失败 {row.failed ?? 0}，取消{" "}
                {row.cancelled ?? 0}，未结束 {row.open ?? 0}
                {mode === "interactive" && waited && `；等人答复 P50 ${waited}`}
              </li>
            );
          })}
          <li>完成耗时从受理算到交付，扣除等人答复的时间。</li>
        </ul>
      )}
    </>
  );
}

function Section({ title, children }: { title: string; children: ReactNode }) {
  return (
    <section aria-label={title}>
      <h3>{title}</h3>
      {children}
    </section>
  );
}

export function ServiceSpec({
  request,
  service,
  domain,
  projectId,
  origin,
}: {
  /** Reads the measured history; not bound to a project. */
  request: Request;
  /** One service of `query.domain.services`. */
  service: Row;
  /** The domain of that answer that holds the service. */
  domain: Row;
  projectId?: string;
  origin: string;
}) {
  const contract: Row = service.contract ?? {};
  const modes: string[] = service.modes?.length ? service.modes : ["none"];
  const [measured, setMeasured] = useState<Row>();
  const [failure, setFailure] = useState("");
  const { id, version } = service;
  useEffect(() => {
    const controller = new AbortController();
    request(
      "query.domain.service_stats",
      { domain: domain.domain, service: id, version },
      { signal: controller.signal, fresh: true },
    ).then(
      (value) => !controller.signal.aborted && setMeasured(value),
      (error) =>
        !controller.signal.aborted &&
        setFailure(error instanceof Error ? error.message : String(error)),
    );
    return () => controller.abort();
  }, [request, domain.domain, id, version]);

  const business = (domain.businesses ?? []).find((item: Row) =>
    item.services?.some((s: Row) => s.id === id && s.version === version),
  );
  const minFiles = Number(contract.min_files ?? 0);
  const maxFiles = Number(contract.max_files ?? 0);
  const interactions: Row[] = contract.interactions ?? [];
  const resources = Object.entries((contract.resources ?? {}) as Row);
  const published = new Set<string>(service.published ?? []);
  const openTo: Row[] = (domain.projects ?? []).filter((item: Row) =>
    published.has(item.project_id),
  );
  const path = servicePath({
    projectId: projectId || "<项目 ID>",
    service: id,
    version,
  });
  return (
    <div className="service-spec">
      <Section title="简介">
        <p className="service-description">
          {contract.description ?? (
            <span className="muted">契约没有写简介。</span>
          )}
        </p>
        <dl className="service-facts">
          <dt>服务</dt>
          <dd>
            <code>
              {id}@{version}
            </code>
          </dd>
          {business && (
            <>
              <dt>所属业务</dt>
              <dd>{business.title ?? business.id}</dd>
            </>
          )}
          <dt>领域包</dt>
          <dd>
            {domain.package?.title ?? domain.domain} v{domain.package?.version}
          </dd>
          <dt>包摘要</dt>
          <dd>
            <code>{domain.package?.digest}</code>
          </dd>
        </dl>
      </Section>
      <Section title="调用方式">
        <dl className="service-facts">
          <dt>交付方式</dt>
          <dd>
            {modes
              .map((mode) => `${modeNames[mode] ?? mode}（${mode}）`)
              .join("、")}
          </dd>
          <dt>文件</dt>
          <dd>
            {maxFiles
              ? `${minFiles === maxFiles ? minFiles : `${minFiles}–${maxFiles}`} 个${
                  contract.ui?.files?.accept?.length
                    ? `，${contract.ui.files.accept.join("、")}`
                    : ""
                }`
              : "不接收文件"}
          </dd>
          <dt>受理前检查</dt>
          <dd>{service.preflight ? "静默申请先核对授权" : "无"}</dd>
          <dt>已向外部开放</dt>
          <dd>
            {service.internal
              ? "内部服务，只供其他服务调用"
              : openTo.length
                ? openTo.map((item) => item.title || item.project_id).join("、")
                : "还没有项目发布这个服务，本机页面可以直接调用"}
          </dd>
        </dl>
      </Section>
      <Section title="输入">
        <Fields
          label="输入字段"
          schema={contract.input_schema}
          hints={contract.ui?.fields}
        />
      </Section>
      <Section title="输出">
        <Fields label="输出字段" schema={contract.output_schema} />
        <p className="muted">交付文件随结果列出，在请求记录里下载。</p>
      </Section>
      {interactions.length > 0 && (
        <Section title="交互协议">
          <Table label="交互协议" head={["答复角色", "可选动作", "答复内容"]}>
            {interactions.map((item, index) => (
              <tr key={index}>
                <th scope="row">{item.role}</th>
                <td>{item.actions.join("、")}</td>
                <td>
                  {item.answer_schema
                    ? describeFields(item.answer_schema)
                        .map((row) => `${row.path}（${row.type}）`)
                        .join("、") || "任意 JSON"
                    : "文字答复"}
                </td>
              </tr>
            ))}
          </Table>
        </Section>
      )}
      <Section title="服务水平">
        <Levels
          contract={contract}
          modes={modes}
          measured={measured}
          failure={failure}
        />
      </Section>
      {!service.internal && (
        <Section title="接口与限制">
          <dl className="service-facts">
            <dt>REST</dt>
            <dd>
              <code>
                {origin}
                {path}/requests
              </code>
            </dd>
            <dt>OpenAPI</dt>
            <dd>
              <code>
                {origin}
                {path}/openapi
              </code>
            </dd>
            <dt>JSON-RPC</dt>
            <dd>
              <code>{origin}/rpc</code>，方法 <code>service.*</code>
            </dd>
            <dt>鉴权</dt>
            <dd>Bearer 令牌，由操作员按项目、服务和版本签发</dd>
            <dt>办理期限</dt>
            <dd>受理后 7 天，等人答复的时间不计入</dd>
            <dt>重试</dt>
            <dd>用同一个 Idempotency-Key 重发同样的内容，只办理一次</dd>
          </dl>
        </Section>
      )}
      {(service.dependencies?.length > 0 ||
        service.materials?.length > 0 ||
        resources.length > 0) && (
        <Section title="依赖与资源">
          <dl className="service-facts">
            {service.dependencies?.length > 0 && (
              <>
                <dt>依赖的服务</dt>
                <dd>
                  {service.dependencies
                    .map((item: Row) => `${item.service}@${item.version}`)
                    .join("、")}
                </dd>
              </>
            )}
            {service.materials?.length > 0 && (
              <>
                <dt>使用的材料能力</dt>
                <dd>{service.materials.join("、")}</dd>
              </>
            )}
            {resources.length > 0 && (
              <>
                <dt>私有资源</dt>
                <dd>{resources.map(([name]) => name).join("、")}</dd>
              </>
            )}
          </dl>
        </Section>
      )}
      <details>
        <summary>请求状态与错误码</summary>
        <Table label="请求状态" head={["状态", "含义"]}>
          {states.map(([state, meaning]) => (
            <tr key={state}>
              <th scope="row">
                <code>{state}</code>
              </th>
              <td>{meaning}</td>
            </tr>
          ))}
        </Table>
        <Table label="错误码" head={["错误码", "HTTP", "含义"]}>
          {errors.map(([code, status, meaning]) => (
            <tr key={code}>
              <th scope="row">
                <code>{code}</code>
              </th>
              <td>{status}</td>
              <td>{meaning}</td>
            </tr>
          ))}
        </Table>
      </details>
      <details>
        <summary>原始契约</summary>
        <pre>{JSON.stringify(contract, null, 2)}</pre>
      </details>
    </div>
  );
}
