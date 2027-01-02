import { useContext } from "react";
import { ActionButton } from "../sdk/ActionFeedback";
import { DomainProvider } from "../sdk/context";
import type { Row } from "../sdk/rpc-types";
import { requestNextStep } from "./improvement-next-step";

export function ImprovementNextStep(props: {
  data: Row;
  projectId: string;
  inFinding?: boolean;
}) {
  const domain = useContext(DomainProvider);
  const next = requestNextStep(props.data, props.projectId, props.inFinding);
  if (!next) return null;
  const { view, project, params } = next;
  // The settings name the project in a parameter of their own.
  const target = view === "settings" ? undefined : project;
  return (
    <div className="actions" role="status">
      <span>{next.message}</span>
      {next.label &&
        (domain ? (
          <ActionButton
            type="button"
            onClick={() => domain.navigate({ view, project: target, params })}
          >
            {next.label}
          </ActionButton>
        ) : (
          <a
            href={`/?${new URLSearchParams({ view, ...(target ? { project_id: target } : {}), ...params })}`}
          >
            {next.label}
          </a>
        ))}
    </div>
  );
}
