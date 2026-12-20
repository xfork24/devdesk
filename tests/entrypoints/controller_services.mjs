// Package contract regression. Recreate the actual worker from its source and
// restart the reducer between effects, without deploying or calling any model.
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import { test } from "node:test";
import { pathToFileURL } from "node:url";

const root = resolve(import.meta.dirname, "../..");
const dir = resolve(root, "plugins/domain-onboarding");
const read = (base, path) =>
  JSON.parse(readFileSync(resolve(base, path), "utf8"));
const pkg = read(dir, "domain.json");
const { handlers } = await import(
  pathToFileURL(resolve(dir, pkg.runtime.entry))
);
const dev = resolve(root, "plugins/software-development");
const intake = read(dev, "domain.json").services.find(
  (s) => s.id === "software-development.intake",
);
const defaults = read(dev, "catalog/defaults.json");

test("legacy entries remain distinct and the new manager can inspect, call and adopt", () => {
  const standard = read(dir, "catalog/standard/standard-v9.json");
  const service = read(dir, "catalog/standard/consultation-v1.json");
  assert.equal(service.root_workflow_refs.length, 2);
  for (const ref of service.root_workflow_refs)
    assert.ok(!standard.root_workflow_refs.includes(ref));
  for (const id of [
    "domain-onboarding.intake",
    "domain-onboarding.lifecycle",
  ]) {
    const s = pkg.services.find((s) => s.id === id);
    assert.equal(typeof handlers[s.handler], "function");
    assert.equal(s.version, 1);
  }
  const manifest = read(dev, "catalog/manifest.json");
  const sources = (kind) => manifest.types[kind].map((file) => read(dev, "catalog/" + file));
  const selected = defaults.role_agent_bindings["software-development.role-team-manager:2"];
  const agent = sources("agent").find((a) => `${a.identity}:${a.revision}` === selected);
  const capability = sources("capability").find((c) => `${c.identity}:${c.revision}` === agent.capability_ref);
  assert.ok(
    JSON.stringify(defaults).includes(agent.identity + ":" + agent.revision),
  );
  assert.equal(
    agent.capability_ref,
    capability.identity + ":" + capability.revision,
  );
  for (const tool of [
    "workflow-service",
    "workflow-delegation-inspect",
    "workflow-delegation-adopt",
  ]) {
    assert.ok(capability.tools.includes("builtin-tool-" + tool + ":1"));
  }
  assert.ok(
    capability.skills.includes(
      "software-development.skill-service-consultation:1",
    ),
  );
});

for (const [name, key, role, revision] of [
  ["business-clarification", "clarification", "analyst", 2],
  ["model-review", "model_review", "reviewer", 1],
]) {
  const id = "domain-onboarding." + name;
  test(
    id + " uses one bound step and returns only its own completed delivery",
    () => {
      const s = pkg.services.find((s) => s.id === id);
      const dep = intake.dependencies.find((d) => d.service === id);
      assert.equal(dep.version, s.version);
      for (const ref of [defaults.workflow_ref, defaults.task_workflow_ref])
        assert.ok(dep.workflows.includes(ref));
      assert.equal(s.internal, true);
      assert.deepEqual(Object.keys(s.operations).sort(), [
        "answerStep",
        "launch",
        "receive",
        "result",
        "snapshot",
      ]);
      const type = "domain-onboarding." + key + ":1";
      assert.equal(
        s.operations.launch.fixed.workflow_ref,
        "domain-onboarding." + key + ":" + revision,
      );
      assert.equal(
        s.operations.launch.fixed.standard_ref,
        "domain-onboarding.consultation:2",
      );
      assert.equal(s.operations.receive.fixed.type_ref, type);
      const workflow = read(
        dir,
        "catalog/workflow/" + key + "-v" + revision + ".json",
      ).data;
      assert.equal(workflow.steps.length, 1);
      assert.equal(
        workflow.steps[0].executor.role_ref,
        "domain-onboarding.role." + role + ":1",
      );
      assert.equal(
        workflow.steps[0].outputs.result.delivery_ref,
        s.operations.result.fixed.delivery_ref,
      );
      const invoke = (state, receipt) =>
        handlers[s.handler](
          JSON.parse(
            JSON.stringify({
              state,
              receipt,
              request_id: "one",
              files: [{ file_id: "f", material_id: "m" }],
              input: {
                title: "试验",
                request: "复核舍入",
                acceptance: "给出边界",
              },
            }),
          ),
        );
      const receive = invoke();
      assert.equal(receive.effect.operation, "receive");
      assert.deepEqual(receive.effect.data.materials, [{ material_id: "m" }]);
      assert.throws(() =>
        invoke(receive.state, { entity_id: "other", revision: 1 }),
      );
      const launch = invoke(receive.state, { entity_id: "one", revision: 1 });
      assert.equal(launch.effect.operation, "launch");
      const started = invoke(launch.state, {
        entity_id: "one",
        execution_id: "root",
      });
      assert.equal(started.effect.operation, "snapshot");
      const ask = invoke(started.state, {
        questions: [{ proof: "q", text: "取整？" }],
      });
      assert.equal(ask.effect.relay, true);
      assert.equal(ask.effect.role, "requester");
      assert.deepEqual(ask.effect.actions, ["answer"]);
      assert.ok(!ask.effect.allow_supervisor);
      assert.deepEqual(invoke(ask.state, { closed: true }), started);
      assert.throws(() => invoke(ask.state, { action: "approve" }));
      const answer = invoke(ask.state, {
        action: "answer",
        answer: { input: "是" },
      });
      assert.equal(answer.effect.operation, "answerStep");
      assert.deepEqual(answer.effect.input, { proof: "q", input: "是" });
      assert.deepEqual(invoke(answer.state, {}), started);
      const observe = (status) =>
        invoke(started.state, { questions: [], progress: { status } });
      assert.equal(observe("failed").effect.kind, "wait");
      assert.equal(observe("cancelled").effect.kind, "fail");
      const result = observe("completed");
      assert.equal(result.effect.operation, "result");
      const receipt = {
        value: { summary: "结论", evidence: ["据答复"], examples: ["0.5"] },
        delivery: { output_id: "o" },
      };
      const done = invoke(result.state, receipt);
      assert.equal(done.effect.kind, "complete");
      assert.deepEqual(done.effect.result, {
        ...receipt.value,
        delivery: receipt.delivery,
      });
      assert.deepEqual(invoke(result.state, receipt), done);
    },
  );
}
