import { useEffect, useState } from "react";
import { useDomain } from "../sdk/context";
import { readMaterial, type MaterialRef } from "../sdk/materials";
import type { Row } from "../sdk/rpc-types";
import { MaterialDownload } from "./MaterialPicker";
import { ReadState } from "./reading";
import { useReading } from "./reading-state";
import { ServiceFiles } from "./ServiceFiles";
import { deliveredFiles } from "./service-view-data";

// Read only declared attachment lists, never arbitrary values in a delivery.
// Index files pass through the same project and digest checks as downloads.
async function expand(
  entries: MaterialRef[],
  project: string,
  signal: AbortSignal,
  seen = new Set<string>(),
) {
  const files: MaterialRef[] = [];
  for (const reference of entries) {
    if (
      !reference?.material_id ||
      reference.project_id !== project ||
      !reference.purpose ||
      reference.purpose.startsWith("holdout:") ||
      seen.has(reference.material_id)
    )
      throw Error("材料不属于本项目或清单有重复项。");
    seen.add(reference.material_id);
    if (reference.purpose !== "attachment-index") {
      files.push(reference);
      continue;
    }
    if (reference.size > 8192) throw Error("材料清单页过大。");
    const page = JSON.parse(
      new TextDecoder().decode(await readMaterial(reference, signal)),
    );
    if (page.version !== 1 || !Array.isArray(page.files))
      throw Error("材料清单无法读取。");
    files.push(...(await expand(page.files, project, signal, seen)));
  }
  return files;
}

function OriginalFiles({ entity }: { entity: Row }) {
  const { project } = useDomain();
  const [entries, setEntries] = useState<MaterialRef[]>();
  const [error, fail] = useState("");
  useEffect(() => {
    const task = new AbortController();
    const refs = [
      ...(entity.data.materials || []),
      ...(entity.data.references || []),
    ];
    void expand(refs, project.id, task.signal)
      .then((files) => {
        if (!task.signal.aborted) setEntries(files);
      })
      .catch((e) => {
        if (!task.signal.aborted) fail(String(e));
      });
    return () => task.abort();
  }, [entity, project.id]);
  if (error) return <p role="alert">{error}</p>;
  if (!entries) return <p role="status">正在核对材料清单…</p>;
  return (
    <div className="actions">
      {entries.length === 0 && <span className="muted">提交时未附文件。</span>}
      {entries.map((file) => (
        <MaterialDownload key={file.material_id} material={file} />
      ))}
    </div>
  );
}

function Supplements({
  entity,
  service,
  version,
}: {
  entity: Row;
  service: string;
  version: number;
}) {
  const { project, request } = useDomain();
  const [files, setFiles] = useState<Row[]>();
  const [error, fail] = useState("");
  const [pending, setPending] = useState(false);
  useEffect(() => {
    const task = new AbortController();
    async function read() {
      // The entity freezes the original submission. Later inputs are stored
      // by the service with the request ID used to create that exact entity.
      const original = new Set(
        entity.data.materials?.map((ref: MaterialRef) => ref.material_id),
      );
      const extra: Row[] = [];
      let cursor: number | null = 0;
      do {
        const response: Row = await request(
          "service.files",
          {
            project_id: project.id,
            service,
            version,
            request_id: entity.id,
            cursor,
            limit: 256,
          },
          { signal: task.signal, fresh: true },
        );
        extra.push(
          ...response.items.filter(
            (file: Row) => file.kind === "input" && !original.has(file.file_id),
          ),
        );
        cursor = response.next_cursor ?? null;
      } while (cursor != null && !task.signal.aborted);
      if (!task.signal.aborted) setFiles(extra);
    }
    void read().catch((error) => {
      if (!task.signal.aborted) fail(String(error));
    });
    return () => task.abort();
  }, [entity, project.id, request, service, version]);
  async function download(file: Row) {
    setPending(true);
    fail("");
    try {
      await request("bridge.service.download", {
        project_id: project.id,
        service,
        version,
        request_id: entity.id,
        file_id: file.file_id,
        revision: file.revision,
      });
    } catch (error) {
      fail(String(error));
    } finally {
      setPending(false);
    }
  }
  return (
    <>
      <h4>补件</h4>
      {error && <p role="alert">补件读取失败 · {error}</p>}
      {!error && !files && <p role="status">正在读取补件…</p>}
      <div className="actions">
        {files?.length === 0 && <span className="muted">暂无补件。</span>}
        {files?.map((file) => (
          <button
            type="button"
            key={file.file_id}
            disabled={pending}
            onClick={() => void download(file)}
          >
            下载 {file.name}
          </button>
        ))}
      </div>
    </>
  );
}

