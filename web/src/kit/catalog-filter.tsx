// The source filter and badge of catalog lists.
import { ActionButton } from "../sdk/ActionFeedback";
import {
  abbreviations,
  type CatalogPackage,
  type SourceTag,
} from "./catalog-source";

export function SourceBadge({ tag }: { tag?: SourceTag }) {
  if (!tag) return null;
  return (
    <em className="configuration-source" title={tag.title}>
      {tag.label}
    </em>
  );
}

/** All sources, each enabled package, the platform and what people made. */
export function SourceFilter({
  packages,
  filter,
  onChoose,
}: {
  packages: readonly CatalogPackage[];
  filter: string;
  onChoose: (source: string) => void;
}) {
  const labels = abbreviations(packages.map(({ id }) => id));
  const options = [
    ["", "全部", "所有来源"],
    ...packages.map((entry) => [
      entry.id,
      labels[entry.id],
      `${entry.title || entry.id}（${entry.id}）`,
    ]),
    ["core", "Core", "平台内置"],
    ["custom", "Custom", "自建"],
  ];
  return (
    <div className="configuration-source-filter" role="group" aria-label="来源">
      {options.map(([value, label, title]) => (
        <ActionButton
          key={value}
          type="button"
          title={title}
          aria-pressed={filter === value}
          className={filter === value ? "selected" : ""}
          onClick={() => onChoose(value)}
        >
          {label}
        </ActionButton>
      ))}
    </div>
  );
}
