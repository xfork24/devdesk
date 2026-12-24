import { useCallback, useMemo, type ComponentProps } from "react";
import { ServiceWorkbench } from "../kit/ServiceWorkbench";
import type { DelegationRequest } from "../sdk/context";
import type { Row } from "../sdk/rpc-types";
import { serviceRequest } from "./service-request";
import { useDelegationReadiness } from "./use-delegation-readiness";
import { rpc } from "./workbench-domain";

/** The standard form for one service of an installed package, with the
 * authorizations and the choice of packages only the shell can offer. */
export function ServiceCall({
  domainId,
  epoch,
  ...props
}: Omit<
  ComponentProps<typeof ServiceWorkbench>,
  "request" | "authorizeDelegation" | "exampleOrigin" | "epoch"
> & { domainId: string; epoch: number }) {
  const request = useMemo(
    () => serviceRequest(domainId, epoch),
    [domainId, epoch],
  );
  const { authorizeDelegation, dialog } = useDelegationReadiness(
    props.projectId,
    domainId,
    epoch,
  );
  const authorize = useCallback(
    async (target: DelegationRequest) => {
      // Only a service that declares the check can answer it.
      const { domains } = await rpc<{ domains: Row[] }>(
        "query.domain.services",
      );
      const checked = domains
        .find(({ domain }) => domain === domainId)
        ?.services.some(
          (row: Row) =>
            row.id === target.service &&
            row.version === target.version &&
            row.preflight,
        );
      return checked
        ? authorizeDelegation(target)
        : { ready: true, authorized: true };
    },
    [authorizeDelegation, domainId],
  );
  return (
    <>
      <ServiceWorkbench
        {...props}
        request={request}
        epoch={epoch}
        authorizeDelegation={authorize}
        exampleOrigin={location.origin}
      />
      {dialog}
    </>
  );
}
