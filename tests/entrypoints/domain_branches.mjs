import { test } from "node:test";
import assert from "node:assert/strict";
import { listBranches } from "../../plugins/software-development/runtime/worker.mjs";

const id = "0cd84085-7e5d-4215-a4c4-762952fa5fe3";
const input = { feature_id: id };
const feature = { id, type_ref: "software-development.feature:1" };
const task = (id, parent) => ({
  id,
  type_ref: "software-development.task:1",
  relations: { feature: [parent] },
  data: { title: "Task " + id },
});

test("D05 query pages preserve order, cursor and exact task membership", () => {
  for (const size of [0, 1, 49, 50, 51, 199, 200, 201, 1000]) {
    const expected = Array.from({ length: size }, (_, i) =>
      task(String(i), id),
    );
    const read = [];
    for (let offset = 0; ; offset += 50) {
      const end = offset + 50;
      const next = end < size ? "opaque-" + end : null;
      const page = listBranches(input, {
        target: feature,
        entities: expected.slice(offset, end),
        next_after: next,
        truncated: next !== null,
      });
      read.push(...page.tasks.map((t) => t.id));
      assert.equal(page.next_after, next);
      if (!next) break;
    }
    assert.deepEqual(
      read,
      expected.map((t) => t.id),
    );
  }
});
test("D06 refuses incomplete or mismatched evidence", () => {
  for (const core of [
    { truncated: true, entities: [] },
    { target: feature, truncated: true, entities: [task("1", id)] },
    { target: feature, truncated: false, entities: [task("2", "another")] },
  ])
    assert.throws(() => listBranches(input, core), {
      code: "evidence_incomplete",
    });
});
test("D08 displays the verified receipt only for its exact owner and latest workflow", () => {
  const receipt = {
    owner_id: id,
    instance_id: "run",
    source_branch: "work",
    head_branch: "candidate",
    candidate_revision: "a".repeat(40),
    source_revision: "b".repeat(40),
    pull_request_number: 12,
    pull_request_url: "https://github.com/example/app/pull/12",
    merged: false,
  };
  const view = (delivery) =>
    listBranches(input, {
      target: { ...feature, workflow: { last: { id: "run" }, delivery } },
      entities: [],
      truncated: false,
      next_after: null,
    });
  const published = view(receipt);
  assert.equal(published.feature_branch, "work");
  assert.equal(published.candidate.branch, "candidate");
  assert.equal(published.candidate.pull_request_number, 12);
  assert.equal(published.candidate.revision, receipt.candidate_revision);
  assert.equal(view({ ...receipt, merged: true }).candidate.status, "merged");
  for (const other of [
    null,
    { ...receipt, owner_id: "other" },
    { ...receipt, instance_id: "old" },
  ]) {
    const stale = view(other);
    assert.equal(stale.candidate, null);
    assert.ok(stale.unavailable);
  }
});
