import type { Row } from "./rpc-types";

export type ServiceDescriptor = {
  id: string;
  version: number;
  operations?: Record<
    string,
    {
      kind: "query" | "command";
      target: string;
      effect?: string;
      fixed?: Row;
    }
  >;
};

/** Translate Kit resource calls at the wire boundary, after cache selection.
 * The package declares business operations. The server resolves them again
 * against the active package and validates the caller independently. */
export function serviceEnvelope(
  services: readonly ServiceDescriptor[] | undefined,
  method: string,
  params: Row,
) {
  if (!method.startsWith("service.")) {
    for (const service of services ?? []) {
      for (const [operation, binding] of Object.entries(
        service.operations ?? {},
      ).sort(([, a], [, b]) => Number(!!b.fixed) - Number(!!a.fixed))) {
        if (binding.effect || binding.target !== method) continue;
        if (
          binding.fixed &&
          !Object.entries(binding.fixed).every(
            ([key, value]) => params[key] === value,
          )
        )
          continue;
        const { project_id, command_id, expected_revision, ...input } = params;
        for (const key of Object.keys(binding.fixed ?? {})) delete input[key];
        return {
          method: "service." + binding.kind,
          params: {
            project_id: project_id ?? input.payload?.project_id,
            service: service.id,
            version: service.version,
            operation,
            input,
            command_id,
            expected_revision,
          },
        };
      }
    }
  }
  return { method, params };
}
