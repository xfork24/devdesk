import assert from "node:assert/strict";
import test from "node:test";
import {
  ENVIRONMENT,
  signedItem,
  candidate,
  report,
  opinion,
  deferForm,
  adjudicate,
  itemOf,
  expectFailed,
  devGap,
  opsGap,
  MATRIX_ITEM,
  matrixBase,
  matrixTrace,
  matrixRead,
  matrixFirstOrder,
  evidenceMatrixInput,
  matrixRecord,
  requiredRecordFields,
  requiredTypeFields,
  environmentStates,
  clauseShapes,
  fieldInput,
  removeCandidateEnvironment,
  assertFieldControl,
  rejectionIssues,
  r4RecordCases,
  referenceCases,
} from "./support/trial-acceptance.mjs";

for (const [obligation, recordId, detail] of r4RecordCases) {
  for (const mixed of clauseShapes) {
    test(`R4-control ${obligation.type} ${mixed ? "mixed" : "single"}`, () => {
      assertFieldControl(fieldInput(obligation, mixed), mixed);
    });
    for (const environmentDeclared of environmentStates) {
      const context = `${mixed ? "mixed" : "single"} ${environmentDeclared ? "environment-bound" : "environment-absent"}`;
      for (const [field, empty, other, unknown, fieldPattern] of [
        ...requiredRecordFields, ...requiredTypeFields[obligation.type],
      ]) {
        test(`R4-fields ${obligation.type} ${context} ${field}`, () => {
          const failures = [];
          for (const [variant, value] of [
            ["deleted", undefined], ["empty", empty], ["different", other], ["unknown", unknown],
          ]) {
            const input = fieldInput(obligation, mixed);
            if (!environmentDeclared) removeCandidateEnvironment(input);
            const record = matrixRecord(input, recordId);
            const target = field === "files[0].id" ? record.files[0] : record;
            const key = field === "files[0].id" ? "id" : field;
            if (value === undefined) delete target[key];
            else target[key] = value;
            const location = field === "id" || field === "kind" ? new RegExp(recordId) : detail;
            const { issues, gaps } = rejectionIssues(input, obligation, fieldPattern, location, environmentDeclared);
            if (issues.length) failures.push({ variant, issues, gaps });
          }
          assert.deepEqual(failures, [], `${obligation.id} / ${recordId} / ${field}`);
        });
      }
    }
  }
}

for (const [obligation, recordId, field, detail] of referenceCases) {
  for (const mixed of clauseShapes) {
    for (const environmentDeclared of environmentStates) {
      test(`R4-references ${obligation.type} ${mixed ? "mixed" : "single"} ${environmentDeclared ? "bound" : "absent"}`, () => {
        const input = fieldInput(obligation, mixed);
        if (!environmentDeclared) removeCandidateEnvironment(input);
        const draft = input.report.opinions[0].obligations.find(({ id }) => id === obligation.id);
        draft.credentials = draft.credentials.filter((id) => id !== recordId);
        const { issues, gaps } = rejectionIssues(input, obligation, field, detail, environmentDeclared);
        assert.deepEqual(issues, [], JSON.stringify(gaps));
      });
    }
  }
}

