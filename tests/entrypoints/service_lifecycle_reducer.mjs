// Local reducer regressions. The real onboarding and engineering handlers are
// executed without a Host. These checks do not sign or deploy a candidate.
import { strict as assert } from "node:assert";
import test from "node:test";
import { readdirSync } from "node:fs";

// 包结构 v3：每个服务的处理器在 services/<服务>/src/handler.mjs。
async function serviceHandlers(plugin) {
  const root = new URL(`../../plugins/${plugin}/services/`, import.meta.url);
  const modules = await Promise.all(
    readdirSync(root, { withFileTypes: true })
      .filter((entry) => entry.isDirectory())
      .map((entry) => import(new URL(`${entry.name}/src/handler.mjs`, root))),
  );
  return Object.assign({}, ...modules.map((module) => module.handlers));
}
const engineering = await serviceHandlers("software-development");
const handlers = await serviceHandlers("domain-onboarding");
const service = handlers["domain-onboarding.lifecycle"];
const args = {
  request_id: "unit",
  input: { intent: "create", title: "汇总" },
  files: [],
};
const step = (state, receipt) =>
  service({ ...args, state: structuredClone(state), receipt });
const bindings = Object.keys(engineering).filter((k) =>
  k.startsWith("software-development."),
);
function snapshot(state, changes = {}) {
  return step(
    { ...state, phase: "inspect" },
    { bindings, questions: [], decisions: [], ...changes },
  );
}
const initial = service(args).state;
const sample = (type) => ({
  input: {
    key_type: type,
    rows: [
      { key: "007", value: 2 },
      { key: "7", value: 3 },
    ],
  },
  expected: { groups: { "007": 2, 7: 3 } },
});
const probe = {
  question_id: "z",
  question: "不同原始编码能否并为同一编号",
  clauses: ["不得合并"],
  constraints: ["保留编码"],
  capabilities: ["保留编码"],
  alternatives: ["文本", "数值"],
  examples: ["007", "7"],
  model_revision: 1,
  transform: "group_sum",
  hypothesis: "按数值求和",
  cases: [sample("number")],
};
function study(state, q, allowed = bindings) {
  return snapshot(state, {
    bindings: allowed,
    questions: [{ proof: "q", text: "@study " + JSON.stringify(q) }],
  });
}
async function run(first) {
  let next = first;
  const effects = new Map();
  for (let i = 0; i < 30; i++) {
    const { state, effect: e } = next;
    const key = e.call_key + "#" + e.call_revision;
    if (e.kind === "call") {
      assert(!effects.has(key));
      const run = engineering[e.service];
      const p = { input: e.input, files: [], request_id: key };
      const work = await run(p);
      const { effect } = await run({ ...p, state: work.state });
      assert.equal(effect.kind, "complete");
      effects.set(key, {
        call_key: e.call_key,
        call_revision: e.call_revision,
        status: "completed",
        result: effect.result,
      });
    } else if (!["adopt", "observe"].includes(e.kind)) return next;
    next = step(state, effects.get(key));
  }
  assert.fail("reducer did not return to analyst");
}
test("study envelopes stay internal with or without a space, quoted tags are ordinary questions", () => {
  for (const prefix of ["@study", "@study ", "  @study\n"]) {
    const next = snapshot(initial, {
      questions: [{ proof: "q", text: prefix + JSON.stringify(probe) }],
    });
    assert.equal(next.effect.kind, "call");
    assert.equal(next.effect.service, "software-development.feasibility");
  }
  for (const text of ["请说明 @study 的含义", "@study2 举例"]) {
    assert.equal(
      snapshot(initial, { questions: [{ proof: "q", text }] }).effect.kind,
      "interaction",
    );
  }
});
test("invalid study proposals stay with the analyst and never reach child admission", () => {
  for (const change of [
    { cases: [sample("number"), sample("text")] },
    { cases: [null] },
    { examples: ["n".repeat(129)] },
    { alternatives: Array(9).fill("x") },
  ]) {
    const k = study(initial, { ...probe, ...change });
    assert.equal(k.effect.operation, "answerStep");
    assert.equal(k.state.history.length, 0);
  }
  const held = study(initial, probe, []);
  assert.equal(held.effect.kind, "wait");
  assert.equal(held.effect.person, true);
  for (const name of ["solution-design", "prototype", "verification"])
    assert(held.progress.waiting_for.includes("software-development." + name));
  const partly = study(initial, probe, ["software-development.solution-design"]);
  assert.doesNotMatch(partly.progress.waiting_for, /solution-design/);
  assert(
    !study(initial, { ...probe, alternatives: ["one"] }).state.jobs.some(
      (j) => j.name === "solution-design",
    ),
  );
});
test("a counterexample precedes a human choice and a distinct successful trial", async () => {
  const choice = await run(study(initial, probe));
  assert.equal(choice.effect.kind, "interaction");
  assert.equal(choice.state.history.length, 4);
  assert.deepEqual(choice.state.findings.at(-1).cases[0].actual, {
    groups: { 7: 5 },
  });
  assert.equal(choice.state.findings.at(-1).conclusion, "refuted");
  const decided = step(choice.state, {
    answer: { input: "按原文，缺失须补证" },
  });
  assert.equal(study(decided.state, probe).state.phase, "paused");
  const retry = await run(
    study(decided.state, {
      ...probe,
      model_revision: 2,
      hypothesis: "按原始文本求和",
      cases: [
        sample("text"),
        { input: { source_lost: true }, expected: { status: "needs_input" } },
      ],
    }),
  );
  assert.equal(retry.state.studies[0].open, false);
  assert.equal(retry.state.findings.at(-1).conclusion, "supported");
  assert(retry.state.history.every((row) => row.status === "adopted"));
});
test("technical recovery never auto-signs, and stops repeated format repair", () => {
  const broken = { ...initial, root: "u" };
  const waiting = snapshot(broken, {
    progress: { status: "running", waiting_recovery: true },
  });
  assert.equal(waiting.progress.waiting_for, "等待内部恢复");
  assert.equal(waiting.effect.kind, "wait");
  assert.equal(
    snapshot(waiting.state, { progress: { status: "running" } }).progress
      .waiting_for,
    undefined,
  );
  let s = broken;
  for (let count = 0; count < 7; count++) {
    const work = snapshot(s, { progress: { status: "failed" } });
    assert.equal(work.effect.kind, "wait");
    s = work.state;
  }
  assert.equal(s.recoveryChecks, 7);
  for (const status of ["failed", "needs_reconciliation"]) {
    const interrupted = snapshot(s, { progress: { status } });
    assert.equal(interrupted.effect.kind, "wait");
    assert.match(interrupted.progress.waiting_for, /重试此步骤/);
    assert.doesNotMatch(interrupted.progress.stage, /核对/);
  }
  assert.equal(
    snapshot(s, { progress: { status: "running" } }).state.recoveryChecks,
    0,
  );
  assert.equal(
    snapshot(s, { progress: { status: "cancelled" } }).effect.kind,
    "fail",
  );
  for (let i = 0; i < 2; i++) s = study(s, { ...probe, cases: [null] }).state;
  assert.equal(
    study(s, { ...probe, cases: [null] }).effect.kind,
    "interaction",
  );
});
test("only an authorized current H1 may bind a ticket; no stale authority after rework", () => {
  const h1 = {
    kind: "definition",
    domain: "example",
    proof: "one",
    signed: true,
    confirmation_id: "h1",
    mode: "delegated",
    document: { role: "developer_authorizer", proof: "one" },
  };
  const noGrant = snapshot(initial, { bindings: [], decisions: [h1] });
  assert.equal(noGrant.effect.kind, "wait");
  const approval = snapshot(initial, { decisions: [h1] });
  assert.equal(approval.effect.kind, "file");
  const prompt = step(approval.state, { file_id: "signed", sha256: "proof" });
  assert.equal(prompt.effect.role, "developer_authorizer");
  const rejected = step(prompt.state, {
    action: "return",
    answer: { reason: "scope" },
  });
  assert.equal(
    snapshot(rejected.state, { decisions: [h1] }).effect.kind,
    "wait",
  );
  const live = snapshot(
    { ...initial, root: "root" },
    { decisions: [{ ...h1, authorized: true }] },
  );
  assert.equal(live.effect.operation, "tickets");
  const ticket = {
    entry: "sdk.domain-package.v2",
    definition: "h1",
    request_key: "example",
    request_revision: 1,
    service: "software-development.package-delivery",
    delegation_id: "d",
  };
  assert.equal(
    step(live.state, { items: [{ ...ticket, definition: "old" }] }).effect.kind,
    "wait",
  );
  const offered = step(live.state, { items: [ticket] });
  assert.equal(offered.effect.delegation_id, "d");
  const stop = snapshot(offered.state, {
    decisions: [{ ...h1, proof: "two", confirmation_id: "h2" }],
  });
  assert.equal(stop.effect.kind, "cancel_call");
  const ended = step(stop.state, { ...stop.effect, status: "cancelled" });
  const next = snapshot(ended.state, {
    decisions: [
      { ...h1, proof: "two", confirmation_id: "h2", authorized: true },
    ],
  });
  const repeat = step(next.state, { items: [ticket] });
  assert.equal(repeat.effect.kind, "wait");
  const fresh = step(next.state, {
    items: [
      ticket,
      {
        ...ticket,
        definition: "h2",
        request_revision: 2,
        delegation_id: "other",
      },
    ],
  });
  assert.equal(fresh.effect.kind, "call");
  assert.equal(fresh.effect.call_revision, 2);
  assert.equal(fresh.effect.delegation_id, "other");
});
test("a failed independent audit or a pilot scope mismatch only offers a signed return", () => {
  const offer = {
    kind: "definition",
    status: "waiting_confirmation",
    signed: false,
    model_revision: 1,
    contract: {},
    document: { role: "approver", proof: "sealed", content: {} },
  };
  for (const guard of [{ audit_ready: false }, { scope_valid: false }, {}]) {
    const formed = snapshot(initial, { decisions: [{ ...offer, ...guard }] });
    const prompt = step(formed.state, { file_id: "f", sha256: "digest" });
    assert.deepEqual(
      prompt.effect.actions,
      Object.keys(guard).length ? ["return"] : ["approve", "return"],
    );
  }
});
test("delegated repairs, approvals and first use must identify the same accepted archive", () => {
  const definition = {
    kind: "definition",
    mode: "delegated",
    domain: "example",
    confirmation_id: "h1",
    proof: "signed",
    signed: true,
    authorized: true,
    contract: {
      service: "example.summary",
      version: 1,
      business_id: "summary",
      first_use: "Submit a file",
      facts: [{ question: "Time zone?", answer: "SGT", reference: "clause-2" }],
    },
  };
  const decisions = [definition];
  const request = snapshot({ ...initial, root: "root" }, { decisions });
  const delivery = {
    entry: "sdk.domain-package.v2",
    definition: "h1",
    request_key: "example",
    request_revision: 1,
    service: "software-development.package-delivery",
    delegation_id: "d",
  };
  const start = step(request.state, { items: [delivery] });
  const question = (question, allow_supervisor) =>
    step(start.state, {
      ...start.effect,
      status: "waiting_interaction",
      interaction: {
        relay: true,
        allow_supervisor,
        interaction_id: "q",
        revision: 1,
        data: { question },
      },
    }).effect;
  assert.equal(question("Time zone?", true).kind, "answer");
  assert.equal(question("Time zone?", false).kind, "forward");
  assert.equal(question("Missing field?", true).kind, "forward");
  const accept = (call, ticket, archive_sha256) => {
    const result = {
      ...ticket,
      status: "accepted",
      report_digest: "report-" + archive_sha256,
      candidate: { archive_sha256, commit: "source" },
    };
    const received = { ...call.effect, status: "completed", result };
    const adopt = step(call.state, received);
    assert.equal(adopt.effect.kind, "adopt");
    assert.equal(
      step(adopt.state, {
        ...received,
        result: { ...result, report_digest: "stale" },
      }).effect.kind,
      "fail",
    );
    return step(adopt.state, received).state;
  };
  const old = accept(start, delivery, "old");
  const repair = {
    ...delivery,
    service: "software-development.package-repair",
    request_revision: 2,
    delegation_id: "repair",
  };
  const revised = step(snapshot(old, { decisions }).state, {
    items: [delivery, repair],
  });
  assert.equal(revised.effect.call_key, start.effect.call_key);
  assert.equal(revised.effect.call_revision, 2);
  const accepted = accept(revised, repair, "new");
  const job = {
    state: "handed_over",
    digest: "new",
    release_id: "release",
    version: "1.0.0",
    first: "order",
    sha256: "file",
    service: "example.summary",
    service_version: 1,
  };
  const check = (patch = {}) =>
    snapshot(accepted, {
      decisions,
      progress: { status: "completed" },
      jobs: [{ ...job, ...patch }],
    }).effect;
  assert.equal(check().kind, "fail");
  decisions.push(
    { kind: "acceptance", signed: true, proof: "h2" },
    { kind: "release", signed: true, proof: "h3" },
  );
  assert.equal(check({ state: "awaiting_discovery" }).kind, "wait");
  const restored = snapshot(accepted, {
    decisions,
    progress: { status: "running" },
    jobs: [{ ...job, state: "rolled_back" }],
  });
  assert.equal(restored.effect.kind, "wait");
  assert.equal(restored.progress.release_status, "rolled_back");
  assert.match(restored.progress.stage, /已回退/);
  assert.equal(check({ digest: "old" }).kind, "fail");
  assert.equal(check({ sha256: null }).kind, "fail");
  const proof = snapshot(accepted, {
    decisions,
    progress: { status: "completed" },
    jobs: [job],
  });
  assert.equal(proof.effect.name, "handover.json");
  assert.equal(proof.progress.activity, "handover");
  const finished = step(proof.state, { file_id: "handover" });
  assert.equal(finished.progress.activity, "handover");
  assert.equal(finished.progress.stage, "已交接");
  const done = finished.effect;
  assert.equal(done.kind, "complete");
  assert.equal(done.result.package_digest, "new");
  assert.equal(done.result.first_use_ref, "order");
});
test("only a business acceptance draft offers a structured retest on return", () => {
  for (const kind of ["definition", "acceptance", "release"]) {
    const prompt = step(
      {
        ...initial,
        phase: "draft",
        gate: { kind, proof: "sealed", role: "reviewer" },
      },
      { file_id: "file", sha256: "digest" },
    );
    assert.equal(
      Boolean(prompt.effect.schema.properties.retest),
      kind === "acceptance",
    );
    if (kind === "acceptance") {
      const answer = {
        reason: "negative accepted",
        retest: {
          clause: "exceptions",
          actual: "accepted",
          case: {
            kind: "negative",
            input: { amount: -1 },
            expected: {},
            reason: "INVALID",
          },
        },
      };
      const sent = step(prompt.state, { action: "return", answer });
      assert.equal(sent.effect.operation, "returnStep");
      assert.equal(sent.effect.input.proof, "sealed");
    }
  }
});

