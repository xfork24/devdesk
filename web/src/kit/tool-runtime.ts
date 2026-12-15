import type { Request, Row } from "../sdk/rpc-types";

// Only the public Host probe is shared. A workspace/project's authorized
// profiles must be resolved independently and never enter this cache.
const probes = new WeakMap<
  Request,
  { expires: number; result: Promise<Row> }
>();

export function readToolRuntime(request: Request, refresh: boolean) {
  const current = probes.get(request);
  if (!refresh && current && current.expires > Date.now())
    return current.result;
  // Continue an in-flight probe when switching tabs. A superseded result may
  // finish, but cannot evict or overwrite the new probe.
  const result = request("query.domain.l1_catalog", {}, { fresh: true }).then(
    (catalog) => catalog.materials?.runtime,
  );
  const entry = { result, expires: Date.now() + 60_000 };
  probes.set(request, entry);
  const discard = () => {
    if (probes.get(request) === entry) probes.delete(request);
  };
  void result.then((value) => {
    if (!value) discard();
  }, discard);
  return result;
}
