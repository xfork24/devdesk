import { ActionButton, ActionForm } from "../sdk/ActionFeedback";
import { observations } from "./improvement-labels";
import type { ImprovementPreferences } from "./improvement-preferences";

const options = {
  provide: "把已分类的通用经验提供给其他项目里的同一 Agent",
  receive: "参考同一 Agent 在其他项目的通用经验",
  auto_reflect: "新建个人工作方法时，默认在失败后自动反思",
  auto_adopt: "新建个人工作方法时，默认在独立验收通过后自动采用",
};

/** What the project shares with others, and the defaults for new personal methods. */
export function ImprovementSharing({
  preferences,
}: {
  preferences: ImprovementPreferences;
}) {
  const { data, allowed, busy, save } = preferences;
  if (!data || !allowed) return null;
  return (
    <section aria-label="跨项目经验">
      <h3>跨项目经验</h3>
      <ActionForm
        key={JSON.stringify(data)}
        onSubmit={(event) => {
          event.preventDefault();
          const form = new FormData(event.currentTarget);
          void save({
            ...Object.fromEntries(
              Object.keys(options).map((key) => [key, form.has(key)]),
            ),
            blocked: form.getAll("blocked"),
          });
        }}
      >
        {Object.entries(options).map(([key, label]) => (
          <label className="improvement-check" key={key}>
            <input type="checkbox" name={key} defaultChecked={data[key]} />
            {label}
          </label>
        ))}
        <details>
          <summary>不接收的经验</summary>
          {Object.entries(observations).map(([key, label]) => (
            <label className="improvement-check" key={key}>
              <input
                type="checkbox"
                name="blocked"
                value={key}
                defaultChecked={data.blocked?.includes(key)}
              />
              {label}
            </label>
          ))}
        </details>
        <ActionButton type="submit" disabled={busy}>
          保存经验设置
        </ActionButton>
      </ActionForm>
    </section>
  );
}
