import assert from "node:assert/strict";
import test from "node:test";
import { hitsAt } from "../../scripts/quality/web-coverage.mjs";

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
