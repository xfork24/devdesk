import { useContext, type ReactNode } from "react";
import { ActionButton } from "../sdk/ActionFeedback";
import { DomainProvider } from "../sdk/context";
import type { Row } from "../sdk/rpc-types";
import { findingStatuses } from "./improvement-labels";

/** The settings of the runtimes, where a person signs in. */
export const RUNTIME_SETTINGS = "runtime-settings";

/** Leads to the login of the runtimes, from any page. */
function LoginEntry() {
  const domain = useContext(DomainProvider);
  return (
    <ActionButton
      type="button"
      onClick={() => {
        const here = document.getElementById(RUNTIME_SETTINGS);
        if (here) here.scrollIntoView({ block: "start" });
        else if (domain) domain.navigate({ view: "settings" });
        else location.assign(`/?view=settings#${RUNTIME_SETTINGS}`);
      }}
    >
      去登录
    </ActionButton>
  );
}

/** Why an agent of the platform cannot work yet, and where to change that. */
export function AgentWait({
  wait,
  children,
}: {
  /** `state`, `reason`, and `resume` when the Host says what happens next. */
  wait?: Row | null;
  children?: ReactNode;
}) {
  if (!wait) return null;
  return (
    <div className="agent-wait" role="status">
      <p>
        {findingStatuses[wait.state] || "暂时不能开始"} ·{" "}
        {wait.reason || "未说明原因"}
        {wait.resume && <> · {wait.resume}</>}
        {children && <> · {children}</>}
      </p>
      {wait.state === "waiting_credentials" && <LoginEntry />}
    </div>
  );
}
