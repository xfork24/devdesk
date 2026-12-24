import { transferMaterial } from "../sdk/materials";
import type { Request } from "../sdk/rpc-types";
import { standaloneRequest } from "../sdk/workbench-request";
import { confirmServiceHistoryDelete } from "./workbench-domain";

/** The standard service pages talk to the kernel as the trusted shell:
 * service calls carry the epoch of the domain that owns the service, and file
 * transfers go through the same chunked transfer a package page uses. */
export const serviceRequest =
  (domainId: string | undefined, epoch: number | undefined): Request =>
  (method, params = {}, options = {}) => {
    if (
      method === "service.history.purge" &&
      !confirmServiceHistoryDelete(params)
    )
      return Promise.resolve({ cancelled: true });
    return method.startsWith("bridge.service.")
      ? transferMaterial(
          method.slice("bridge.service.".length),
          params,
          standaloneRequest,
          options.signal ?? AbortSignal.timeout(180000),
          undefined,
          true,
        )
      : standaloneRequest(
          method,
          { ...params, domain_id: domainId, domain_epoch: epoch },
          options,
        );
  };
