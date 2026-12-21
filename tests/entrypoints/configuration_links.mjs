// Every configuration link names the page it opens, from any page it is shown on.
// Run: node --test tests/entrypoints/configuration_links.mjs
import assert from "node:assert/strict";
import test from "node:test";
import { configurationHref } from "../../web/src/kit/configuration-links.ts";

const PROJECT = "89e58d81-17fa-45e1-a4f6-a2f64a93231d";
const open = (record, projectId) =>
  Object.fromEntries(
    new URLSearchParams(configurationHref(record, projectId) ?? ""),
  );

test("configuration objects open the core configuration page that lists them", () => {
  const cases = [
    ["agent", { tab: "actors", config_tab: "agent" }],
    ["role", { tab: "actors", config_tab: "role" }],
    ["capability", { tab: "actors", config_tab: "capability" }],
    ["workflow", { tab: "workflows", config_tab: "workflow" }],
    ["standard", { tab: "workflows", config_tab: "standard" }],
    ["spec", { tab: "workflows", config_tab: "spec" }],
    ["delivery_type", { tab: "workflows", config_tab: "delivery_type" }],
    ["skill", { tab: "components", config_tab: "skills" }],
    ["model", { tab: "components", config_tab: "model" }],
    ["harness", { tab: "components", config_tab: "harness" }],
    ["sandbox", { tab: "components", config_tab: "sandbox" }],
    ["permission_profile", { tab: "components", config_tab: "permission" }],
  ];
  for (const [type, expected] of cases) {
    const url = open({ id: `${type}-x:1`, type });
    assert.equal(url.view, "core", type);
    for (const [key, value] of Object.entries(expected))
      assert.equal(url[key], value, `${type} ${key}`);
  }
});

test("project settings open the project's work page, whatever page shows the link", () => {
  const url = open({
    id: `${PROJECT}:2`,
    type: "project_configuration",
    scope: `project:${PROJECT}`,
  });
  assert.deepEqual(url, {
    view: "operations",
    tab: "settings",
    project_id: PROJECT,
  });
});

test("a work configuration opens the execution it froze", () => {
  const url = open({
    id: "work-configuration.d94f63c0-5a5c-4c27-9660-c1013a90de39.execution.40209abb-d925-0823-c00b-8730baddaaab:1",
    type: "work_configuration",
    scope: `project:${PROJECT}`,
  });
  assert.deepEqual(url, {
    view: "operations",
    tab: "execution",
    project_id: PROJECT,
    root: "40209abb-d925-0823-c00b-8730baddaaab",
  });
  const unstarted = open(
    { id: "work-configuration.owner.start:1", type: "work_configuration" },
    PROJECT,
  );
  assert.equal(unstarted.root, undefined);
  assert.equal(unstarted.project_id, PROJECT);
});

test("a project-scoped record without a known project has no link", () => {
  assert.equal(
    configurationHref({ id: "x:1", type: "project_configuration" }),
    undefined,
  );
});
