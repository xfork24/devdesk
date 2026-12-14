import { MaterialPicker } from "./MaterialPicker";
import type { MaterialRef } from "../sdk/materials";
import { useId, useState } from "react";
import { ActionButton } from "../sdk/ActionFeedback";
import { displayText } from "../sdk/display-text";
import type { Row } from "../sdk/rpc-types";

type Question = {
  id: string;
  question: string;
  options: string[];
  option_descriptions?: Record<string, string>;
  detail?: string;
  multi_select?: boolean;
};

type Answer = {
  id: string;
  selected: string[];
  custom: string | null;
};

export function InteractionQuestions({
  interaction,
  projectId,
  purpose,
  onAnswer,
}: {
  interaction: Row;
  projectId?: string;
  purpose?: string;
  onAnswer: (
    answer: {
      kind: "user_questions";
      cancelled: boolean;
      answers: Answer[];
    },
    materials?: MaterialRef[],
  ) => Promise<void>;
}) {
  const name = useId();
  const [materials, setMaterials] = useState<MaterialRef[]>([]);
  const [uploading, setUploading] = useState(false);
  const [draft, setDraft] = useState<Record<string, Partial<Answer>>>({});
  const [busy, setBusy] = useState(false);
  const [submitted, setSubmitted] = useState(false);
  const [error, setError] = useState("");
  const questions: Question[] = interaction.questions;
  const answers = questions.map(({ id }) => ({
    id,
    selected: draft[id]?.selected ?? [],
    custom: draft[id]?.custom?.trim() || null,
  }));
  const ready =
    answers.length > 0 &&
    answers.every(({ selected, custom }) => selected.length > 0 || custom);

  async function submit(cancelled: boolean) {
    if (busy || uploading || (!cancelled && !ready)) return;
    setBusy(true);
    setError("");
    try {
      await onAnswer(
        {
          kind: "user_questions",
          cancelled,
          answers: cancelled ? [] : answers,
        },
        cancelled || materials.length === 0 ? undefined : materials,
      );
      setSubmitted(true);
    } catch (e) {
      setError(String(e));
    } finally {
      setBusy(false);
    }
  }

  if (submitted) return <p role="status">已处理本次问题</p>;

  return (
    <form
      aria-label="回答 Agent"
      onSubmit={(event) => {
        event.preventDefault();
        void submit(false);
      }}
    >
      {questions.map((question) => {
        const { id } = question;
        const fieldName = `${name}-${id}`;
        const selected = draft[id]?.selected ?? [];
        return (
          <fieldset key={id} disabled={busy}>
            <legend>{displayText(question.question)}</legend>
            {question.detail && <p>{displayText(question.detail)}</p>}
            {question.options.map((option, index) => {
              const description = question.option_descriptions?.[option];
              const descriptionId = `${fieldName}-option-${index}`;
              return (
                <div key={option}>
                  <label>
                    <input
                      type={question.multi_select ? "checkbox" : "radio"}
                      name={fieldName}
                      value={option}
                      checked={selected.includes(option)}
                      aria-describedby={description ? descriptionId : undefined}
                      onChange={({ currentTarget: { checked } }) =>
                        setDraft((old) => ({
                          ...old,
                          [id]: {
                            ...old[id],
                            selected: question.multi_select
                              ? checked
                                ? [...selected, option]
                                : selected.filter((value) => value !== option)
                              : [option],
                          },
                        }))
                      }
                    />
                    {displayText(option)}
                  </label>
                  {description && (
                    <small id={descriptionId}>{displayText(description)}</small>
                  )}
                </div>
              );
            })}
            <label>
              {question.options.length ? "补充说明（可选）" : "你的回答"}
              <input
                type="text"
                value={draft[id]?.custom ?? ""}
                onChange={({ currentTarget: { value } }) =>
                  setDraft((old) => ({
                    ...old,
                    [id]: { ...old[id], custom: value },
                  }))
                }
              />
            </label>
          </fieldset>
        );
      })}
      {projectId && purpose && (
        <MaterialPicker
          projectId={projectId}
          purpose={purpose}
          label="附上本次答复的材料"
          disabled={busy}
          value={materials}
          onChange={setMaterials}
          onBusyChange={setUploading}
        />
      )}
      <div className="actions">
        <ActionButton type="submit" disabled={busy || uploading || !ready}>
          提交回答
        </ActionButton>
        <ActionButton
          type="button"
          disabled={busy || uploading}
          onClick={() => void submit(true)}
        >
          取消
        </ActionButton>
      </div>
      {error && <p role="alert">{displayText(error)}</p>}
    </form>
  );
}
