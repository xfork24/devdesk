import { useContext, useState } from "react";
import { DomainProvider } from "../sdk/context";
import type { Request, Row } from "../sdk/rpc-types";
import { useReading } from "./reading-state";

export interface ImprovementPreferences {
  /** What is in force, also when the project never saved anything. */
  data?: Row;
  diagnosis?: Row;
  error: string;
  busy: boolean;
  allowed: boolean;
  /** Changes the named settings and keeps every other one. */
  save: (change: Row) => Promise<boolean>;
}

/** The improvement settings of one project. Every form saves them through here, so that
 * none drops a setting it does not show. */
export function useImprovementPreferences(
  request: Request,
  projectId: string,
  revision: number,
  onSaved: () => void,
): ImprovementPreferences {
  const domain = useContext(DomainProvider);
  const allowed =
    !domain?.isolated ||
    !!domain.canRequest?.("workflow.improvement.experience");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const read = useReading(
    request,
    "query.workflow_improvement",
    { project_id: projectId, view: "experience" },
    true,
    revision,
  );
  // The last known settings stay on screen while they are read again.
  const [held, setHeld] = useState<Row>();
  if (read.value && read.value !== held) setHeld(read.value);
  const current = read.value ?? held;
  async function save(change: Row): Promise<boolean> {
    if (!current || busy) return false;
    setBusy(true);
    setError("");
    const preferences: Row = { ...current.data, ...change };
    if (!preferences.diagnosis_runtime) delete preferences.diagnosis_runtime;
    if (!preferences.repair_project) delete preferences.repair_project;
    try {
      await request("workflow.improvement.experience", {
        project_id: projectId,
        command_id: crypto.randomUUID(),
        target: projectId,
        expected_revision: current.revision,
        payload: { preferences },
      });
      return true;
    } catch (failure) {
      setError(String(failure));
      return false;
    } finally {
      setBusy(false);
      onSaved();
    }
  }
  return {
    data: current?.data,
    diagnosis: current?.diagnosis,
    error: error || read.error || "",
    busy,
    allowed,
    save,
  };
}
