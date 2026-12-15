import { RpcError, type Request, type Row } from "./rpc-types";
import { standaloneRequest } from "./workbench-request";

export type MaterialRef = {
  project_id: string;
  material_id: string;
  revision: number;
  sha256: string;
  name: string;
  size: number;
  media_type: string;
  purpose: string;
};

export type MaterialUploadOptions = {
  commandId?: string;
  parent?: MaterialRef;
  signal?: AbortSignal;
};

export const DISCUSSION_NAMESPACE = "00000000-0000-4000-8000-000000000000";
const limit = 64 * 1024 * 1024;
const sha = async (bytes: ArrayBuffer) =>
  Array.from(
    new Uint8Array(await crypto.subtle.digest("SHA-256", bytes)),
    (v) => v.toString(16).padStart(2, "0"),
  ).join("");

let isolated: Request | undefined;
const inlineScopes = new Map<string, { epoch: number; signal: AbortSignal }>();
export function bindMaterialScope(
  project: string,
  epoch: number,
  signal: AbortSignal,
) {
  if (!project) return;
  const current = { epoch, signal };
  inlineScopes.set(project, current);
  signal.addEventListener(
    "abort",
    () => {
      if (inlineScopes.get(project) === current) inlineScopes.delete(project);
    },
    { once: true },
  );
}

// Injected by the isolated runtime, never exposed in the package entry point.
export function connectMaterialBridge(request: Request) {
  isolated = request;
}

async function checked(response: Response) {
  if (!response.ok) {
    const details = await response.json().catch(() => null);
    throw new RpcError(
      details?.data?.code ?? "transfer_failed",
      details?.message ?? "材料传输失败，请核对会话与文件权限",
    );
  }
  return response;
}

/** Runs only in the shell. An opaque-origin frame can request a transfer, but
 * cannot see the operator cookie, session ID or parent bridge token. */
