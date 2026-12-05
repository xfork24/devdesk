import type { Request, Row } from "../sdk/rpc-types";
import { MarkdownPreview } from "./configuration-ui";
import { ConversationMessageHeading } from "./ConversationContent";
import { experienceMessages } from "./conversation-events";
import { ReadState, ReadableValue, WorkflowMaterialLink } from "./reading";
import { useReading } from "./reading-state";
import { materialTitle } from "./workflow-material";

export function ExperienceSnapshot({
  detail,
  request,
}: {
  detail: Row;
  request: Request;
}) {
  const { entry } = detail;
  const captured = experienceMessages(detail);
  const projectId: string = entry.project_id;
  const ownerId: string = entry.feature_id || entry.work_owner?.id || projectId;
  const needsFrozenInput =
    !!entry.step_execution_id &&
    !captured.some((message) => message.kind === "user");
  const hasInputSources = captured.some((message) =>
    Object.values(message.inputSources || {}).some(
      (source) => source?.source_output_id || source?.binding?.material_ref,
    ),
  );
  const task = useReading(
    request,
    "query.execution_task",
    { project_id: projectId, turn_id: entry.turn_id },
    (needsFrozenInput || hasInputSources) && !!entry.turn_id,
  );
  const renderedInput = task.value?.task?.rendered_input;
  const messages =
    needsFrozenInput && typeof renderedInput === "string"
      ? experienceMessages({ ...detail, turn_input: renderedInput })
      : captured;
  const outputs = useReading(
    request,
    "query.workflow_materials",
    {
      project_id: projectId,
      owner_id: ownerId,
      execution_id: entry.step_execution_id,
      limit: 100,
    },
    entry.kind === "conversation_completed" &&
      !!entry.step_execution_id &&
      !!entry.turn_id,
  );
  const inputLinks = new Map<string, string>();
  for (const message of messages) {
    for (const [port, source] of Object.entries(message.inputSources || {})) {
      const id = source?.source_output_id || source?.binding?.material_ref;
      if (id) {
        inputLinks.set(
          id,
          materialTitle(
            task.value?.input_material_names?.[id],
            source.binding?.source?.step,
            port,
          ),
        );
      }
    }
  }
  for (const document of detail.documents || []) {
    if (document.project_id === projectId && document.id) {
      inputLinks.set(
        document.id,
        materialTitle(document.title, undefined, document.kind),
      );
    }
  }
  const outputLinks = (outputs.value?.records || []).filter(
    (output: Row) =>
      output.turn_id === entry.turn_id &&
      (!entry.session_id || output.session_id === entry.session_id),
  );
  const firstUser = messages.findIndex((message) => message.kind === "user");
  const lastAgent = messages.reduce(
    (last, message, index) => (message.kind === "assistant" ? index : last),
    -1,
  );
  const materials = (
    direction: "input" | "output",
    links: Iterable<readonly [string, string]>,
    materialOwner: string,
  ) => {
    const rows = Array.from(links);
    const title = direction === "input" ? "输入材料" : "输出材料";
    return (
      rows.length > 0 && (
        <nav className="experience-material-links" aria-label={title}>
          <strong>{title}</strong>
          <ul>
            {rows.map(([id, name]) => (
              <li key={id}>
                <WorkflowMaterialLink
                  direction={direction}
                  name={name}
                  projectId={projectId}
                  ownerId={materialOwner}
                  target={{ feature_id: materialOwner, output_id: id }}
                />
              </li>
            ))}
          </ul>
        </nav>
      )
    );
  };
  const inputMaterials = materials("input", inputLinks, projectId);
  const outputMaterials = materials(
    "output",
    outputLinks.map((output: Row) => [
      output.id,
      materialTitle(output.delivery_name, output.step_name, output.port),
    ]),
    ownerId,
  );
  return (
    <div className="experience-transcript" aria-label="快照对话">
      {firstUser < 0 && inputMaterials}
      {messages.map((message, index) => (
        <article
          key={message.id || index}
          className={`experience-message conversation-bubble ${message.kind === "assistant" ? "assistant" : "user"}`}
          aria-label={message.label}
        >
          <ConversationMessageHeading
            label={message.label}
            timestamp={message.time}
          />
          {message.text && <MarkdownPreview text={message.text} />}
          {message.details !== undefined && (
            <ReadableValue value={message.details} />
          )}
          {index === firstUser && inputMaterials}
          {index === lastAgent && outputMaterials}
        </article>
      ))}
      {lastAgent < 0 && outputMaterials}
      {needsFrozenInput && (task.loading || task.error) && (
        <ReadState {...task} />
      )}
      {(outputs.loading || outputs.error) && <ReadState {...outputs} />}
      {!messages.length && !inputMaterials && !outputMaterials && (
        <p className="muted">此快照没有保存对话正文。</p>
      )}
      {lastAgent >= 0 &&
        messages[lastAgent].hasOutputs &&
        !outputs.loading &&
        !outputs.error &&
        !outputLinks.length && (
          <p className="muted">该轮没有可打开的输出材料。</p>
        )}
    </div>
  );
}
