import { existsSync, readdirSync, readFileSync } from "node:fs";
import assert from "node:assert/strict";
import { test } from "node:test";

const services = new URL("../../plugins/software-development/services/", import.meta.url);
const names = readdirSync(services, { withFileTypes: true })
  .filter((entry) => entry.isDirectory())
  .map((entry) => entry.name)
  .sort();
const manifest = {
  services: names.map((name) =>
    JSON.parse(readFileSync(new URL(`${name}/service.json`, services))),
  ),
};
const handlers = Object.assign(
  {},
  ...(await Promise.all(
    names.map(async (name) => {
      const entry = new URL(`${name}/src/handler.mjs`, services);
      return existsSync(entry) ? (await import(entry)).handlers : {};
    }),
  )),
);
const id = (name) => "software-development." + name;
const scope = {
  question_id: "code",
  question: "两种编码能否区分？",
  model_revision: 1,
  clauses: ["identity"],
};
const sample = [
  { key: "007", value: 2 },
  { key: "7", value: 3 },
];
const group = {
  transform: "group_sum",
  stop_after: 2,
  cases: [
    {
      input: { rows: sample, key_type: "number" },
      expected: { groups: { "007": 2, 7: 3 } },
    },
  ],
};
async function probe(name, input) {
  const worker = handlers[id(name)];
  const envelope = {
    request_id: "new-test",
    files: [],
    input: { ...scope, ...input },
  };
  const { state, effect } = await worker(envelope);
  assert.equal(effect.kind, "continue");
  const final = (await worker({ ...envelope, state })).effect;
  assert.equal(final.kind, "complete");
  assert.deepEqual(final.files, []);
  assert.equal(final.result.service, id(name));
  assert(!Object.hasOwn(final.result, "feature_id"));
  return final.result;
}
test("each operation has a separate permission and no technical worker can start a Feature", () => {
  const internal = manifest.services.filter((s) => s.internal);
  assert.equal(internal.length, 7);
  assert(new Set(internal.map((s) => s.id)).size === 7);
  for (const service of internal) {
    assert.equal(service.version, 1);
    assert.equal(service.max_files, 0);
    assert.equal(service.id, service.handler);
    assert.equal(typeof handlers[service.handler], "function");
    assert.equal(service.input_schema.additionalProperties, false);
    assert.equal(
      service.delegation_entry,
      service.id.includes(".package-") ? "sdk.domain-package.v2" : undefined,
    );
    // The package, not the Host, says what kind of work each entry service asks for.
    assert.equal(
      service.delegation_kind,
      { "package-delivery": "delivery", "package-change": "change", "package-repair": "repair" }[
        service.id.split(".").pop()
      ],
    );
  }
  const open = manifest.services.filter((s) => !s.internal);
  assert.deepEqual(open.map((s) => s.id), [id("intake")]);
});
test("separate feasibility and design tasks retain unknowns and actual counterexamples", async () => {
  const examples = ["007", "7"];
  const feasibility = await probe("feasibility", {
    constraints: ["L2 identity", "time"],
    capabilities: ["time"],
    examples,
  });
  assert.deepEqual(feasibility.unknowns, ["L2 identity"]);
  assert.equal(feasibility.evidence[0].layer, "L2");
  assert.equal(feasibility.collisions[0].normalized, "7");
  const design = await probe("solution-design", {
    constraints: ["do not combine"],
    alternatives: ["text", "numeric"],
    examples,
  });
  assert.equal(design.decisions.length, 2);
  assert.equal(design.collisions.length, 1);
});
test("a completed experiment may refute the hypothesis and a new version is independently re-run", async () => {
  const numeric = await probe("prototype", { ...group, hypothesis: "numeric" });
  assert.equal(numeric.status, "completed");
  assert.equal(numeric.conclusion, "refuted");
  assert.deepEqual(numeric.cases[0].actual, { groups: { 7: 5 } });
  const revised = structuredClone({ ...group, model_revision: 2 });
  revised.cases[0].input.key_type = "text";
  revised.cases.push({
    input: { source_lost: true },
    expected: { status: "needs_input" },
  });
  const text = await probe("prototype", { ...revised, hypothesis: "text" });
  assert.equal(text.conclusion, "supported");
  assert.deepEqual(text.cases[0].actual, revised.cases[0].expected);
  assert.equal(text.cleanup.retained_files, 0);
  await assert.rejects(
    probe("verification", {
      ...revised,
      candidate_sha256: numeric.candidate_sha256,
    }),
    { code: "invalid_experiment" },
  );
  const accepted = await probe("verification", {
    ...revised,
    candidate_sha256: text.candidate_sha256,
  });
  assert.equal(accepted.conclusion, "supported");
  assert.equal(accepted.evidence[0].algorithm, "independent_replay");
  const partial = await probe("prototype", {
    ...revised,
    hypothesis: "text",
    stop_after: 1,
  });
  assert.equal(partial.conclusion, "insufficient");
  assert.equal(partial.evidence[0].unverified, 1);
});
test("only the verified original assignment can progress to a signed delivery", () => {
  for (const name of ["package-delivery", "package-change", "package-repair"]) {
    const service = id(name),
      handler = handlers[service];
    assert.throws(() => handler({ input: { origin: "forged" } }), {
      code: "invalid_delegation",
    });
    const delegation = {
      service,
      delegation_id: "id",
      request_key: "demo",
      status: "offered",
    };
    assert.equal(handler({ delegation }).effect.kind, "wait");
    // The original ticket can stay active while a Task and its Feature
    // reconcile an interrupted attempt. Keep the same request open.
    for (const [status, stage, waiting_recovery = false] of [
      ["planning", "研发规划中"],
      ["planning", "等待研发恢复", true],
      ["running", "研发执行中"],
      ["needs_reconciliation", "研发步骤中断，可在工作流程中重试"],
      ["failed", "等待研发恢复"],
      ["running", "等待研发恢复", true],
      ["running", "研发执行中"],
    ]) {
      const observed = handler({
        delegation: {
          ...delegation,
          status: "running",
          target_root: "root",
          progress: { status, completed: 8, total: 20, waiting_recovery },
        },
      });
      assert.equal(observed.effect.kind, "wait");
      assert.equal(observed.progress.stage, stage);
      assert.equal(observed.progress.completed, 8);
    }
    delegation.status = "waiting_input";
    delegation.question = { id: "q", text: "单位？" };
    assert.equal(handler({ delegation, mode: "none" }).effect.kind, "wait");
    const interaction = handler({ delegation, mode: "interactive" }).effect;
    assert.equal(interaction.data.question_id, "q");
    assert.equal(interaction.relay, true);
    assert.equal(interaction.allow_supervisor, false);
    delegation.question.allow_supervisor = true;
    assert.equal(handler({ delegation, mode: "interactive" }).effect.allow_supervisor, true);
    delete delegation.question;
    delegation.progress = { status: "waiting_input", waiting_recovery: true };
    const held = handler({ delegation, mode: "interactive" });
    assert.equal(held.effect.kind, "wait");
    assert.equal(held.progress.stage, "等待研发恢复");
    delegation.status = "reported";
    assert.equal(handler({ delegation }).effect.kind, "wait");
    delegation.status = "accepted";
    assert.throws(() => handler({ delegation }), { code: "candidate_missing" });
    Object.assign(delegation, {
      target_owner: "owner",
      target_root: "root",
      report_digest: "digest",
      report: {
        package: {
          candidate: { commit: "sha" },
          commit: "sha",
          archive: { sha256: "zip" },
          archive_sha256: "zip",
          request_revision: 3,
        },
      },
    });
    const completed = handler({ delegation }).effect;
    assert.equal(completed.kind, "complete");
    assert.equal(completed.result.request_revision, 3);
    assert.equal(completed.result.feature_id, "owner");
    assert.equal(completed.result.request_key, "demo");
    assert(!JSON.stringify(completed).includes('"archive":'));
    delegation.status = "cancelled";
    assert.equal(handler({ delegation }).effect.kind, "fail");
  }
});
