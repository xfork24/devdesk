import { useContext, useEffect, useState } from "react";
import { ActionButton } from "../sdk/ActionFeedback";
import { DomainProvider } from "../sdk/context";
import type { Request, Row } from "../sdk/rpc-types";
import { ConfigurationList } from "./ConfigurationList";

import { readToolRuntime } from "./tool-runtime";
import toolNames from "./extended-tools.zh-CN.json";
import toolDescriptions from "./extended-tools.descriptions.zh-CN.json";

// Display labels never replace the protocol identifiers used for lookup.
const toolTitle = (id: string) =>
  Object.hasOwn(toolNames, id) ? toolNames[id as keyof typeof toolNames] : id;
const toolDescription = (id: string) =>
  Object.hasOwn(toolDescriptions, id)
    ? toolDescriptions[id as keyof typeof toolDescriptions]
    : "";
const searchable = (ids: string[]) =>
  ids.flatMap((id) => [toolTitle(id), toolDescription(id), id]).join(" ");

function entries(catalog: Row) {
  const materials = catalog.materials;
  const rows: Row[] = (materials?.services ?? []).map((service: Row) => ({
    ...service,
    id: materials.handler + "." + service.id,
    service: service.id,
    version: materials.version,
    data: {
      qualified_name: searchable([
        materials.handler,
        ...service.operations,
        service.description,
      ]),
    },
  }));
  const methods = new Map(Object.entries<Row>(catalog.rpc ?? {}));
  for (const group of catalog.extensions) {
    const rpc: string[] = [];
    for (const [method, info] of methods) {
      if (
        info.extension === group.reference ||
        info.extension === group.id ||
        group.handlers.includes(method)
      ) {
        rpc.push(method);
        methods.delete(method);
      }
    }
    rows.push({
      ...group,
      rpc,
      name: toolTitle(group.id),
      summary: toolDescription(group.id),
      id: group.reference,
      data: {
        qualified_name: searchable([
          ...rpc,
          ...group.handlers,
          ...group.hooks,
          ...group.core_inputs,
          ...group.provided_inputs,
        ]),
      },
    });
  }
  if (methods.size)
    rows.push({
      name: "Other Extension RPCs",
      id: "rpc",
      rpc: [...methods.keys()],
      data: { qualified_name: searchable([...methods.keys()]) },
      version: 1,
    });
  return rows;
}

function List({ title, items }: { title: string; items?: string[] }) {
  if (!items?.length) return null;
  return (
    <>
      <h4>{title}</h4>
      <ul>
        {items.map((id) => (
          <li key={id}>
            {toolTitle(id) !== id && <span>{toolTitle(id)} · </span>}
            <code>{id}</code>
            {toolDescription(id) && (
              <p className="muted">{toolDescription(id)}</p>
            )}
          </li>
        ))}
      </ul>
    </>
  );
}

function Service({
  item,
  source,
  options,
  notice,
}: {
  item: Row;
  source: Row;
  options?: Row;
  notice: string;
}) {
  const runtime = source.runtime;
  const probing = !Object.hasOwn(source, "runtime");
  const profiles = options ?? runtime?.ocr;
  const support: Record<string, boolean> | undefined = runtime?.[item.service];
  const active = runtime?.operations;
  const missing = Array.isArray(active)
    ? item.operations.filter(
        (name: string) =>
          !active.includes(name) &&
          ![
            "inspect",
            "preview",
            "render",
            "ocr_options",
            "recognize",
            "workbook",
            "workbook_read",
          ].includes(name),
      )
    : [];
  return (
    <>
      <p>{item.description}</p>
      <p>
        由材料处理器提供 · <code>{source.handler}</code> · 工具修订 v
        {source.version}
      </p>
      {probing ? (
        <p role="status">正在检测本机文档处理器…</p>
      ) : !runtime ? (
        <p role="alert">
          无法探测本机材料处理器。请检查 Host 的 SDK 和 Python 环境。
        </p>
      ) : missing.length > 0 ? (
        <p role="alert">当前 SDK 缺少 {missing.join("、")}</p>
      ) : (
        <p>本机已检测到材料处理器。使用时需声明接口并具有项目材料访问权限。</p>
      )}
      {item.service === "report" && runtime?.report_versions && (
        <p>本机支持的报表规则版本 {runtime.report_versions.join("、")}</p>
      )}
      {item.service === "ocr" && (
        <>
          <h4>{options ? "项目识别方案" : "本机识别方案"}</h4>
          {options && options.material_version >= 4 && (
            <p>
              {options.calibration_version
                ? "项目校准表版本 " +
                  options.calibration_version.slice(0, 12) +
                  "。使用校准分时，缺分需复核。"
                : "项目未配置校准表，保留引擎原始分和评分来源。"}
            </p>
          )}
          <p className="muted">{notice}</p>
          <ul>
            {profiles?.profiles?.map((profile: Row) => (
              <li key={profile.id}>
                <strong>{profile.label}</strong>
                {profiles.default_profile === profile.id
                  ? " · 默认"
                  : ""} ·{" "}
                {profile.status === "configured"
                  ? "已配置，未实测"
                  : profile.available
                    ? "本机可用"
                    : "不可用"}
                {profile.reason && <p>{profile.reason}</p>}
                {profile.engines?.map((engine: Row, i: number) => (
                  <p key={i} className="muted">
                    {[engine.provider, engine.model, engine.revision]
                      .filter(Boolean)
                      .join(" · ")}
                  </p>
                ))}
              </li>
            ))}
          </ul>
        </>
      )}
      {support && ["pdf", "image"].includes(item.service) && (
        <>
          <h4>{item.service === "pdf" ? "本机解析工具" : "本机解码格式"}</h4>
          <p>
            {Object.keys(support)
              .filter((id) => support[id])
              .join("、") || "未探测到可用支持"}
          </p>
          {Object.values(support).includes(false) && (
            <p>
              缺少支持
              {Object.keys(support)
                .filter((id) => !support[id])
                .join("、")}
            </p>
          )}
        </>
      )}
      <List title="支持的操作" items={item.operations} />
    </>
  );
}