export async function transferMaterial(
  action: string,
  params: Row,
  request: Request,
  signal: AbortSignal,
  token?: string,
  serviceTransfer = false,
) {
  const headers = new Headers();
  if (token) headers.set("x-devdesk-domain-bridge", token);
  const project_id = params.project_id;
  if (typeof project_id !== "string" || !project_id)
    throw new Error("请先选择项目");
  const scope = token ? undefined : inlineScopes.get(project_id);
  const domain_epoch = scope?.epoch;
  const discussion_id =
    project_id === DISCUSSION_NAMESPACE
      ? (params.purpose ?? params.reference?.purpose)?.match(
          /^discussion:(.+)$/,
        )?.[1]
      : undefined;
  if (scope) signal = AbortSignal.any([signal, scope.signal]);
  const service = serviceTransfer
    ? { service: params.service, version: params.version }
    : {};
  const prefix = serviceTransfer ? "service.upload." : "material.";
  if (serviceTransfer && ["download", "preview"].includes(action)) {
    const { request_id, file_id, revision } = params;
    let cursor: number | null = 0;
    let actual: Row | undefined;
    do {
      const page: { items: Row[]; next_cursor: number | null } = await request(
        "service.files",
        { ...service, project_id, request_id, cursor, limit: 256 },
        { signal, fresh: true },
      );
      actual = page.items.find(
        (entry) => entry.file_id === file_id && entry.revision === revision,
      );
      cursor = page.next_cursor;
    } while (!actual && cursor !== null);
    if (!actual || actual.size > limit)
      throw new Error("交付文件不存在或修订已更改");
    const query = new URLSearchParams({
      project_id,
      request_id,
      file_id,
      revision: String(revision),
      service: params.service,
      version: String(params.version),
    });
    const response = await checked(
      await fetch("/service/file?" + query, { headers, signal }),
    );
    const bytes = await response.arrayBuffer();
    if (
      response.headers.get("etag") !== '"' + actual.sha256 + '"' ||
      bytes.byteLength !== actual.size ||
      (await sha(bytes)) !== actual.sha256
    )
      throw new Error("交付文件校验失败");
    signal.throwIfAborted();
    if (action === "preview") return { bytes, media_type: actual.media_type };
    saveFile(bytes, actual.name, "application/octet-stream");
    return { name: actual.name, sha256: actual.sha256 };
  }
  if (action === "upload") {
    const file = params.file;
    if (!(file instanceof File) || file.size > limit)
      throw new Error("单个文件不能超过 64 MiB");
    const begin = {
      ...service,
      project_id,
      domain_epoch,
      discussion_id,
      command_id: params.command_id ?? crypto.randomUUID(),
      purpose: params.purpose,
      parent: params.parent,
      name: file.name,
      size: file.size,
      sha256: await sha(await file.arrayBuffer()),
    };
    const { upload_id, offset, chunk_size } = await request(
      prefix + "begin",
      begin,
      { signal },
    );
    try {
      for (let next = offset; next < file.size;) {
        const bytes = await file.slice(next, next + chunk_size).arrayBuffer();
        const query = new URLSearchParams({
          project_id,
          upload_id,
          offset: String(next),
          sha256: await sha(bytes),
        });
        if (serviceTransfer) {
          query.set("service", params.service);
          query.set("version", String(params.version));
        }
        if (discussion_id) query.set("discussion_id", discussion_id);
        if (domain_epoch !== undefined)
          query.set("domain_epoch", String(domain_epoch));
        const response = await checked(
          await fetch(
            (serviceTransfer ? "/service/chunk?" : "/materials/chunk?") + query,
            {
              method: "POST",
              body: bytes,
              headers,
              signal,
            },
          ),
        );
        const progress = (await response.json()).offset;
        if (
          !Number.isSafeInteger(progress) ||
          progress <= next ||
          progress > file.size
        )
          throw new Error("上传进度异常");
        next = progress;
      }
      return await request(
        prefix + "commit",
        { ...service, project_id, upload_id, domain_epoch, discussion_id },
        { signal },
      );
    } catch (error) {
      if (signal.aborted && signal.reason?.name === "AbortError")
        await request(prefix + "cancel", {
          ...service,
          project_id,
          upload_id,
          domain_epoch,
          discussion_id,
        }).catch(() => {});
      throw error;
    }
  }
  const ref = params.reference as MaterialRef;
  if (!["download", "read"].includes(action) || ref?.project_id !== project_id)
    throw new Error("材料归属错误");
  const actual: MaterialRef = await request(
    "material.describe",
    { project_id, domain_epoch, discussion_id, material_id: ref.material_id },
    { signal, fresh: true },
  );
  if (
    Object.keys(actual).some(
      (k) => actual[k as keyof MaterialRef] !== ref[k as keyof MaterialRef],
    ) ||
    actual.size > limit
  )
    throw new Error("材料版本或内容不匹配");
  const range = action === "read" ? params.range : undefined;
  if (
    range &&
    (!Number.isSafeInteger(range.offset) ||
      !Number.isSafeInteger(range.length) ||
      range.offset < 0 ||
      range.length < 1 ||
      range.length > 1024 * 1024 ||
      range.offset + range.length > actual.size)
  )
    throw new Error("分段读取范围不合法");
  headers.set("content-type", "application/json");
  const response = await checked(
    await fetch("/materials/content", {
      method: "POST",
      headers,
      signal,
      body: JSON.stringify({
        project_id,
        domain_epoch,
        discussion_id,
        reference: actual,
        range,
      }),
    }),
  );
  const body = await response.arrayBuffer();
  if (range) {
    if (
      response.status !== 206 ||
      body.byteLength !== range.length ||
      response.headers.get("content-range") !==
        `bytes ${range.offset}-${range.offset + range.length - 1}/${actual.size}` ||
      (await sha(body)) !== response.headers.get("x-devdesk-slice-sha256")
    )
      throw new Error("材料分段读取校验失败，请重新读取");
    signal.throwIfAborted();
    return new Uint8Array(body);
  }
  if (body.byteLength !== actual.size || (await sha(body)) !== actual.sha256)
    throw new Error("文件未收全或摘要不符，请重新下载");
  signal.throwIfAborted();
  if (action === "read") return new Uint8Array(body);
  const ticket = response.headers.get("x-devdesk-download");
  if (!ticket) throw new Error("下载回执缺少传输身份，请重试");
  saveFile(body, actual.name, actual.media_type);
  await request(
    "material.received",
    { project_id, domain_epoch, discussion_id, reference: actual, ticket },
    { signal },
  );
}

function saveFile(body: ArrayBuffer, name: string, mediaType: string) {
  const anchor = document.createElement("a");
  anchor.href = URL.createObjectURL(new Blob([body], { type: mediaType }));
  anchor.download = name;
  anchor.click();
  window.setTimeout(() => URL.revokeObjectURL(anchor.href), 60000);
}

function send(action: string, params: Row, signal?: AbortSignal) {
  const timeout = AbortSignal.timeout(180_000);
  const life = signal ? AbortSignal.any([signal, timeout]) : timeout;
  return isolated
    ? isolated("bridge.material." + action, params, { signal: life })
    : transferMaterial(action, params, standaloneRequest, life);
}
export function uploadMaterial(
  projectId: string,
  file: File,
  purpose: string,
  options: MaterialUploadOptions = {},
): Promise<MaterialRef> {
  return send(
    "upload",
    {
      project_id: projectId,
      file,
      purpose,
      parent: options.parent,
      command_id: options.commandId ?? crypto.randomUUID(),
    },
    options.signal,
  );
}
export function readMaterial(
  reference: MaterialRef,
  signal?: AbortSignal,
): Promise<Uint8Array> {
  return send("read", { project_id: reference.project_id, reference }, signal);
}
export function readMaterialRange(
  reference: MaterialRef,
  offset: number,
  length: number,
  signal?: AbortSignal,
): Promise<Uint8Array> {
  return send(
    "read",
    { project_id: reference.project_id, reference, range: { offset, length } },
    signal,
  );
}
export async function downloadMaterial(
  reference: MaterialRef,
  signal?: AbortSignal,
): Promise<void> {
  await send(
    "download",
    { project_id: reference.project_id, reference },
    signal,
  );
}
