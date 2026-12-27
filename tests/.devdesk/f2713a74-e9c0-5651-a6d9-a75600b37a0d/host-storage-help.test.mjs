import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { test } from 'node:test';

const storageAnchor = '       devdesk-host storage plan|migrate|upgrade-global|rollback --data PATH';
const expectedLines = [
  '       devdesk-host storage backup --data PATH --out PATH',
  '       devdesk-host storage restore --data PATH --from PATH',
  '       devdesk-host storage admit --data PATH --reconciliation PATH',
];

// Match the existing run() and its direct help branch without scanning unrelated
// Rust strings for command usages. The help literal uses JSON-compatible escapes.
const source = readFileSync('crates/host/src/main.rs', 'utf8');
const runFunctions = [...source.matchAll(/^async fn run\(\)[^\n]*\{\r?\n([\s\S]*?)^\}/gm)];
assert.equal(runFunctions.length, 1, 'expected one top-level run() function');
const helpBranches = [...runFunctions[0][1].matchAll(
  /^    if args\.iter\(\)\.any\(\|a\| a == "--help"\) \{([\s\S]*?)^    \}/gm,
)];
assert.equal(helpBranches.length, 1, 'expected one direct --help branch in run()');
const helpBody = helpBranches[0][1];
const printCall = /^\s*println!\s*\(\s*("(?:[^"\\]|\\.)*")/.exec(helpBody);
assert.ok(printCall, 'expected a println! with a string literal in the --help branch');
const template = JSON.parse(printCall[1]);

function storageInsertionIndex(lines) {
  const anchor = lines.indexOf(storageAnchor);
  assert.notEqual(anchor, -1, 'the original storage usage line must be present');
  assert.equal(lines.lastIndexOf(storageAnchor), anchor, 'the original storage usage line must be unique');
  return anchor + 1;
}

test('AC-1 lists the three storage usages once, in order after the original storage usage', () => {
  const lines = template.split('\n');
  const insertion = storageInsertionIndex(lines);
  const missing = expectedLines.filter((expected) => !lines.includes(expected));
  assert.deepEqual(missing, [], 'missing exact storage usage lines in the --help template');

  for (const operation of ['backup', 'restore', 'admit']) {
    const usagePrefix = new RegExp(`\\bdevdesk-host[ \\t]+storage[ \\t]+${operation}\\b`, 'g');
    assert.equal([...template.matchAll(usagePrefix)].length, 1, `${operation} usage must occur exactly once`);
  }
  assert.deepEqual(lines.slice(insertion, insertion + expectedLines.length), expectedLines,
    'the new storage usages must be consecutive immediately after the original storage usage');
});

test('AC-2 preserves the complete baseline help after removing the three added usages', () => {
  const baselinePath = new URL('./host-help-baseline.json', import.meta.url);
  const baseline = JSON.parse(readFileSync(baselinePath, 'utf8'));
  const lines = template.split('\n');
  const insertion = storageInsertionIndex(lines);
  const inserted = lines.slice(insertion, insertion + expectedLines.length);

  // Remove only the approved block. On Red, compare the original template as read.
  if (inserted.join('\n') === expectedLines.join('\n')) {
    lines.splice(insertion, expectedLines.length);
  }
  assert.equal(lines.join('\n'), baseline.template, `original help from ${baseline.revision} must match exactly`);
});

test('AC-3 prints help with the package version and returns success immediately', () => {
  assert.match(helpBody.slice(printCall[0].length),
    /^\s*,\s*env!\s*\(\s*"CARGO_PKG_VERSION"\s*\)\s*,?\s*\)\s*;\s*return\s+Ok\(\s*\(\s*\)\s*\)\s*;\s*$/,
    'the version argument must be followed by an immediate successful return');
});
