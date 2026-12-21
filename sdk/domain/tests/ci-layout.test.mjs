// A delivery that changes a service keeps it in its own services/<short>/ directory.
import assert from "node:assert/strict";
import test from "node:test";
import { layoutProblems } from "../lib/ci.mjs";

const manifest = { id: "piling.report" };
const v3 = { version: 3, bundles: [{ directory: "services/daily" }] };

test("改动的服务在自己的 services 目录里才通过", () => {
  assert.deepEqual(layoutProblems(v3, manifest, ["daily"]), []);
  assert.deepEqual(layoutProblems(v3, manifest, ["piling.report.daily"]), []);
});

test("改动仍内联在 domain.json 的服务被指出并说明怎么搬", () => {
  const [problem] = layoutProblems({ version: 2, bundles: [] }, manifest, ["daily"]);
  assert.match(problem, /services\/daily\//);
  assert.match(problem, /migrate --to v3/);
  assert.equal(layoutProblems(v3, manifest, ["daily", "weekly"]).length, 1);
});
