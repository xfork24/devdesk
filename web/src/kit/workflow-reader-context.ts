import { createContext } from "react";

export type WorkflowLocation = {
  kind: "round" | "step" | "delivery" | "task-view";
  owner_id: string;
  session_id?: string;
  turn_id?: string;
  execution_id?: string;
  instance_id?: string;
  output_id?: string;
  session_missing?: string;
};

// The engineering package has its own full workspace router. Other package
// pages and operations can open the same evidence without changing projects.
export const WorkflowReaderContext = createContext<
  ((location: WorkflowLocation) => void) | undefined
>(undefined);
