import { expect, type Page } from "@playwright/test";
import { test as kernel } from "../support/kernel";
import { onboardingPackage, softwarePackage } from "../support/artifacts";
import { rpc, type Row } from "../support/domain";

// What a person reads on the page is what a run would freeze: every reference of every record.
const kinds = {
  agent: {
    single: { Role: "role_ref", Capability: "capability_ref" },
    many: {},
  },
  capability: {
    single: { Model: "model_ref", Harness: "harness_ref" },
    many: { Tool: "tools", Skill: "skills", Spec: "spec_refs" },
  },
} as const;

/** A capability lists its references beside its data, an agent within it. */
const held = (row: Row, key: string) => row[key] ?? row.data[key];

/** The current records of a kind, those of the platform and those of the package. */
async function catalog(page: Page, kind: string): Promise<Map<string, Row>> {
  const rows = new Map<string, Row>();
  for (const scope of [{ domain_epoch: undefined }, {}]) {
    const listed: string[] = [];
    for (let total = 1; listed.length < total;) {
      const next = await rpc(page, "query.configuration_index", {
        kind,
        limit: 1000,
        offset: listed.length,
        ...scope,
      });
      total = next.total;
      listed.push(...next.records.map((row: Row) => row.id));
    }
    for (let from = 0; from < listed.length; from += 50) {
      const { records } = await rpc(page, "query.configuration_records", {
        refs: listed.slice(from, from + 50),
        ...scope,
      });
      for (const row of records) rows.set(row.id, row);
    }
  }
  return rows;
}

for (const [domain, archive] of [
  ["software-development", softwarePackage],
  ["domain-onboarding", onboardingPackage],
]) {
  const test = kernel.extend({
    domainPackages: [archive],
    trustedInlinePackages: true,
  });
  test(`${domain}：每个代理和能力的页面显示的引用与目录记录相同`, async ({
    page,
  }) => {
    test.setTimeout(900_000);
    await page.goto(`/?domain=${domain}`);
    const names = new Map<string, string>();
    for (const family of ["tool", "skill", "spec"])
      for (const [id, row] of await catalog(page, family))
        names.set(id.split(":")[0], row.name);
    // A record may hold on to an earlier revision than the current one.
    const named = (ref: string) => {
      const [identity, revision] = ref.split(":");
      return `${names.get(identity)} · v${revision}`;
    };
    const wrong: object[] = [];
    let compared = 0;
    for (const [kind, fields] of Object.entries(kinds)) {
      for (const [id, record] of await catalog(page, kind)) {
        await page.goto(
          `/?tab=actors&config_tab=${kind}&config_object=${encodeURIComponent(id)}`,
        );
        const form = page.locator("form.actor-configuration-form");
        await expect(form.getByLabel("名称", { exact: true })).toHaveValue(
          record.name,
        );
        for (const [label, key] of Object.entries(fields.single)) {
          const field = form.getByLabel(`${label} 精确版本`, { exact: true });
          compared++;
          // The options arrive after the form does.
          await expect(field, `${id} ${key}`).toHaveValue(held(record, key));
        }
        for (const [label, key] of Object.entries(fields.many)) {
          const stored: string[] = held(record, key) ?? [];
          const items = form
            .getByRole("list", { name: `${label} 精确版本`, exact: true })
            .getByRole("listitem");
          const difference = async () => {
            const shown = await items.allTextContents();
            const missing = stored.filter(
              (ref) => !shown.some((text) => text.startsWith(named(ref))),
            );
            return { shown, missing };
          };
          // The name of an earlier revision comes with the whole history of the family; until
          // then the page shows its identifier. What is still wrong after the wait is reported
          // with the rest.
          const settled = expect
            .poll(
              async () => {
                const { shown, missing } = await difference();
                return !missing.length && shown.length === stored.length;
              },
              { timeout: 20_000 },
            )
            .toBe(true);
          await settled.catch(() => undefined);
          const { shown, missing } = await difference();
          compared += stored.length;
          if (missing.length || shown.length !== stored.length)
            wrong.push({ id, key, shown, missing });
        }
      }
    }
    test
      .info()
      .annotations.push({ type: "compared", description: `${compared}` });
    console.log(`${domain}: ${compared} references compared`);
    expect(wrong).toEqual([]);
  });

  test(`${domain}：每个配置列表列出目录中的全部当前条目`, async ({ page }) => {
    await page.goto(`/?domain=${domain}`);
    for (const [tab, configTab, kind] of [
      ["components", "model", "model"],
      ["components", "harness", "harness"],
      ["components", "sandbox", "sandbox"],
      ["components", "skills", "skill"],
      ["actors", "role", "role"],
      ["actors", "capability", "capability"],
      ["workflows", "delivery_type", "delivery_type"],
      ["workflows", "spec", "spec"],
      ["workflows", "workflow", "workflow"],
    ]) {
      const stored = [...(await catalog(page, kind)).values()].map(
        (row) => row.name,
      );
      await page.goto(`/?tab=${tab}&config_tab=${configTab}`);
      const shown = page
        .locator(".configuration-list")
        .first()
        .locator("button:has(strong) strong");
      await expect
        .poll(async () => (await shown.allTextContents()).sort(), {
          message: kind,
        })
        .toEqual(stored.sort());
    }
  });
}
