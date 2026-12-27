import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { mkdtempSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { before, describe, test } from 'node:test';
import { fileURLToPath } from 'node:url';
import reporter from '../../../plugins/software-development/runtime/node-reporter.mjs';

const reporterUrl = new URL('../../../plugins/software-development/runtime/node-reporter.mjs', import.meta.url);
const dateInput = '2025-06-01T10:20:30.456+08:00';
const isoDate = '2025-06-01T02:20:30.456Z';
const invalidDate = 'Invalid Date';
const fixtureImports = "import assert from 'node:assert/strict';\nimport test from 'node:test';\n";

const programmaticRunner = `
  import { run } from 'node:test';
  const { default: reporter } = await import(process.argv[2]);
  for await (const line of reporter(run({ files: [process.argv[3]] }))) {
    process.stdout.write(line);
  }
`;

function runFixture(source, { cli = false } = {}) {
  const directory = mkdtempSync(join(tmpdir(), 'node-reporter-date-'));
  try {
    const fixture = join(directory, 'fixture.mjs');
    writeFileSync(fixture, source);
    const runner = join(directory, 'runner.mjs');
    if (!cli) writeFileSync(runner, programmaticRunner);
    const args = cli
      ? ['--test', '--test-reporter', fileURLToPath(reporterUrl), fixture]
      : [runner, reporterUrl.href, fixture];
    const env = { ...process.env };
    delete env.NODE_TEST_CONTEXT;
    const child = spawnSync(process.execPath, args, { env, encoding: 'utf8', timeout: 10_000 });
    if (child.error || child.signal || child.stderr || !child.stdout?.trim()) {
      throw new Error(`Node fixture could not produce a report (status ${child.status}, signal ${child.signal}): ${child.stderr}`,
        { cause: child.error });
    }
    const records = child.stdout.trimEnd().split('\n').map(line => JSON.parse(line));
    if (!records.some(record => record.event === 'summary')) {
      throw new Error(`Missing Node fixture summary:\n${child.stdout}`);
    }
    return { records, status: child.status };
  } finally {
    rmSync(directory, { recursive: true, force: true });
  }
}

describe('dates in real Node assertion diagnostics', () => {
  let report;

  before(() => {
    report = runFixture(fixtureImports + `
      const date = () => new Date('${dateInput}');
      const invalid = () => new Date(NaN);
      test('valid direct', () => {
        assert.deepStrictEqual(date(), new Date('2025-06-02T02:20:30.456Z'), 'valid direct marker');
      });
      test('invalid direct', () => {
        assert.strictEqual(invalid(), invalid(), 'invalid direct marker');
      });
      test('mixed nested', () => {
        assert.deepStrictEqual(
          { marker: 'actual', values: [{ valid: date(), invalid: invalid() }, [date(), invalid()]] },
          [{ marker: 'expected', values: [{ valid: date(), invalid: invalid() }, [date(), invalid()]] }],
          'mixed nested marker',
        );
      });
    `).records;
  });

  function assertionCause(name, operator) {
    const record = report.find(row => row.event === 'fail' && row.diagnostic?.name === name);
    const cause = record?.diagnostic.details.error.cause;
    if (cause?.code !== 'ERR_ASSERTION') {
      throw new Error(`Missing fixture assertion "${name}": ${JSON.stringify(report)}`);
    }
    assert.equal(record.classification, 'assertion');
    assert.equal(cause.name, 'AssertionError');
    assert.equal(cause.operator, operator);
    assert.ok(cause.message.includes(`${name} marker`));
    assert.ok(cause.stack.includes('fixture.mjs'));
    return cause;
  }

  test('AC-1 renders direct dates in both assertion operands', () => {
    const { actual, expected } = assertionCause('valid direct', 'deepStrictEqual');
    assert.deepEqual([actual, expected], [isoDate, '2025-06-02T02:20:30.456Z']);
  });

  test('AC-1 renders dates at object and array positions in both operands', () => {
    const { actual, expected } = assertionCause('mixed nested', 'deepStrictEqual');
    assert.deepEqual(
      [actual.values[0].valid, actual.values[1][0], expected[0].values[0].valid, expected[0].values[1][0]],
      [isoDate, isoDate, isoDate, isoDate],
    );
  });

  test('AC-2 renders direct invalid dates and retains the original failure', () => {
    const { actual, expected } = assertionCause('invalid direct', 'strictEqual');
    assert.deepEqual([actual, expected], [invalidDate, invalidDate]);
  });

  test('AC-2 renders invalid dates at object and array positions in both operands', () => {
    const { actual, expected } = assertionCause('mixed nested', 'deepStrictEqual');
    assert.deepEqual(
      [actual.values[0].invalid, actual.values[1][1], expected[0].values[0].invalid, expected[0].values[1][1]],
      [invalidDate, invalidDate, invalidDate, invalidDate],
    );
  });
});

async function reportError(error) {
  const records = [];
  const events = [{ type: 'test:fail', data: { name: 'diagnostic fixture', details: { error } } }];
  for await (const line of reporter(events)) records.push(JSON.parse(line));
  if (records.length !== 1 || records[0].event !== 'fail') {
    throw new Error(`Expected one structured failure from the reporter: ${JSON.stringify(records)}`);
  }
  return records[0].diagnostic.details.error;
}

test('AC-3 uses the built-in function representation without reading its toString getter', async () => {
  let getterCalls = 0;
  function fn() {}
  Object.defineProperty(fn, 'toString', {
    get() {
      getterCalls++;
      return () => 'custom function text';
    },
  });
  const { actual } = await reportError({
    code: 'ERR_ASSERTION',
    actual: { fn, valid: new Date(dateInput), invalid: new Date(NaN) },
  });
  assert.equal(getterCalls, 0, 'reading the function toString getter runs user code');
  assert.deepEqual(actual, { fn: Function.prototype.toString.call(fn), valid: isoDate, invalid: invalidDate });
});

test('AC-3 leaves ordinary object and Date hooks untouched in direct and nested diagnostics', async () => {
  const calls = {};
  function probe(value, label, dateHooks = []) {
    const hook = key => {
      const name = `${label}.${String(key)}`;
      calls[name] = 0;
      return () => { calls[name]++; };
    };
    Object.defineProperties(value, {
      custom: { get: hook('custom') },
      toJSON: { value: hook('toJSON') },
    });
    for (const key of dateHooks) Object.defineProperty(value, key, { get: hook(key) });
    return value;
  }

  const hooks = ['getTime', 'toISOString', 'valueOf', Symbol.toStringTag];
  const result = await reportError({
    code: 'ERR_ASSERTION',
    actual: probe({ items: [probe({}, 'nested object'), probe(new Date(NaN), 'nested Date', hooks)] }, 'direct object'),
    expected: probe(new Date(dateInput), 'direct Date', hooks),
  });
  assert.deepEqual(Object.entries(calls).filter(([, count]) => count !== 0), []);
  assert.equal(result.actual.items[0].custom, '[Accessor]');
  assert.equal(result.actual.custom, '[Accessor]');
  assert.deepEqual([result.expected, result.actual.items[1]], [isoDate, invalidDate]);
});

for (const withDates of [false, true]) {
  test(`AC-4 retains ordinary values, circular references and Error details ${withDates ? 'with' : 'without'} dates`, async () => {
    const leaf = { ready: true };
    const actual = { label: 'payload', items: [leaf, leaf, null] };
    actual.self = actual;
    if (withDates) actual.items.push({ valid: new Date(dateInput), invalid: new Date(NaN) });
    const cause = new TypeError('source error');
    const error = new Error('outer error', { cause });
    // Use data descriptors so this fixture exercises stack text without V8's lazy accessor.
    Object.defineProperty(cause, 'stack', { value: 'TypeError: source error\n    at fixture:1:1' });
    Object.defineProperty(error, 'stack', { value: 'Error: outer error\n    at fixture:2:1' });
    error.code = 'ERR_ASSERTION';
    error.actual = actual;
    error.expected = { label: 'expected' };

    const items = [{ ready: true }, { ready: true }, null];
    if (withDates) items.push({ valid: isoDate, invalid: invalidDate });
    assert.deepEqual(await reportError(error), {
      name: 'Error', message: 'outer error', stack: 'Error: outer error\n    at fixture:2:1',
      code: 'ERR_ASSERTION', cause: {
        name: 'TypeError', message: 'source error', stack: 'TypeError: source error\n    at fixture:1:1',
      },
      actual: { label: 'payload', items, self: '[Circular]' },
      expected: { label: 'expected' },
    });
  });
}

test('AC-5 preserves the CLI report and exit contract for pass, assertion, aggregate and environment outcomes', () => {
  const cli = { cli: true };
  const passed = runFixture(fixtureImports + "test('pass', () => assert.equal(1, 1));", cli);
  const failed = runFixture(fixtureImports + `
    test('parent', async (parent) => {
      await parent.test('date assertion', () => assert.strictEqual(new Date('${dateInput}'), null));
    });
  `, cli);
  const empty = runFixture('// intentionally contains no tests\n', cli);
  const environment = runFixture(fixtureImports + "test('environment', () => { throw new Error('fixture error'); });", cli);

  assert.deepEqual([passed.status, failed.status, empty.status, environment.status], [0, 1, 0, 1]);
  for (const [fixture, counts] of [
    [passed, { tests: 1, passed: 1, failed: 0, topLevel: 1 }],
    [failed, { tests: 2, passed: 0, failed: 2, topLevel: 1 }],
    [empty, { tests: 1, passed: 1, failed: 0, topLevel: 1 }],
    [environment, { tests: 1, passed: 0, failed: 1, topLevel: 1 }],
  ]) {
    const { records } = fixture;
    assert.ok(records.every(record => record.devdesk_test_report === 1));
    assert.ok(records.every(record => ['fail', 'summary', 'diagnostic'].includes(record.event)));
    assert.deepEqual(records.filter(record => record.event === 'summary'), [{
      devdesk_test_report: 1, event: 'summary', counts: { ...counts, cancelled: 0, skipped: 0, todo: 0, suites: 0 },
    }]);
    const diagnostics = records.filter(record => record.event === 'diagnostic');
    assert.ok(diagnostics.length > 0);
    assert.ok(diagnostics.every(record => record.source === 'test:diagnostic'));
  }
  const failures = ({ records }) => records.filter(record => record.event === 'fail')
    .map(({ classification, codes, reason }) => [classification, codes, reason]);
  assert.deepEqual(failures(passed), []);
  assert.deepEqual(failures(failed), [
    ['assertion', ['ERR_TEST_FAILURE', 'ERR_ASSERTION'], undefined],
    ['aggregate', ['ERR_TEST_FAILURE', 'unknown'], undefined],
  ]);
  assert.deepEqual(failures(empty), [['environment', undefined, 'empty_test_file']]);
  assert.deepEqual(failures(environment), [['environment', ['ERR_TEST_FAILURE', 'Error'], undefined]]);
});
