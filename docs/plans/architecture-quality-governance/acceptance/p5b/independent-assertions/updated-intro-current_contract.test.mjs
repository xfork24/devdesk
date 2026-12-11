import assert from 'node:assert/strict';
import {readFileSync} from 'node:fs';
import test from 'node:test';
test("updated-intro compares the visible value against current_contract", () => {
  const html = readFileSync(new URL('../../index.html', import.meta.url), 'utf8');
  assert.equal(html.match(/<p id="welcome-intro">([^<]+)<\/p>/u)?.[1], "这是 DevDesk 的软件交付验收页面。");
});
