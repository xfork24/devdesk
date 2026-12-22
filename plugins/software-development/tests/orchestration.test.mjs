import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";

const read = (path) => readFileSync(new URL("../catalog/" + path, import.meta.url), "utf8");

test("agent nodes in the latest orchestration examples mount their declared workspace", () => {
  const skills = JSON.parse(read("manifest.json")).types.skill
    .filter(path => path.includes("builtin-skill-workflow-orchestration-v"))
    .map(path => JSON.parse(read(path)));
  const latest = skills.sort((a, b) => b.revision - a.revision)[0];
  const examples = read("skills/" + latest.data.body_file).split("\n")
    .filter(line => line.startsWith('{"reason"')).map(line => JSON.parse(line));
  assert.ok(examples.some(plan => plan.nodes.some(node => node.key === "plan_review")));
  for (const { nodes } of examples) {
    for (const node of nodes) {
      if (!node.role_ref) continue;
      if (node.key === "plan_review") assert.equal(node.inputs.workspace.source.step, "source_workspace");
      if (node.inputs?.workspace) assert.equal(node.workspace_input, "workspace", node.key);
    }
  }
});
