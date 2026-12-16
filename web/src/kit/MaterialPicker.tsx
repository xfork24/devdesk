import { useReading } from "./reading-state";
import { ImageViewport } from "./ImageViewport";
import { DomainProvider } from "../sdk/context";
import { useContext, useEffect, useRef, useState, type ReactNode } from "react";
import {
  downloadMaterial,
  readMaterial,
  readMaterialRange,
  uploadMaterial,
  type MaterialRef,
} from "../sdk/materials";

const custodians: Record<string, string> = {
  intake: "材料接收",
  discussion: "角色讨论",
  processor: "材料处理",
  verifier: "独立核验",
  builder: "受管构建",
  installer: "安装管理",
};

function FileOrigin({ material }: { material: MaterialRef }) {
  const domain = useContext(DomainProvider);
  const [open, setOpen] = useState(false);
  if (
    !domain?.canRequest?.("material.describe") ||
    domain.project.id !== material.project_id ||
    material.purpose.startsWith("discussion:") ||
    material.purpose.startsWith("holdout:")
  )
    return null;
  return (
    <span className="file-origin">
      <button
        type="button"
        aria-label={"文件来源 " + material.name}
        aria-expanded={open}
        onClick={() => setOpen(!open)}
      >
        来源
      </button>
      {open && <OriginDetail key={material.material_id} material={material} />}
    </span>
  );
}

function OriginDetail({ material }: { material: MaterialRef }) {
  const domain = useContext(DomainProvider)!;
  const state = useReading(domain.request, "material.describe", {
    project_id: material.project_id,
    domain_epoch: domain.epoch,
    material_id: material.material_id,
    with_delivery: true,
  });
  if (state.error) return <span role="alert">{state.error}</span>;
  if (!state.value) return <span role="status">正在查阅来源…</span>;
  const { reference, delivery } = state.value;
  if (!delivery) return <span>历史材料，未登记交付来源</span>;
  if (
    reference?.sha256 !== material.sha256 ||
    delivery.sha256 !== material.sha256 ||
    reference?.revision !== material.revision
  )
    return <span role="alert">文件与交付记录不一致</span>;
  return (
    <span className="file-origin-details">
      <strong>
        {delivery.source.name} · 第 {delivery.revision} 版 ·{" "}
        {delivery.status === "sealed" ? "已封存" : "已拒绝"}
      </strong>
      <span>
        保管方 · {delivery.owner.domain_id} /{" "}
        {custodians[delivery.owner.role] ?? delivery.owner.role}
      </span>
      <span>原始项目 · {delivery.owner.project_id}</span>
      <span>交付编号 · {delivery.delivery_id}</span>
      <span>交付类型 · {delivery.delivery_ref}</span>
      <span>核验规范 · {delivery.spec_refs.join("、")}</span>
      <span>SHA-256 · {delivery.sha256}</span>
      <span>
        本次引用 · {material.name} / {material.project_id}
      </span>
    </span>
  );
}

export function MaterialDownload({
  material,
  children,
  disabled,
  onReceived,
}: {
  material: MaterialRef;
  children?: ReactNode;
  disabled?: boolean;
  onReceived?: (material: MaterialRef) => void;
}) {
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  return (
    <>
      <button
        type="button"
        disabled={busy || disabled}
        onClick={() => {
          setError("");
          setBusy(true);
          void downloadMaterial(material)
            .then(() => onReceived?.(material))
            .catch((e: unknown) => setError(String(e)))
            .finally(() => setBusy(false));
        }}
      >
        {busy ? "正在接收并核验…" : (children ?? "下载 " + material.name)}
      </button>
      {error && <span role="alert">{error}</span>}
      {!children && <FileOrigin material={material} />}
    </>
  );
}

export type MaterialRegion = {
  material: MaterialRef;
  x: number;
  y: number;
  width: number;
  height: number;
};

