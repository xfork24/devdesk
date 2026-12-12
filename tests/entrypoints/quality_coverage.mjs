import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import test from "node:test";
import {
  hitsAt,
  matchingScripts,
} from "../../scripts/quality/web-coverage.mjs";

test("an unexecuted branch overrides the hit count of its enclosing function", () => {
  const functions = [
    { ranges: [{ startOffset: 0, endOffset: 15, count: 1 }] },
    {
      ranges: [
        { startOffset: 1, endOffset: 10, count: 1 },
        { startOffset: 4, endOffset: 7, count: 0 },
      ],
    },
  ];
  assert.deepEqual(hitsAt(functions, [0, 3, 4, 6, 7, 10, 15]), [
    true,
    true,
    false,
    false,
    true,
    true,
    false,
  ]);
});

test("a late source read retains hits only for the exact Chromium parse", () => {
  const text = 'console.log("工作台")';
  const hash = createHash("sha256").update(text).digest("hex");
  const chunks = new Map([["core/core.js", { text, hash }]]);
  const url = "http://127.0.0.1:4317/assets/core.js";
  const proof = { url, scriptId: "11", hash };
  const functions = [{ ranges: [{ startOffset: 0, endOffset: 2, count: 1 }] }];
  const entry = { url, scriptId: "11", functions };
  const profile = (entries, scripts) => [
    ...matchingScripts({ entries, documents: [scripts] }, chunks),
  ];
  const reload = { ...proof, scriptId: "17" };
  const matched = profile(
    [entry, { ...entry, scriptId: "17", source: text }],
    [reload, proof, proof],
  );
  assert.equal(matched.length, 2);
  assert.deepEqual(hitsAt(matched[0].entry.functions, [0, 2]), [true, false]);
  for (const scripts of [
    [],
    [reload],
    [{ ...proof, url: url + "?different" }],
    [{ ...proof, hash: "0".repeat(64) }],
    [proof, { ...proof, hash: "0".repeat(64) }],
    [{ ...proof, url: url + "?different" }, proof],
  ]) {
    assert.throws(() => profile([entry], scripts), /coverage/i);
  }
  const acrossNavigations = (next) => [
    ...matchingScripts(
      { entries: [entry], documents: [[proof], [next]] },
      chunks,
    ),
  ];
  assert.equal(acrossNavigations({ ...proof, url: url + "?other" }).length, 1);
  assert.throws(
    () => acrossNavigations({ ...proof, hash: "0".repeat(64) }),
    /Conflicting/,
  );
  assert.throws(() => profile([{ ...entry, source: text }], []), /source/);
  assert.throws(
    () => profile([{ ...entry, source: text }], [reload]),
    /source/,
  );
  for (const source of [null, "", text + " "]) {
    assert.throws(() => profile([{ ...entry, source }], [proof]), /source/);
  }
});