export function L1Catalog({
  request,
  project,
}: {
  request: Request;
  project?: Row;
}) {
  const domain = useContext(DomainProvider);
  const id = project?.id || domain?.project.id;
  const mayProbe =
    !!id && (!domain?.isolated || domain.canRequest?.("material.process"));
  const [revision, setRevision] = useState(0);
  const [catalog, setCatalog] = useState<Row>();
  const [selected, select] = useState("");
  const [error, setError] = useState("");
  // Every extended tool is the platform's own, whatever its identifier looks like.
  const rows = catalog
    ? entries(catalog).map((row): Row => ({ ...row, platform: true }))
    : [];
  const item = rows.find((r) => r.id === selected) ?? rows[0];
  const showOcr = item?.service === "ocr";
  const [options, setOptions] = useState<Row>();
  const [notice, setNotice] = useState("");
  useEffect(() => {
    const controller = new AbortController();
    const signal = controller.signal;
    setError("");
    void request(
      "query.domain.l1_catalog",
      { include_runtime: false },
      { fresh: true, signal },
    )
      .then(async (data) => {
        if (signal.aborted) return;
        setCatalog(data);
        // Older Hosts already include the probe on every directory request.
        if (!data.materials || Object.hasOwn(data.materials, "runtime")) return;
        const runtime = await readToolRuntime(request, revision > 0).catch(
          () => null,
        );
        if (!signal.aborted)
          setCatalog({ ...data, materials: { ...data.materials, runtime } });
      })
      .catch((e) => {
        if (!signal.aborted) setError(String(e));
      });
    return () => controller.abort();
  }, [request, revision]);
  useEffect(() => {
    if (!showOcr) return;
    setOptions(undefined);
    setNotice(
      !id
        ? "选定项目后，可在包内查看其授权方案。"
        : !mayProbe
          ? "本包未声明材料处理接口，未读取项目策略。"
          : "正在读取项目策略…",
    );
    if (!mayProbe) return;
    const controller = new AbortController();
    const signal = controller.signal;
    void request(
      "material.process",
      {
        project_id: id,
        command_id: crypto.randomUUID(),
        operation: "ocr_options",
        materials: [],
      },
      { fresh: true, signal },
    )
      .then((profiles) => {
        if (signal.aborted) return;
        setOptions(profiles);
        setNotice("按当前项目策略展示。未上传图片或调用付费模型。");
      })
      .catch((e) => {
        if (!signal.aborted)
          setNotice("无法确认项目授权，仅显示本机方案。" + String(e));
      });
    return () => controller.abort();
  }, [showOcr, request, revision, id, mayProbe]);
  return (
    <section className="panel" aria-label="Extended Tools 目录">
      <div className="panel-heading">
        <div>
          <h2>Extended Tools</h2>
          <p>
            L1 提供可复用的宿主能力。L2 领域服务按需使用这些能力，L3
            领域前端负责业务交互。可用范围由领域包声明和项目策略决定。
          </p>
        </div>
        <ActionButton onClick={() => setRevision((n) => n + 1)}>
          刷新能力目录
        </ActionButton>
      </div>
      {error && <p role="alert">读取能力目录失败。{error}</p>}
      {!catalog ? (
        !error && <p role="status">正在读取扩展能力…</p>
      ) : (
        <div className="configuration-layout">
          <ConfigurationList
            key={revision}
            records={rows}
            selectedId={item?.id}
            onSelect={(r) => select(r.id)}
            filterLabel="搜索扩展能力"
            filterPlaceholder="搜索名称、接口或操作…"
            emptyMessage="当前未发现扩展能力。"
          />
          {item && (
            <article className="tool-catalog-detail" aria-label="扩展能力详情">
              <h3>{item.name}</h3>
              {item.service ? (
                <Service
                  item={item}
                  source={catalog.materials}
                  options={options}
                  notice={notice}
                />
              ) : (
                <>
                  {item.summary && <p>{item.summary}</p>}
                  {item.reference && (
                    <p>
                      已注册 · 包声明 <code>{item.reference}</code>
                    </p>
                  )}
                  <List title="处理器" items={item.handlers} />
                  <List title="内核输入" items={item.core_inputs} />
                  <List title="流程输入" items={item.provided_inputs} />
                  <List title="扩展点" items={item.hooks} />
                  <List title="RPC 接口" items={item.rpc} />
                </>
              )}
            </article>
          )}
        </div>
      )}
    </section>
  );
}
