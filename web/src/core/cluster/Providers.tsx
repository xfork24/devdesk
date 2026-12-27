// Reads and changes the policy for the recognition providers of this deployment.
import { useState } from "react";
import type { Row } from "../../sdk/rpc-types";
import { ClusterProviders } from "../ClusterProviders";
import { useCommand } from "./command";
import { Outcome, type Session } from "./parts";
import { CallError } from "./transport";
import { errorText } from "./wording";

export function Providers({ session }: { session: Session }) {
  const { transport } = session;
  const [id, setId] = useState("");
  const [step, setStep] = useState("0");
  const [current, setCurrent] = useState<Row>();
  const [error, setError] = useState("");
  const [reading, setReading] = useState(false);
  const command = useCommand();
  const binding = id ? { request_id: id, step: Number(step) } : {};

  async function read() {
    setReading(true);
    setError("");
    command.dismiss();
    try {
      setCurrent(await transport.call("providers", binding));
    } catch (e) {
      setCurrent(undefined);
      setError(errorText(e instanceof CallError ? e.code : "no_answer"));
    } finally {
      setReading(false);
    }
  }

  function save(policy: Row) {
    const params = {
      ...binding,
      expected_revision: current?.revision,
      policy,
    };
    void command.start(() =>
      Promise.resolve({
        label: "保存 OCR 策略",
        send: async () => {
          const next = await transport.call("providers.update", params);
          setCurrent(next);
          return next;
        },
        done: (next) => `策略版本 ${next.revision}`,
      }),
    );
  }

  return (
    <section aria-labelledby="providers">
      <h2 id="providers">OCR 部署策略</h2>
      <form
        className="cluster-filters"
        onSubmit={(event) => {
          event.preventDefault();
          void read();
        }}
      >
        <label>
          调用编号（可选）
          <input
            value={id}
            autoComplete="off"
            onChange={(event) => setId(event.target.value.trim())}
          />
        </label>
        <label>
          OCR 步骤
          <input
            type="number"
            min={0}
            step={1}
            required
            value={step}
            onChange={(event) => setStep(event.target.value)}
          />
        </label>
        <button className="primary" disabled={reading || command.held}>
          读取部署策略
        </button>
      </form>
      <Outcome command={command} />
      {error && <p role="alert">{error}</p>}
      {reading && <p role="status">正在读取…</p>}
      {current && (
        <ClusterProviders
          key={current.revision}
          current={current}
          busy={command.held}
          save={save}
        />
      )}
    </section>
  );
}