function Preview({
  material,
  onRegion,
}: {
  material: MaterialRef;
  onRegion?: (region: MaterialRegion) => void;
}) {
  const [body, setBody] = useState("");
  const [error, setError] = useState("");
  const [selecting, setSelecting] = useState(!!onRegion);
  const start = useRef<{ x: number; y: number } | null>(null);
  const [region, setRegion] = useState<MaterialRegion>();
  const [box, setBox] = useState<{
    left: string;
    top: string;
    width: string;
    height: string;
  }>();
  const image = material.media_type.startsWith("image/");
  useEffect(() => {
    const abort = new AbortController();
    let url = "";
    const pending =
      !image && material.size > 8192
        ? readMaterialRange(material, 0, 8192, abort.signal)
        : readMaterial(material, abort.signal);
    void pending
      .then((bytes) => {
        if (abort.signal.aborted) return;
        if (image) {
          url = URL.createObjectURL(
            new Blob([new Uint8Array(bytes)], { type: material.media_type }),
          );
          setBody(url);
        } else {
          setBody(new TextDecoder().decode(bytes.subarray(0, 8192)));
        }
      })
      .catch((e: unknown) => {
        if (!abort.signal.aborted) setError(String(e));
      });
    return () => {
      abort.abort();
      if (url) URL.revokeObjectURL(url);
    };
  }, [material, image]);
  if (error) return <span role="alert">{error}</span>;
  if (!image)
    return (
      <>
        <pre style={{ maxHeight: "16rem", overflow: "auto" }}>{body}</pre>
        {material.size > 8192 && <small>预览仅含前 8 KiB</small>}
      </>
    );
  if (!body) return <span role="status">正在读取…</span>;
  return (
    <div>
      <ImageViewport
        key={body}
        selecting={selecting}
        tools={
          <button
            type="button"
            aria-pressed={selecting}
            onClick={() => setSelecting(!selecting)}
          >
            {selecting ? "移动图片" : "框选区域"}
          </button>
        }
      >
        <img
          src={body}
          alt={material.name}
          draggable={false}
          onPointerDown={(e) => {
            if (!selecting || !e.isPrimary || e.button !== 0) return;
            const node = e.currentTarget;
            node.setPointerCapture(e.pointerId);
            const rect = node.getBoundingClientRect();
            start.current = {
              x: Math.floor(
                ((e.clientX - rect.left) * node.naturalWidth) / rect.width,
              ),
              y: Math.floor(
                ((e.clientY - rect.top) * node.naturalHeight) / rect.height,
              ),
            };
          }}
          onPointerCancel={() => {
            start.current = null;
          }}
          onPointerUp={(e) => {
            const from = start.current;
            if (!from) return;
            const node = e.currentTarget;
            const rect = node.getBoundingClientRect();
            const x = Math.max(
              0,
              Math.min(
                node.naturalWidth,
                Math.floor(
                  ((e.clientX - rect.left) * node.naturalWidth) / rect.width,
                ),
              ),
            );
            const y = Math.max(
              0,
              Math.min(
                node.naturalHeight,
                Math.floor(
                  ((e.clientY - rect.top) * node.naturalHeight) / rect.height,
                ),
              ),
            );
            const chosen = {
              material,
              x: Math.min(from.x, x),
              y: Math.min(from.y, y),
              width: Math.abs(x - from.x),
              height: Math.abs(y - from.y),
            };
            start.current = null;
            if (chosen.width && chosen.height) {
              setBox({
                left: (chosen.x / node.naturalWidth) * 100 + "%",
                top: (chosen.y / node.naturalHeight) * 100 + "%",
                width: (chosen.width / node.naturalWidth) * 100 + "%",
                height: (chosen.height / node.naturalHeight) * 100 + "%",
              });
              setRegion(chosen);
              onRegion?.(chosen);
            }
          }}
        />
        {box && (
          <div
            aria-hidden="true"
            style={{
              ...box,
              position: "absolute",
              pointerEvents: "none",
              border: "2px solid var(--devdesk-accent)",
              background: "rgba(113,97,197,.14)",
            }}
          />
        )}
      </ImageViewport>
      <p>
        {region
          ? `原图区域 (${region.x}, ${region.y}) · ${region.width} × ${region.height}`
          : selecting
            ? "拖动框选原图区域"
            : "拖动移动图片，长按加减按钮连续缩放"}
      </p>
    </div>
  );
}

