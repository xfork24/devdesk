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

export type Params = Record<string, string | null>;
export const resetConversation = {
  discussion_owner: null,
  origin_session: null,
  origin_turn: null,
};
export function returnToWorkflow(params: Params) {
  return {
    ...resetConversation,
    tab: "execution",
    session_id: params.origin_session || null,
    turn_id: params.origin_turn || null,
    detail: params.detail === "discussion" ? null : params.detail || null,
  };
}

export function discussionTarget(params: Params, location: WorkflowLocation) {
  return {
    tab: "discussion",
    discussion_owner: location.owner_id,
    session_id: location.session_id || null,
    turn_id: location.turn_id || null,
    origin_session: params.session_id || null,
    origin_turn: params.turn_id || null,
  };
}
