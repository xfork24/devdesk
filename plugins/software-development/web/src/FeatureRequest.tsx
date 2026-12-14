import type { MaterialRef, Row } from "@devdesk/web-sdk";
import { MaterialDownload } from "@devdesk/web-kit";

import { requestFields } from "./featureRequestData";

export function FeatureRequest({ data }: { data: Row }) {
  if (!data) return null;
  const materials: MaterialRef[] = data.materials || [];
  return (
    <details className="panel">
      <summary>
        原始需求
        {data.request_revision ? " · 修订 " + data.request_revision : ""}
        {materials.length ? " · " + materials.length + " 份材料" : ""}
      </summary>
      {data.origin?.kind === "delegated" && (
        <p>
          受托工作 · {data.origin.source_project} / {data.origin.delegation_id}
        </p>
      )}
      <p style={{ whiteSpace: "pre-wrap" }}>{data.initial_requirement}</p>
      {requestFields.map(([key, label]) =>
        data[key] ? (
          <div key={key}>
            <strong>{label}</strong>
            <p style={{ whiteSpace: "pre-wrap" }}>
              {typeof data[key] === "string"
                ? data[key]
                : JSON.stringify(data[key], null, 2)}
            </p>
          </div>
        ) : null,
      )}
      {data.repair_of && (
        <p>
          修复委托 {data.repair_of.delegation_id} · {data.repair_of.defect}
        </p>
      )}
      {materials.map((material) => (
        <div key={material.material_id}>
          <MaterialDownload material={material} />
          <span className="muted">
            {" "}
            修订 {material.revision} · {material.purpose} ·{" "}
            {material.sha256.slice(0, 12)}
          </span>
        </div>
      ))}
    </details>
  );
}