for (const mixed of clauseShapes) {
  for (const environmentDeclared of environmentStates) {
    test(`R4-lock readback ${mixed ? "mixed" : "single"} ${environmentDeclared ? "bound" : "absent"}`, () => {
      const input = fieldInput(matrixRead, mixed);
      // An unrelated lock exists in the inventory, without a signed or cited
      // baseline. It cannot establish either of the two original files.
      input.candidate.evidence.open.pop();
      input.report.opinions.pop();
      const lock = matrixRecord(input, "ev-base-1");
      delete lock.obligation_id;
      if (!environmentDeclared) removeCandidateEnvironment(input);
      const { issues, gaps } = rejectionIssues(input, matrixRead, /锁定|原件/, /orig-2/, environmentDeclared);
      assert.deepEqual(issues, [], JSON.stringify(gaps));

      // Supply the signed, cited lock on retest. The missing environment must
      // still block the field obligation until the candidate is corrected.
      const corrected = fieldInput(matrixRead, mixed);
      if (!environmentDeclared) {
        removeCandidateEnvironment(corrected);
        const result = adjudicate(corrected);
        const error = expectFailed(result, MATRIX_ITEM, "仅补齐锁定记录");
        assert.equal(result?.submittable, false);
        assert.ok(error.gaps?.some(({ obligation_id, evidence_gap }) =>
          obligation_id === matrixRead.id && /环境/.test(evidence_gap)));
      }
      assertFieldControl(fieldInput(matrixRead, mixed), mixed);
    });
  }
}

test("R4-first-order 仅正式首单义务无需声明试装环境", () => {
  const item = signedItem({ id: "PILOT", text: "由试点人在正式首单确认。" }, matrixFirstOrder);
  const input = {
    candidate: candidate([item], []),
    report: report([opinion(item.id, "not_reviewed", [{ id: matrixFirstOrder.id }], undefined, deferForm())]),
  };
  removeCandidateEnvironment(input);
  const result = adjudicate(input);
  assert.equal(itemOf(result, item.id)?.verdict, "not_reviewed");
  assert.ok(itemOf(result, item.id)?.defer?.first_order_check.includes(matrixFirstOrder.first_order_check));
  assert.equal(result?.submittable, false);
});

test("R4-environment 候选环境声明无效时，逐项报告现场环境缺口", () => {
  const failures = [];
  for (const [variant, value] of [
    ["deleted", undefined], ["empty", ""], ["different", "sandbox-west"], ["unknown", {}],
  ]) {
    const input = evidenceMatrixInput(true);
    if (value === undefined) delete input.candidate.trial.environment;
    else input.candidate.trial.environment = value;
    const result = adjudicate(input);
    const entry = itemOf(result, MATRIX_ITEM);
    const gaps = entry?.error?.gaps ?? [];
    const missing = r4RecordCases.filter(([obligation]) => {
      const owner = obligation === matrixBase ? devGap : opsGap;
      const [, , role, step] = owner(obligation.id, /环境/);
      return !gaps.some((gap) => gap.obligation_id === obligation.id && /环境/.test(gap.evidence_gap) &&
        gap.role === role && gap.return_step === step && /复验|重新独立验收/.test(gap.recheck));
    }).map(([obligation]) => obligation.id);
    if (entry?.verdict !== "failed" || result?.submittable !== false || entry?.defer || missing.length) {
      failures.push({ variant, verdict: entry?.verdict, submittable: result?.submittable, missing });
    }
  }
  assert.deepEqual(failures, []);
});

test("R4-retest 混合条款补环境后仍缺末条轨迹结果，补齐后仅正式首单延期", () => {
  const input = evidenceMatrixInput(true);
  removeCandidateEnvironment(input);
  const trace = matrixRecord(input, "ev-round-3");
  delete trace.result;
  const first = rejectionIssues(input, matrixTrace, /通过|结果/, /ev-round-3/, false);

  input.candidate.trial.environment = ENVIRONMENT;
  for (const record of input.candidate.trial.records) record.environment = ENVIRONMENT;
  const second = rejectionIssues(input, matrixTrace, /通过|结果/, /ev-round-3/, true);
  const expectedRemaining = itemOf(adjudicate(input), MATRIX_ITEM)?.error?.gaps
    ?.map(({ obligation_id }) => obligation_id);
  trace.result = "passed";
  assertFieldControl(input, true);

  assert.deepEqual(second.issues, [], JSON.stringify(second.gaps));
  assert.deepEqual([...new Set(expectedRemaining)], [matrixTrace.id], "补齐环境后只保留未补的轨迹缺口");
  assert.deepEqual(first.issues, [], JSON.stringify(first.gaps));
});
