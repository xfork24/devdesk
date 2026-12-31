import { expect, type Page } from "@playwright/test";
import { rpc, type Row } from "../support/domain";

/** The revision of a configuration the running Host lists as current, so a case
 * follows the catalogue instead of naming the revision of the day. */
export async function currentRevision(
  page: Page,
  kind: string,
  identity: string,
): Promise<string> {
  const { records } = await rpc(page, "query.configuration_index", {
    kind,
    limit: 1000,
  });
  const matches = records.filter(
    (row: Row) => row.id.split(":")[0] === identity,
  );
  expect(matches, `${kind} ${identity}`).toHaveLength(1);
  return matches[0].id;
}

export const revisionOf = (ref: string) => Number(ref.split(":")[1]);

/** Every configuration the query lists: the Host returns at most a page at a time. */
export async function allConfigurations(
  page: Page,
  params: object,
): Promise<Row[]> {
  const records: Row[] = [];
  for (;;) {
    const next = await rpc(page, "query.configurations", {
      ...params,
      offset: records.length,
    });
    records.push(...next.records);
    if (!next.records.length || records.length >= next.total) return records;
  }
}

/** Every place that uses a configuration, read page by page as the page's
 * 加载更多引用 does. */
export async function allUsers(page: Page, params: object): Promise<Row[]> {
  const users: Row[] = [];
  let index_version: string | undefined;
  for (;;) {
    const next = await rpc(page, "query.configuration_usage", {
      ...params,
      offset: users.length,
      index_version,
    });
    index_version = next.index_version;
    users.push(...next.users);
    if (!next.users.length || users.length >= next.total) return users;
  }
}

/** Every place that uses a configuration as the shared page lists it: the platform's and
 * the package's, each once. */
export async function sharedUsers(page: Page, params: object): Promise<Row[]> {
  const users = new Map<string, Row>();
  for (const scope of [{ domain_epoch: undefined }, {}]) {
    const read = await allUsers(page, { ...params, ...scope });
    expect(read.length).toBeGreaterThan(0);
    for (const user of read) users.set(JSON.stringify(user), user);
  }
  return [...users.values()];
}

/** The shared page combines platform and package revisions. This fixture
 * installs just software-development. Count a shared revision only once. */
export async function sharedCatalog(page: Page, kind: string): Promise<Row[]> {
  const rows = new Map<string, Row>();
  for (const scope of [{ domain_epoch: undefined }, {}]) {
    let offset = 0;
    let index_version: string | undefined;
    for (;;) {
      const result = await rpc(page, "query.configuration_index", {
        kind,
        limit: 1000,
        offset,
        index_version,
        ...scope,
      });
      expect(result.total).toBeGreaterThan(0);
      expect(result.records.length).toBeGreaterThan(0);
      for (const row of result.records) {
        const previous = rows.get(row.id);
        if (previous) expect(row.hash).toBe(previous.hash);
        else rows.set(row.id, row);
      }
      offset += result.records.length;
      if (offset >= result.total) {
        expect(offset).toBe(result.total);
        break;
      }
      index_version = result.index_version;
    }
  }
  return [...rows.values()];
}
