import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { DelegationReadinessDialog } from "../kit/DelegationReadinessDialog";
import type { DelegationReadiness, DelegationRequest } from "../sdk/context";
import { RpcError, type Request } from "../sdk/rpc-types";
import { rpc } from "./workbench-domain";

type Prompt = {
  target: DelegationRequest;
  finish: (readiness: DelegationReadiness) => void;
};

const request: Request = (method, params = {}, options = {}) =>
  rpc(method, params, options.signal);

/** The prompt a mounted domain page may ask for. The shell shows it with its own
 * session; the page only learns whether anything is still missing. */
export function useDelegationReadiness(
  projectId: string,
  domainId: string,
  epoch: number,
) {
  const [prompt, setPrompt] = useState<Prompt>();
  const open = useRef<Prompt>(undefined);
  const settle = useCallback((readiness: DelegationReadiness) => {
    open.current?.finish(readiness);
    open.current = undefined;
    setPrompt(undefined);
  }, []);
  useEffect(
    () => () => settle({ ready: false, authorized: false }),
    [settle, projectId],
  );
  const authorizeDelegation = useCallback(
    (target: DelegationRequest) =>
      new Promise<DelegationReadiness>((finish, refuse) => {
        if (!projectId || open.current) {
          refuse(new RpcError("busy", "请先选择项目，或处理完已打开的授权。"));
          return;
        }
        open.current = { target, finish };
        setPrompt(open.current);
      }),
    [projectId],
  );
  const dialog = useMemo(
    () =>
      prompt ? (
        <DelegationReadinessDialog
          request={request}
          projectId={projectId}
          domainId={domainId}
          epoch={epoch}
          target={prompt.target}
          close={settle}
        />
      ) : null,
    [prompt, projectId, domainId, epoch, settle],
  );
  return { authorizeDelegation, dialog };
}