export type SealMaterials = (
  projectId: string,
  files: MaterialRef[],
  commandId: string,
) => Promise<MaterialRef[]>;

type Batch = { file: File; parent?: MaterialRef; commandId: string }[];
export function MaterialPicker({
  projectId,
  purpose,
  value,
  onChange,
  multiple = true,
  paged = false,
  label = "添加材料",
  accept = ".xlsx,.docx,.pdf,.csv,.txt,.md,.json,.png,.jpeg,.jpg",
  disabled = false,
  onRegion,
  onBusyChange,
}: {
  projectId: string;
  purpose: string;
  value: MaterialRef[];
  onChange: (next: MaterialRef[]) => void;
  multiple?: boolean;
  /** Parent seals large collections in pages instead of sending one input list. */
  paged?: boolean;
  label?: string;
  accept?: string;
  disabled?: boolean;
  onRegion?: (region: MaterialRegion) => void;
  onBusyChange?: (busy: boolean) => void;
}) {
  const [busy, setBusy] = useState(false);
  const [status, setStatus] = useState("");
  const [error, setError] = useState("");
  const [retry, setRetry] = useState<Batch>();
  const [preview, setPreview] = useState<string>();
  const [versions, setVersions] = useState<Record<string, MaterialRef>>({});
  const controller = useRef<AbortController | null>(null);
  useEffect(
    () => () => {
      controller.current?.abort();
    },
    [projectId, purpose],
  );
  const domain = useContext(DomainProvider);
  const blocked = disabled || busy || !projectId;
  const canPasteImage =
    !accept || /image\/|\.(?:png|jpe?g)\b|\*\/\*/i.test(accept);
  if (domain?.isolated && !domain.canRequest?.("material.begin")) return null;

  async function run(files: Batch) {
    if (blocked || !files.length || controller.current) return;
    const abort = new AbortController();
    controller.current = abort;
    setBusy(true);
    onBusyChange?.(true);
    setError("");
    setRetry(undefined);
    const output: MaterialRef[] = [];
    try {
      for (const [index, item] of files.entries()) {
        setStatus(`上传 ${index + 1}/${files.length} · ${item.file.name}`);
        output.push(
          await uploadMaterial(projectId, item.file, purpose, {
            ...item,
            signal: abort.signal,
          }),
        );
      }
      if (!abort.signal.aborted) {
        const parent = files[0].parent;
        if (parent) {
          setVersions((prior) => ({
            ...prior,
            [output[0].material_id]: parent,
          }));
          onChange(
            value.map((ref) =>
              ref.material_id === parent.material_id ? output[0] : ref,
            ),
          );
        } else onChange(multiple ? [...value, ...output] : output);
        setStatus(`已接收并核验 ${output.length} 个文件`);
      }
    } catch (e) {
      if (paged && output.length) onChange([...value, ...output]);
      if (abort.signal.aborted) {
        setStatus("已取消上传");
      } else {
        setError(String(e));
        setRetry(paged ? files.slice(output.length) : files);
        setStatus("");
      }
    } finally {
      controller.current = null;
      setBusy(false);
      onBusyChange?.(false);
    }
  }
  function select(files: File[], parent?: MaterialRef) {
    if (!multiple || parent) files = files.slice(0, 1);
    if (!paged && !parent && value.length + files.length > 32) {
      setError("每次最多选择 32 份材料");
      return;
    }
    const retained = multiple ? value.filter((item) => item !== parent) : [];
    const total = [...retained, ...files].reduce(
      (sum, item) => sum + item.size,
      0,
    );
    if (files.some((file) => file.size > 64 * 1024 * 1024)) {
      setError("单个文件不能超过 64 MiB");
      return;
    }
    if (!paged && total > 64 * 1024 * 1024) {
      setError("所选材料总量不能超过 64 MiB");
      return;
    }
    if (
      files.some(
        (file) =>
          accept &&
          !accept.split(",").some((filter) => {
            const type = filter.trim().toLowerCase();
            return (
              type === "*/*" ||
              (type.startsWith(".")
                ? file.name.toLowerCase().endsWith(type)
                : type.endsWith("/*")
                  ? file.type.startsWith(type.slice(0, -1))
                  : type === file.type)
            );
          }),
      )
    ) {
      setError("请选择可接受的文件格式");
      return;
    }
    void run(
      files.map((file) => ({ file, parent, commandId: crypto.randomUUID() })),
    );
  }
  return (
    <div
      className={paged ? "material-picker paged-materials" : "material-picker"}
      role="group"
      tabIndex={canPasteImage && !blocked ? 0 : undefined}
      onDragOver={paged ? (e) => e.preventDefault() : undefined}
      onDrop={
        paged
          ? (e) => {
              e.preventDefault();
              if (!blocked) select(Array.from(e.dataTransfer.files));
            }
          : undefined
      }
      onPaste={(e) => {
        if (blocked || !e.clipboardData.files.length) return;
        e.preventDefault();
        select(
          Array.from(e.clipboardData.files),
          !multiple ? value[0] : undefined,
        );
      }}
    >
      <label>
        {label}
        {paged && (
          <span aria-hidden="true">
            {value.length ? "继续添加文件" : "选择文件"}
          </span>
        )}
        <input
          type="file"
          multiple={multiple}
          aria-label={paged ? label : undefined}
          accept={accept}
          disabled={blocked}
          onChange={(e) => {
            select(
              Array.from(e.currentTarget.files ?? []),
              !multiple ? value[0] : undefined,
            );
            e.currentTarget.value = "";
          }}
        />
      </label>
      {canPasteImage && !blocked && <small>选中此处可粘贴图片</small>}
      {status && <small role="status">{status}</small>}
      {error && <small role="alert">{error}</small>}
      {busy && (
        <button type="button" onClick={() => controller.current?.abort()}>
          取消上传
        </button>
      )}
      {retry && (
        <button
          type="button"
          disabled={blocked}
          onClick={() => void run(retry)}
        >
          重试上传
        </button>
      )}
      {value.map((item, index) => (
        <div key={item.material_id}>
          <MaterialDownload material={item} disabled={blocked} />
          <small title={item.sha256}>
            第 {item.revision} 版 · {item.size.toLocaleString()} 字节 ·{" "}
            {item.sha256.slice(0, 12)}
          </small>
          {(item.media_type.startsWith("image/") ||
            item.media_type.startsWith("text/")) && (
            <button
              type="button"
              onClick={() =>
                setPreview(
                  preview === item.material_id ? undefined : item.material_id,
                )
              }
            >
              {preview === item.material_id ? "收起" : "预览"}
            </button>
          )}
          {multiple && (
            <label>
              换版
              <input
                type="file"
                accept={accept}
                disabled={blocked}
                onChange={(e) => {
                  select(Array.from(e.currentTarget.files ?? []), item);
                  e.currentTarget.value = "";
                }}
              />
            </label>
          )}
          <button
            type="button"
            disabled={blocked}
            aria-label={"移除 " + item.name}
            onClick={() => onChange(value.filter((_, i) => i !== index))}
          >
            移除
          </button>
          {versions[item.material_id] && (
            <details>
              <summary>对比上一版</summary>
              <p>
                {versions[item.material_id].sha256 === item.sha256
                  ? "文件内容相同"
                  : "文件内容已变化"}
              </p>
              <ul>
                {[versions[item.material_id], item].map((file) => (
                  <li key={file.material_id}>
                    第 {file.revision} 版 · {file.size.toLocaleString()} 字节 ·{" "}
                    <code>{file.sha256.slice(0, 12)}</code>{" "}
                    <MaterialDownload material={file} disabled={blocked} />
                  </li>
                ))}
              </ul>
            </details>
          )}
          {preview === item.material_id && (
            <Preview material={item} onRegion={onRegion} />
          )}
        </div>
      ))}
    </div>
  );
}
