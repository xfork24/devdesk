import { type MaterialRef, type Row, displayText } from "@devdesk/web-sdk";
import {
  ManagerSection,
  MarkdownPreview,
  MaterialDownload,
} from "@devdesk/web-kit";

import { readableParts, readerFields } from "./featureRequestData";

function RequestText({ label, value }: { label: string; value: unknown }) {
  const { lead, items } = readableParts(value);
  if (!lead && !items.length) return null;
  return (
    <section className="sd-request-field">
      <h4>{label}</h4>
      {lead && <p>{displayText(lead)}</p>}
      {items.length > 0 && (
        <ol>
          {items.map((item, index) => (
            <li key={index}>{displayText(item)}</li>
          ))}
        </ol>
      )}
    </section>
  );
}

/** What was asked for, in the words a person needs to judge the result. */
export function FeatureRequest({ data }: { data?: Row }) {
  if (!data) return null;
  const materials: MaterialRef[] = data.materials || [];
  const texts = [
    ...readerFields.map(([key, label]) => ({ label, value: data[key] })),
    { label: "要修复的问题", value: data.repair_of?.defect },
  ].filter(({ value }) => {
    const { lead, items } = readableParts(value);
    return !!lead || items.length > 0;
  });
  if (!data.initial_requirement && !texts.length && !materials.length)
    return null;
  const note = [
    data.origin?.kind === "delegated" && "由其他项目委托",
    materials.length > 0 && `${materials.length} 份材料`,
  ]
    .filter(Boolean)
    .join(" · ");
  return (
    <ManagerSection title="需求" note={note}>
      {data.initial_requirement && (
        <MarkdownPreview text={data.initial_requirement} />
      )}
      {texts.map((field) => (
        <RequestText key={field.label} {...field} />
      ))}
      {materials.length > 0 && (
        <section className="sd-request-field">
          <h4>材料</h4>
          {materials.map((material) => (
            <div key={material.material_id}>
              <MaterialDownload material={material} />
            </div>
          ))}
        </section>
      )}
    </ManagerSection>
  );
}
