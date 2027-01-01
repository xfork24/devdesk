// One broken clause is reported in its own place and leaves the verdict of every other clause alone.
import assert from "node:assert/strict";
import test from "node:test";
import {
  MATRIX_ITEM,
  acceptanceTool,
  expectFailed,
  itemOf,
  obIso,
  opinion,
  r10Nodes,
  r10Replace,
  r10Replacements,
  r10ToolInput,
  signedItem,
} from "./support/trial-acceptance.mjs";

const malformed = { toString: null };

for (const [name, value] of [...r10Replacements, ["duplicate", "C1"]]) {
  test(`签署项 ID ${name}：原位保留失败结论和 ID 缺口`, () => {
    const input = r10ToolInput();
    input.candidate.evidence.open[0].id = value;
    const result = acceptanceTool(input);
    assert.equal(result.items.length, 2, "每个签署项都有一条结论");
    const [broken, other] = result.items;
    assert.equal(broken.verdict, "failed");
    assert.ok(broken.id.trim(), "结论带可读的位置标识");
    assert.ok(broken.error.gaps.some((gap) => /签署项.*ID/.test(gap.evidence_gap) && gap.return_step && gap.recheck));
    assert.equal(other.id, "C1");
    // A repeated ID makes both unusable: nobody can say which one an opinion means.
    assert.equal(other.verdict, value === "C1" ? "failed" : "passed");
    assert.equal(result.submittable, false);
  });
}

test("签署项本身不是对象时也占一个位置", () => {
  const input = r10ToolInput();
  input.candidate.evidence.open.splice(1, 0, null);
  const result = acceptanceTool(input);
  assert.deepEqual(result.items.map(({ verdict }) => verdict), ["passed", "failed", "passed"]);
});

for (const [name, entry] of [
  ["ID 畸形", { id: malformed, credentials: ["ev-control"] }],
  ["ID 缺失", { credentials: ["ev-control"] }],
  ["没有对应的签署义务", { id: "unsigned", credentials: ["ev-control"] }],
  ["写成别的条款的义务", { id: "C1-A", credentials: ["ev-control"] }],
  ["重复条目", { id: "audit-isolation", credentials: ["ev-control"] }],
]) {
  test(`草稿条目${name}，不占用别的条款的凭据`, () => {
    const input = r10ToolInput();
    input.report.opinions[0].obligations.push(entry);
    const result = acceptanceTool(input);
    expectFailed(result, MATRIX_ITEM, name);
    assert.equal(itemOf(result, "C1").verdict, "passed");
  });
}

test("首单义务误带凭据，不占用别的条款的凭据", () => {
  const input = r10ToolInput(true);
  input.report.opinions[0].obligations.at(-1).credentials = ["ev-control"];
  const result = acceptanceTool(input);
  expectFailed(result, MATRIX_ITEM, "首单义务带凭据");
  assert.equal(itemOf(result, "C1").verdict, "passed");
});

test("两个有效声明引用同一份凭据，两边都不通过", () => {
  const input = r10ToolInput();
  const second = signedItem({ id: "C2", text: "隔离试装中核对另一目录权限。" }, obIso("C2-A"));
  input.candidate.evidence.open.push(second);
  input.report.opinions.push(opinion("C2", "passed", [obIso("C2-A", ["ev-control"])]));
  const result = acceptanceTool(input);
  for (const id of ["C1", "C2"]) assert.match(expectFailed(result, id, id).evidence_gap, /重复引用/);
  assert.equal(itemOf(result, MATRIX_ITEM).verdict, "passed");
});

// Everything that belongs to the first clause: the signed item, its opinion and its own records.
// C1 shares nothing with it, so no damage to the first clause may reach C1.
test("逐个破坏第一条的任一节点，第二条的结论都不变", () => {
  for (const mixed of [false, true]) {
    const seed = r10ToolInput(mixed);
    const control = itemOf(acceptanceTool(seed), "C1");
    assert.equal(control.verdict, "passed");
    const records = seed.candidate.trial.records.flatMap((record, index) =>
      record.obligation_id === "C1-A" ? [] : [[["candidate", "trial", "records", index], record]]);
    const own = [
      [["candidate", "evidence", "open", 0], seed.candidate.evidence.open[0]],
      [["report", "opinions", 0], seed.report.opinions[0]],
      ...records,
    ];
    const affected = [];
    for (const [root, tree] of own) {
      for (const { path } of r10Nodes(tree, root)) {
        for (const [name, value] of [...r10Replacements, ["deleted", undefined]]) {
          const input = structuredClone(seed);
          if (value !== undefined) r10Replace(input, path, value);
          else {
            const parent = path.slice(0, -1).reduce((node, key) => node[key], input);
            if (Array.isArray(parent)) parent.splice(path.at(-1), 1);
            else delete parent[path.at(-1)];
          }
          const entry = itemOf(acceptanceTool(input), "C1");
          if (entry?.verdict !== "passed") affected.push(`${mixed} ${path.join(".")} ${name}`);
        }
      }
    }
    assert.deepEqual(affected, []);
  }
});

test("一条的锁定记录供另一条回读使用时，锁定条款的正文缺陷不影响回读，ID 损坏只报锁定缺失", () => {
  const input = r10ToolInput();
  const [main] = input.candidate.evidence.open;
  const base = main.obligations.shift();
  const draft = input.report.opinions[0].obligations.shift();
  input.candidate.evidence.open.push({ id: "LOCK", text: "改码前锁定原件。", obligations: [base] });
  input.report.opinions.push(opinion("LOCK", "passed", [draft]));
  assert.equal(itemOf(acceptanceTool(input), MATRIX_ITEM).verdict, "passed");
  for (const [field, value] of [["id", malformed], ["text", " "]]) {
    const broken = structuredClone(input);
    broken.candidate.evidence.open[2][field] = value;
    const result = acceptanceTool(broken);
    assert.equal(result.items[2].verdict, "failed", field);
    assert.equal(itemOf(result, "C1").verdict, "passed", field);
    // Without a usable ID no opinion is bound to the lock, so the readback really lacks it.
    const readback = itemOf(result, MATRIX_ITEM);
    if (field === "text") assert.equal(readback.verdict, "passed", field);
    else assert.match(JSON.stringify(readback), /缺少唯一可信的锁定记录/u);
  }
});
