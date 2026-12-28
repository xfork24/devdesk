import { test } from "node:test";
import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { digestUpload } from "../../web/src/sdk/upload-digest.ts";

const chunk = 1 << 20;
test("browser upload digest matches SHA-256 with bounded reads", async () => {
  const signal = new AbortController().signal;
  for (const size of [0, 31, chunk, chunk + 1, 2 * chunk + 17]) {
    const bytes = Buffer.alloc(size, 0xa5);
    const blob = new Blob([bytes]);
    blob.arrayBuffer = () => assert.fail("whole-file read");
    const read = blob.slice.bind(blob);
    blob.slice = (a, b) => {
      assert.ok(b - a <= chunk);
      return read(a, b);
    };
    assert.equal(await digestUpload(blob, signal), createHash("sha256").update(bytes).digest("hex"));
  }
  await assert.rejects(digestUpload({ size: 64 * chunk + 1 }, signal), /64 MiB/);
});

test("cancelling the digest stops before a second chunk", async () => {
  const controller = new AbortController();
  let calls = 0;
  const blob = {
    size: 2 * chunk,
    slice() {
      calls++;
      controller.abort();
      return new Blob(["partial"]);
    },
  };
  await assert.rejects(digestUpload(blob, controller.signal), { name: "AbortError" });
  assert.equal(calls, 1);
});