test("only the acceptance draft can send a return back to the business model", () => {
  for (const kind of ["definition", "acceptance", "release"]) {
    const prompt = step(
      {
        ...initial,
        phase: "draft",
        gate: { kind, proof: "sealed", role: "reviewer" },
      },
      { file_id: "file", sha256: "digest" },
    );
    assert.deepEqual(
      prompt.effect.schema.properties.target?.enum,
      kind === "acceptance" ? ["implementation", "model"] : undefined,
    );
    if (kind === "acceptance") {
      // The route is chosen by the host from the human's answer; the reducer only
      // forwards the return for the same sealed proof, whichever target was named.
      const sent = step(prompt.state, {
        action: "return",
        answer: { reason: "需求模型漏了例外条款", target: "model" },
      });
      assert.equal(sent.effect.operation, "returnStep");
      assert.equal(sent.effect.input.proof, "sealed");
      assert.equal(sent.effect.input.reason, "需求模型漏了例外条款");
    }
  }
});
test("a spent exploration allowance pauses, and only that pause accepts an extension up to the hard limit", () => {
  const first = study(initial, probe);
  const spent = { ...first.state, phase: "sent", calls: 24 };
  spent.jobs = spent.jobs.map(({ branch, ...job }) => job);
  const paused = step(spent, {});
  assert.equal(paused.effect.kind, "interaction");
  assert.equal(paused.state.phase, "paused");
  assert.equal(paused.state.quota_paused, true);
  assert.equal(paused.effect.schema.properties.extend_calls.maximum, 24);

  const extended = step(paused.state, {
    answer: { input: "继续试验", extend_calls: 5 },
  });
  assert.equal(extended.state.call_limit, 29);
  assert.equal(extended.state.quota_paused, false);
  assert.notEqual(extended.effect.kind, "interaction");

  // A pause for any other reason ignores the extension and answers the question as before.
  const other = step(
    { ...paused.state, quota_paused: false },
    { answer: { input: "按原文", extend_calls: 5 } },
  );
  assert.equal(other.state.call_limit, 24);

  // The platform limit holds however often it is extended.
  const capped = step(
    { ...paused.state, call_limit: 96, calls: 96 },
    { answer: { input: "再来", extend_calls: 24 } },
  );
  assert.equal(capped.effect.kind, "fail");
});

// The user chooses the repository once at intake; service materialization preserves it.
test("intake preserves the explicit repository choice without a second question", () => {
  for (const mode of ["create", "reuse"]) {
    const repository_request = { mode, repository: "owner/domain", private: true };
    const next = service({ ...args, input: { ...args.input, repository_request } });
    assert.equal(next.effect.kind, "business");
    assert.equal(next.effect.operation, "receive");
    assert.deepEqual(next.effect.data.repository_request, repository_request);
  }
});
