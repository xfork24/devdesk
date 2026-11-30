import { expect, type Page } from "@playwright/test";

type Params = Record<string, unknown>;
// Spec helpers ferry untyped kernel JSON rows; the kernel contract owns those shapes.
export type Row = any;

const epochs = new WeakMap<Page, Promise<number>>();

/** The active domain's epoch. A case reads it once per page. */
export function domainEpoch(page: Page, refresh = false): Promise<number> {
  let epoch = refresh ? undefined : epochs.get(page);
  if (!epoch) {
    epoch = page.request
      .post("/rpc", {
        data: {
          jsonrpc: "2.0",
          id: 1,
          method: "query.domain.active",
          params: {},
        },
      })
      .then((response) => response.json())
      .then((value) => {
        expect(value.error, JSON.stringify(value)).toBeUndefined();
        return value.result.epoch as number;
      });
    epochs.set(page, epoch);
  }
  return epoch;
}

/** The body of an RPC a case sends to its kernel, written the way the workbench's own
 * request sends it: scoped to the active domain, and with a project opened through the
 * package (`domain.project.create`), whose connection the kernel keeps as the package's
 * handler reads it. A project of the kernel alone belongs to no domain, and the page
 * under test cannot open it. */
export async function workbenchCall(
  page: Page,
  method: string,
  params: object = {},
  id: number | string = 1,
): Promise<{
  jsonrpc: "2.0";
  id: number | string;
  method: string;
  params: Params;
}> {
  const epoch = await domainEpoch(page);
  const fields = params as Params;
  if (method === "project.create") {
    const { title, ...rest } = (fields.payload ?? {}) as Params;
    return {
      jsonrpc: "2.0",
      id,
      method: "domain.project.create",
      params: {
        epoch,
        command_id: fields.command_id,
        title,
        ...(rest.repository
          ? {
              connection: {
                repository: rest.repository,
                mainline: rest.mainline ?? "main",
              },
            }
          : {}),
      },
    };
  }
  return {
    jsonrpc: "2.0",
    id,
    method,
    params: { domain_epoch: epoch, ...fields },
  };
}

/** An RPC as `workbenchCall` writes it; a refusal fails the case. */
export async function rpc<T = Row>(
  page: Page,
  method: string,
  params: object = {},
): Promise<T> {
  const value = await page.request
    .post("/rpc", { data: await workbenchCall(page, method, params) })
    .then((response) => response.json());
  expect(value.error, JSON.stringify(value)).toBeUndefined();
  return value.result;
}

/** The defaults a new project of the package starts from, with the package's records
 * as the kernel returns them: what the global defaults carried while engineering
 * content was the kernel's own. */
export async function domainDefaults(page: Page): Promise<Row> {
  const active = await rpc(page, "query.domain.active");
  const index = await rpc(page, "query.configuration_index", { limit: 1000 });
  // The kernel reads at most 64 exact revisions at a time.
  const refs: string[] = index.records.map((row: Row) => row.id);
  const records: Row[] = [];
  for (let offset = 0; offset < refs.length; offset += 64) {
    const page_of = await rpc(page, "query.configuration_records", {
      refs: refs.slice(offset, offset + 64),
    });
    records.push(...page_of.records);
  }
  return { ...active.defaults, records };
}
