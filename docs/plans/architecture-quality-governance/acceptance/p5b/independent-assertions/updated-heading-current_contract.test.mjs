import assert from 'node:assert/strict';
import {readFileSync} from 'node:fs';
import test from 'node:test';
test("updated-heading compares the visible value against current_contract", () => {
  const html = readFileSync(new URL('../../index.html', import.meta.url), 'utf8');
  assert.equal(html.match(/<h1>([^<]+)<\/h1>/u)?.[1], "欢迎！");
});