/** The matter a run belongs to, and the service request it came in by, if any. */
function useSource(owner: string, revision: number) {
  const { project, epoch, request, canRequest, intakeServices } = useDomain();
  const enabled = project.id !== owner && !!canRequest?.("query.domain.entity");
  const state = useReading(
    request,
    "query.domain.entity",
    {
      project_id: project.id,
      domain_epoch: epoch,
      entity_id: owner,
    },
    enabled,
    revision,
  );
  const entity = state.value;
  const service = intakeServices?.find(
    // Source revisions describe a schema snapshot; the original service request
    // remains the same after a compatible schema revision is installed.
    (service) =>
      service.workflowReplies &&
      entity?.type_ref &&
      service.type.split(":")[0] === entity.type_ref.split(":")[0],
  );
  return { enabled, state, entity, service };
}

/** What the service handed back to the system that asked for the work. */
export function WorkflowServiceFiles({
  owner,
  revision,
}: {
  owner: string;
  revision: number;
}) {
  const { canRequest } = useDomain();
  const { entity, service } = useSource(owner, revision);
  if (!entity || !service || !canRequest?.("service.get")) return null;
  return (
    <ReturnedFiles
      requestId={entity.id}
      service={service.service}
      version={service.version}
      revision={revision}
    />
  );
}

function ReturnedFiles({
  requestId,
  service,
  version,
  revision,
}: {
  requestId: string;
  service: string;
  version: number;
  revision: number;
}) {
  const { project, request } = useDomain();
  const [signed, setSigned] = useState<Record<string, boolean>>({});
  const [busy, setBusy] = useState(false);
  const [error, fail] = useState("");
  const scope = {
    project_id: project.id,
    service,
    version,
    request_id: requestId,
  };
  // A matter submitted without the service has no such request, so a failed read is no news.
  const { value } = useReading(request, "service.get", scope, true, revision);
  if (!value) return null;
  const { title, receipt, files } = deliveredFiles(value);
  if (!files.length) return null;
  async function act(method: string, payload: Row) {
    setBusy(true);
    fail("");
    try {
      await request(method, { ...scope, ...payload });
      if (method === "service.acknowledge")
        setSigned((known) => ({ ...known, [payload.file_id]: true }));
    } catch (reason) {
      fail(String(reason));
    } finally {
      setBusy(false);
    }
  }
  return (
    <details className="wf-original-group">
      <summary>{title}</summary>
      {receipt && (
        <p className="muted">
          机器可读的交接凭证，供提交请求的系统归档和核对，无需人工处理。
        </p>
      )}
      {error && <p role="alert">{error}</p>}
      <ServiceFiles
        item={{ ...value, acknowledged: { ...value.acknowledged, ...signed } }}
        files={files}
        busy={busy}
        act={act}
        signable
      />
    </details>
  );
}

export function WorkflowSourceMaterials({
  owner,
  revision,
}: {
  owner: string;
  revision: number;
}) {
  const { project, canRequest } = useDomain();
  const { enabled, state, entity, service } = useSource(owner, revision);
  if (!enabled) return null;
  return (
    <section className="execution-originals" aria-label="原始材料">
      <h3>原始材料</h3>
      <ReadState {...state} />
      {entity &&
        (entity.id === owner &&
        entity.project_id === project.id &&
        entity.data ? (
          <>
            {typeof entity.data.request === "string" && (
              <details>
                <summary>业务原文</summary>
                <p>{entity.data.request}</p>
              </details>
            )}
            <OriginalFiles entity={entity} />
            {service && canRequest?.("service.files") && (
              <Supplements entity={entity} {...service} />
            )}
          </>
        ) : (
          <p role="alert">材料归属与本次工作不一致。</p>
        ))}
    </section>
  );
}
