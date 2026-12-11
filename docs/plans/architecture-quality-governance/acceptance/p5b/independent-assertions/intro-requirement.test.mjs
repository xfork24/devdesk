import assert from 'node:assert/strict';
import {readFileSync} from 'node:fs';
import test from 'node:test';
test("intro compares the visible value against requirement", () => {
  const html = readFileSync(new URL('../../index.html', import.meta.url), 'utf8');
  assert.equal(html.match(/<p id="welcome-intro">([^<]+)<\/p>/u)?.[1], "这是 DevDesk 的软件交付验收页面。");
});
