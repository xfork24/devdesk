// One command at a time, frozen with its identity until somebody knows what became of it. A
// second click cannot start another one, and a repeat sends exactly the same command, which the
// server answers with the first receipt if it has taken effect.
import { useCallback, useMemo, useRef, useState } from "react";
import type { Row } from "../../sdk/rpc-types";
import { CallError } from "./transport";

export type Attempt = {
  /** What the person did, for the messages: "批准退款 4,000 CNY". */
  label: string;
  send: () => Promise<Row>;
  /** What to say once it is done. The receipt is the server's answer. */
  done: (receipt: Row) => string;
};

export type CommandState = {
  phase: "idle" | "sending" | "done" | "refused" | "not_applied" | "unknown";
  label?: string;
  message?: string;
  code?: string;
  /** This has been sent before without an answer. */
  repeated?: boolean;
};

export type Command = {
  state: CommandState;
  /** Whether another command has to wait. */
  held: boolean;
  /** `prepare` looks at the current state first. `undefined`: nothing is to be sent. */
  start: (prepare: () => Promise<Attempt | undefined>) => Promise<boolean>;
  repeat: () => void;
  dismiss: () => void;
};

export function useCommand(settled?: () => void): Command {
  const [state, setState] = useState<CommandState>({ phase: "idle" });
  const busy = useRef(false);
  const attempt = useRef<Attempt | undefined>(undefined);

  const run = useCallback(
    async (repeated: boolean) => {
      const current = attempt.current;
      if (!current) return false;
      const { label } = current;
      setState({ phase: "sending", label, repeated });
      try {
        const receipt = await current.send();
        attempt.current = undefined;
        setState({ phase: "done", label, message: current.done(receipt) });
        settled?.();
        return true;
      } catch (e) {
        const { outcome, code } =
          e instanceof CallError
            ? e
            : new CallError("no_answer", "unknown" as const);
        // Only a definite answer ends the command. Otherwise its identity is kept for a repeat.
        if (outcome === "refused") attempt.current = undefined;
        setState({ phase: outcome, label, code, repeated });
        settled?.();
        return false;
      }
    },
    [settled],
  );

  const start = useCallback(
    async (prepare: () => Promise<Attempt | undefined>) => {
      // Set before the first await, so that a double click does one thing.
      if (busy.current || attempt.current) return false;
      busy.current = true;
      try {
        setState({ phase: "sending" });
        const next = await prepare();
        if (!next) {
          setState({ phase: "idle" });
          return false;
        }
        attempt.current = next;
        return await run(false);
      } catch (e) {
        // The look at the current state failed. Nothing has been sent.
        const code = e instanceof CallError ? e.code : "unchecked";
        setState({
          phase: "refused",
          code: code === "no_answer" ? "unchecked" : code,
        });
        settled?.();
        return false;
      } finally {
        busy.current = false;
      }
    },
    [run, settled],
  );

  const repeat = useCallback(() => {
    if (busy.current || !attempt.current) return;
    busy.current = true;
    void run(true).finally(() => {
      busy.current = false;
    });
  }, [run]);

  const dismiss = useCallback(() => {
    if (busy.current) return;
    attempt.current = undefined;
    setState({ phase: "idle" });
  }, []);

  const held = ["sending", "unknown", "not_applied"].includes(state.phase);
  return useMemo(
    () => ({ state, held, start, repeat, dismiss }),
    [state, held, start, repeat, dismiss],
  );
}
