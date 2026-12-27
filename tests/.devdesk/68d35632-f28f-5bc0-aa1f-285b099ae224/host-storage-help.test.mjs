import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { test } from 'node:test';

const sourcePath = 'crates/host/src/main.rs';
const baselineFile = new URL('./host-help-baseline.json', import.meta.url);
const storageAnchor = '       devdesk-host storage plan|migrate|upgrade-global|rollback --data PATH';
const newUsages = [
  '       devdesk-host storage backup --data PATH --out PATH',
  '       devdesk-host storage restore --data PATH --from PATH',
  '       devdesk-host storage admit --data PATH --reconciliation PATH',
];

function extractHelpLiteral(source) {
  const runs = [...source.matchAll(/^async fn run\(\)[^{\r\n]*\{([\s\S]*?)^\}/gm)];
  if (runs.length !== 1) {
    throw new Error(`${sourcePath}: expected one run() definition, found ${runs.length}`);
  }

  const body = runs[0][1];
  const guard = /if args\.iter\(\)\.any\(\|a\| a == "--help"\)\s*\{/;
  const branches = [...body.matchAll(new RegExp(`^[ \\t]*${guard.source}`, 'gm'))];
  if (branches.length !== 1) {
    throw new Error(`${sourcePath}: expected one --help branch in run(), found ${branches.length}`);
  }

  // Anchor to the run() prologue so a lookalike in a comment or later block cannot match.
  const args = /^\s*let args = std::env::args\(\)\.skip\(1\)\.collect::<Vec<_>>\(\);\s*/;
  const versionGuard = /if args\.iter\(\)\.any\(\|a\| a == "--version" \|\| a == "-V"\)\s*\{\s*/;
  const printVersion = /println!\("devdesk-host \{\}", env!\("CARGO_PKG_VERSION"\)\);\s*return Ok\(\(\)\);\s*\}\s*/;
  const prologue = new RegExp(args.source + versionGuard.source + printVersion.source);
  const prefix = prologue.exec(body);
  const branchStart = branches[0].index + branches[0][0].search(/\S/);
  if (prefix?.[0].length !== branchStart) {
    throw new Error(`${sourcePath}: could not locate the active --help branch after the version guard`);
  }

  const branchBody = body.slice(branches[0].index + branches[0][0].length);
  const print = /^\s*println!\(\s*("(?:[^"\\\r\n]|\\[^\r\n])*")\s*,\s*env!\("CARGO_PKG_VERSION"\)\s*,?\s*\)\s*;\s*return Ok\(\(\)\);\s*\}/;
  const match = print.exec(branchBody);
  if (!match) {
    throw new Error(`${sourcePath}: expected --help to print a single literal with the version argument and return`);
  }
  return match[1];
}

function decodeHelp(literal, description) {
  // Only escapes with identical meanings in the baseline Rust form and JSON are supported.
  if (typeof literal !== 'string' || !/^"(?:[^"\\\r\n]|\\["\\nrt])*"$/.test(literal)) {
    throw new Error(`${description}: expected a JSON-compatible Rust help string literal`);
  }
  try {
    return JSON.parse(literal);
  } catch (error) {
    throw new Error(`${description}: could not decode the help literal`, { cause: error });
  }
}

function readHelpLines() {
  const source = readFileSync(sourcePath, 'utf8');
  return decodeHelp(extractHelpLiteral(source), sourcePath).split('\n');
}

test('AC-1: three precise storage usages occur once and directly after the old usage', () => {
  const lines = readHelpLines();
  const diagnostics = [];
  const anchorCount = lines.filter((line) => line === storageAnchor).length;
  if (anchorCount !== 1) {
    diagnostics.push(`Expected one existing storage usage line, found ${anchorCount}`);
  }
  for (const usage of newUsages) {
    const count = lines.filter((line) => line === usage).length;
    if (count === 0) {
      diagnostics.push(`Missing exact usage line ${JSON.stringify(usage)}`);
    } else if (count > 1) {
      diagnostics.push(`Found ${count} copies of ${JSON.stringify(usage)}`);
    }
  }
  assert.equal(diagnostics.length, 0, diagnostics.join('\n'));

  const start = lines.indexOf(storageAnchor) + 1;
  assert.deepEqual(lines.slice(start, start + newUsages.length), newUsages,
    'Expected backup, restore and admit consecutively in that order just after the old storage usage');
});

test('AC-2: removing the new storage usages preserves the complete baseline help', () => {
  const lines = readHelpLines();
  const baseline = JSON.parse(readFileSync(baselineFile, 'utf8'));
  const expected = decodeHelp(baseline.rustLiteral, `baseline ${baseline.revision}`);

  const anchorIndex = lines.indexOf(storageAnchor);
  const start = anchorIndex + 1;
  // On the unfixed baseline the block is absent and the complete text is compared.
  if (anchorIndex !== -1 && newUsages.every((usage, offset) => lines[start + offset] === usage)) {
    lines.splice(start, newUsages.length);
  }
  assert.equal(lines.join('\n'), expected, `Help text differs from baseline ${baseline.revision}`);
});
