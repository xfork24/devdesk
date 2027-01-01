import assert from "node:assert/strict";
import test from "node:test";
import {
  candidate,
  report,
  itemOf,
  expectFailed,
  MATRIX_ITEM,
  matrixRecord,
  assertMatrixControl,
  environmentStates,
  clauseShapes,
  acceptanceTool,
  r10ToolInput,
  r10Nodes,
  r10Replace,
  r10ReviewOnly,
  r10Replacements,
} from "./support/trial-acceptance.mjs";

for (const mixed of clauseShapes) {
  for (const environmentDeclared of environmentStates) {
    const label = `${mixed ? "mixed" : "single"} ${environmentDeclared ? "environment-bound" : "environment-absent"}`;
    const seed = r10ToolInput(mixed);
    if (!environmentDeclared) delete seed.candidate.trial.environment;
    test(`R10-control ${label}`, () => {
      const result = acceptanceTool(seed);
      if (environmentDeclared) assertMatrixControl(result, mixed);
      else assert.equal(result?.submittable, false, "缺少候选隔离环境的对照必须拒收");
    });

    for (const { path, value } of [
      ...r10Nodes(seed.candidate, ["candidate"]), ...r10Nodes(seed.report, ["report"]),
      // Add the optional declaration only when testing that field. Otherwise
      // its contradiction could hide acceptance of malformed evidence.
      { path: ["report", "passed"], value: environmentDeclared },
    ]) {
      test(`R10-malformed ${label} ${path.join(".")}`, () => {
        const exceptions = [];
        const accepted = [];
        const reviewOnly = path[0] === "report" && Object.hasOwn(r10ReviewOnly, path[1]);
        for (const [replacement, malformed] of r10Replacements) {
          const input = structuredClone(seed);
          r10Replace(input, path, malformed);
          let result;
          try {
            result = acceptanceTool(input);
          } catch (error) {
            exceptions.push({ replacement, error: String(error) });
            continue;
          }
          // A replacement can match the valid value of match, diffs or passed.
          const unchanged = JSON.stringify(value) === JSON.stringify(malformed);
          if (!reviewOnly && !unchanged && result?.submittable !== false) {
            accepted.push({ replacement, submittable: result?.submittable ?? null });
          }
        }
        assert.deepEqual(exceptions, [], "畸形 JSON 必须返回验收结果");
        assert.deepEqual(accepted, [], "参与判定的字段畸形时必须拒收");
      });
    }
  }
}

for (const [label, mutate, field] of [
  ["trajectory sequence", (input, value) => { matrixRecord(input, "ev-round-2").sequence = value; }, /序号|sequence/],
  ["readback source_id", (input, value) => { matrixRecord(input, "ev-read-2").source_id = value; }, /原件|source_id/],
  ["draft obligation id", (input, value) => { input.report.opinions[0].obligations.push({ id: value }); }, /草稿义务|义务 ID/],
  ["draft verdict", (input, value) => { input.report.opinions[0].verdict = value; }, /申报结论|verdict/],
]) {
  for (const mixed of clauseShapes) {
    test(`R10-isolation ${label} ${mixed ? "mixed" : "single"}`, () => {
      const input = r10ToolInput(mixed);
      const control = itemOf(acceptanceTool(input), "C1");
      mutate(input, { toString: null });
      let result;
      assert.doesNotThrow(() => { result = acceptanceTool(input); });
      const error = expectFailed(result, MATRIX_ITEM, label);
      assert.ok(error.gaps.some(({ evidence_gap: gap }) => field.test(gap) && gap.includes("格式不符")),
        "对应的证据缺口必须包含字段和安全显示文本");
      assert.equal(itemOf(result, "C1")?.verdict, "passed");
      assert.deepEqual(itemOf(result, "C1"), control);
      assert.equal(result?.submittable, false);
    });
  }
}

for (const [scenario, computed, mutate] of [
  ["eligible with first-order deferral", true, () => {}],
  ["failed evidence", false, (input) => { matrixRecord(input, "ev-isolation").result = "failed"; }],
  ["invalid candidate binding with passed item", false, (input) => { input.report.build_id = "different-build"; }],
]) {
  for (const [label, declared] of [["omitted", undefined], ["true", true], ["false", false], ["string true", "true"]]) {
    test(`R10-summary ${scenario} passed=${label}`, () => {
      const input = r10ToolInput(true);
      mutate(input);
      if (declared !== undefined) input.report.passed = declared;
      const agrees = declared === undefined || declared === computed;
      const result = acceptanceTool(input);
      assert.equal(result?.submittable, computed && agrees);
      const hasPassedProblem = result?.problems?.some(({ code, message }) =>
        /\bpassed\b/.test(`${code} ${message}`));
      assert.equal(hasPassedProblem, !agrees, "不一致或非布尔 passed 必须单独报告");
    });
  }
}
