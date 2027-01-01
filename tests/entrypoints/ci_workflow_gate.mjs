// Exercise the dependency gate with API responses; never call GitHub from tests.
import assert from 'node:assert/strict';
import { readdirSync, readFileSync } from 'node:fs';
import { execFileSync, spawnSync } from 'node:child_process';
import test from 'node:test';
import gate from '../../.github/scripts/e2e-gate.cjs';
import retry from '../../.github/scripts/runner-retry.cjs';

const repository = 'fixture/devdesk';
const run = (workflow, patch = {}) => ({
  id: workflow, workflow_id: workflow, run_number: 1, run_attempt: 1,
  head_sha: 'exact-sha', event: 'push', head_repository: { full_name: repository },
  status: 'completed', conclusion: 'success', ...patch,
});
async function ready(trigger, rust, web, release = [run(3)], quality = [run(4)]) {
  let upstream;
  const inputs = { "rust.yml": rust, "web.yml": web, "domain-release.yml": release, "quality-pilots.yml": quality };
  let result;
  const calls = [];
  await gate({
    context: { repo: { owner: 'fixture', repo: 'devdesk' }, payload: {
      repository: { full_name: repository }, workflow_run: trigger,
    } },
    github: { rest: { actions: { listWorkflowRuns: async (params) => {
      calls.push(params);
      assert.equal(params.head_sha, trigger.head_sha);
      assert.equal(params.event, trigger.event);
      return { data: { workflow_runs: inputs[params.workflow_id] } };
    } } } },
    core: { info() {}, setOutput(name, value) {
      if (name === 'upstream') upstream = JSON.parse(value);
      else { assert.equal(name, 'ready'); result = value; }
    } },
  });
  return { result, calls, upstream };
}
test('both workflows must succeed for the exact commit and event', async () => {
  assert.equal((await ready(run(1), [run(1)], [run(2)])).result, 'true');
  // A merge candidate, where every workflow runs.
  const candidate = (id, patch) => run(id, { event: 'merge_group', ...patch });
  const others = [[candidate(3)], [candidate(4)]];
  assert.equal((await ready(candidate(1), [candidate(1)], [candidate(2)], ...others)).result, 'true');
  for (const patch of [
    { status: 'in_progress', conclusion: null }, { conclusion: 'failure' },
    { conclusion: 'cancelled' }, { head_sha: 'other-sha' }, { event: 'pull_request' },
    { head_repository: { full_name: 'fork/devdesk' } },
  ]) assert.equal((await ready(candidate(1), [candidate(1)], [candidate(2, patch)], ...others)).result, 'false');
});
test('a workflow whose files a push or pull request leaves alone has no run to wait for', async () => {
  const web = await ready(run(2), [], [run(2)]);
  assert.equal(web.result, 'true');
  assert.deepEqual(web.upstream.map(row => row.workflow), ['web.yml', 'domain-release.yml', 'quality-pilots.yml']);
  const pr = (id) => run(id, { event: 'pull_request' });
  assert.equal((await ready(pr(2), [], [pr(2)], [], [])).result, 'true');
  // The run that completed has to be one of them.
  assert.equal((await ready(run(1), [], [run(2)])).result, 'false');
});
test('a failed or fork trigger does not inspect or execute source code', async () => {
  for (const patch of [{ conclusion: 'failure' }, { head_repository: { full_name: 'fork/devdesk' } }]) {
    const result = await ready(run(1, patch), [run(1)], [run(2)]);
    assert.equal(result.result, 'false');
    assert.deepEqual(result.calls, []);
  }
});
test('a newer failed run supersedes an older green run regardless of API ordering', async () => {
  assert.equal((await ready(run(1), [run(1)], [run(2), run(2, {
    id: 3, run_number: 2, conclusion: 'failure',
  })])).result, 'false');
  assert.equal((await ready(run(1), [run(1), run(1, {
    id: 3, run_number: 2,
  })], [run(2)])).result, 'false');
});
test('a stale completion cannot authorize a newer pending rerun', async () => {
  assert.equal((await ready(run(1), [run(1, {
    run_attempt: 2, status: 'in_progress', conclusion: null,
  })], [run(2)])).result, 'false');
  assert.equal((await ready(run(1, { run_attempt: 2 }), [run(1, {
    run_attempt: 2,
  })], [run(2)])).result, 'true');
});

test('only successful exact release and quality runs complete the merge candidate', async () => {
  for (const event of ['push', 'merge_group']) {
    // Another commit, branch or repository is no run of this one; only a push may lack one.
    const absent = event === 'push' ? 'true' : 'false';
    const runs = [1, 2, 3, 4].map(id => [run(id, { event })]);
    const good = await ready(runs[3][0], ...runs);
    assert.equal(good.result, 'true');
    assert.deepEqual(good.upstream.map(row => row.run), [1, 2, 3, 4]);
    for (const index of [2, 3]) {
      for (const [patch, expected] of [[{ head_sha: 'different' }, absent], [{ head_branch: 'other' }, absent],
        [{ event: 'workflow_dispatch' }, absent], [{ head_repository: { full_name: 'fork/x' } }, absent],
        [{ conclusion: 'failure' }, 'false'], [{ status: 'in_progress' }, 'false']]) {
        const bad = [...runs];
        bad[index] = [{ ...bad[index][0], ...patch }];
        assert.equal((await ready(runs[0][0], ...bad)).result, expected);
      }
      const missing = [...runs];
      missing[index] = [];
      assert.equal((await ready(runs[0][0], ...missing)).result, absent);
    }
  }
});
test('PR browser checks still run independently from candidate-only requirements', async () => {
  const pr = (id) => run(id, { event: 'pull_request' });
  const result = await ready(pr(2), [pr(1)], [pr(2)], [], []);
  assert.equal(result.result, 'true');
  assert.equal(result.calls.length, 2);
});

// What GitHub does with `paths`: the last pattern that matches a file decides about it.
const filters = Object.fromEntries(readdirSync(new URL('../../.github/workflows/', import.meta.url))
  .map((name) => [name, readFileSync(new URL('../../.github/workflows/' + name, import.meta.url), 'utf8')])
  .filter(([, text]) => /^  push:$/m.test(text))
  .map(([name, text]) => {
    const block = text.match(/^    paths: &paths\n((?:      - .+\n)+)/m);
    assert.ok(block, name + ' runs on every push');
    assert.match(text, /^  pull_request:\n    paths: \*paths$/m, name);
    return [name.replace('.yml', ''), block[1].trim().split('\n').map((line) => line.trim().slice(2).replace(/^'(.*)'$/, '$1'))];
  }));
const matcher = (pattern) => new RegExp('^' + pattern.replace(/[.+^${}()|[\]\\]/g, '\\$&')
  .replace(/\*\*\/|\*\*|\*/g, (star) => ({ '**/': '(?:.*/)?', '**': '.*', '*': '[^/]*' })[star]) + '$');
const started = (file) => Object.entries(filters).filter(([, patterns]) => patterns.reduce((matched, pattern) =>
  matcher(pattern.replace(/^!/, '')).test(file) ? !pattern.startsWith('!') : matched, false)).map(([name]) => name).sort();

test('a change starts only the workflows that read it', () => {
  const host = ['docs', 'domain-release', 'quality-pilots', 'runtime', 'rust'];
  for (const [file, expected] of Object.entries({
    'docs/plans/example/PLAN.md': ['docs'],
    'README.md': ['docs'],
    '.gitignore': [],
    'web/src/core/App.tsx': ['docs', 'domain-release', 'quality-pilots', 'web'],
    'tests/browser/core/example.spec.ts': ['quality-pilots', 'web'],
    'tests/performance/step_gaps.py': ['quality-pilots'],
    'crates/core/src/lib.rs': host,
    'crates/spi/src/rpc_contracts.json': [...host, 'web'],
    'kernel/core/tools/example.json': [...host, 'web'],
    'plugins/software-development/catalog/defaults.json': ['domain-release', 'quality-pilots', 'runtime', 'rust', 'web'],
    'plugins/software-development/web/src/App.tsx': ['domain-release', 'quality-pilots', 'runtime', 'web'],
    'Cargo.lock': ['dependency-audit', 'domain-release', 'quality-pilots', 'runtime', 'rust'],
    'web/package-lock.json': ['dependency-audit', 'docs', 'domain-release', 'quality-pilots', 'web'],
    '.github/workflows/runtime.yml': ['docs', 'runtime', 'web'],
  })) assert.deepEqual(started(file), expected, file);
});

test('no tracked file is left without a workflow by accident', () => {
  const root = new URL('../../', import.meta.url).pathname;
  const files = execFileSync('git', ['ls-files', '-z'], { cwd: root, encoding: 'utf8', maxBuffer: 1 << 26 }).split('\0').filter(Boolean);
  // A delivery keeps its own evidence on its branch. Nothing builds from it.
  const evidence = /^evidence\/\.devdesk\/[0-9a-f-]{36}\//;
  const outside = new Set(files.filter((file) => !evidence.test(file) && !started(file).length));
  assert.deepEqual([...outside].sort(), ['.editorconfig', '.gitignore', '.nvmrc']);
});

test('native acceptance reads the exact event commit and the historical export baseline', () => {
  const workflow = readFileSync(new URL('../../.github/workflows/e2e.yml', import.meta.url), 'utf8');
  const job = workflow.split('\n  acceptance:\n')[1].split('\n  e2e:\n')[0];
  const checkout = job.split('      - uses: actions/checkout@')[1].split('\n      - ')[0];
  assert.match(checkout, /^          ref: \$\{\{ github\.event\.workflow_run\.head_sha \}\}$/m);
  assert.match(checkout, /^          fetch-depth: 0$/m);
  assert.match(checkout, /^          persist-credentials: false$/m);
});

test('release CI and its default domain set require only repository-owned sources', () => {
  const workflow = readFileSync(new URL('../../.github/workflows/domain-release.yml', import.meta.url), 'utf8');
  assert.doesNotMatch(workflow, /pile-driving-report|external-report|DEVDESK_REPORT_READ_TOKEN|repository:\s*\$\{\{/);
  const domains = new URL('../../scripts/release/domains.py', import.meta.url);
  const listed = execFileSync('python3', [domains.pathname, 'list'], {
    env: { ...process.env, DEVDESK_REPORT_SOURCE: '/missing-external-checkout' }, encoding: 'utf8',
  }).trim().split('\n');
  assert.deepEqual(listed.sort(), ['domain-onboarding', 'software-development']);
  assert.match(execFileSync('python3', [domains.pathname, 'list', '--include-external'], {
    encoding: 'utf8',
  }), /^pile-driving-report$/m);
});

test('only a successful native, debug and release matrix authorizes the E2E receipt', () => {
  const workflow = readFileSync(new URL('../../.github/workflows/e2e.yml', import.meta.url), 'utf8');
  const [matrix, receipt] = workflow.split('\n  e2e:\n');
  assert.ok(matrix.includes('suite: [native, debug, release]'));
  for (const suite of ['native', 'debug', 'release'])
    assert.ok(matrix.includes("if: matrix.suite == '" + suite + "'"));
  assert.ok(receipt.includes('needs: [prerequisites, acceptance]'));
  assert.ok(receipt.includes('RESULT: ${{ needs.acceptance.result }}'));
  assert.ok(receipt.includes('run: test "$RESULT" = success'));
  assert.ok(receipt.includes('ref: ${{ github.event.workflow_run.head_sha }}'));
});

test('external packages require an explicit authorized checkout', () => {
  const domains = new URL('../../scripts/release/domains.py', import.meta.url);
  const env = { ...process.env };
  delete env.DEVDESK_REPORT_SOURCE;
  for (const source of [env, { ...env, DEVDESK_REPORT_SOURCE: '/missing-external-checkout' }]) {
    const result = spawnSync('python3', [domains.pathname, 'version', '--name', 'pile-driving-report'],
      { env: source, encoding: 'utf8' });
    assert.notEqual(result.status, 0);
    assert.match(result.stderr, /DEVDESK_REPORT_SOURCE.*xfork24\/chec-integration-test/);
  }
});

const unacquired = 'The job was not acquired by Runner of type hosted even after multiple attempts';
async function retried(trigger, jobs, { runs = [trigger], annotations = {} } = {}) {
  const calls = [];
  const actions = {
    listWorkflowRuns: async (params) => {
      assert.equal(params.workflow_id, trigger.workflow_id);
      assert.equal(params.event, trigger.event);
      assert.equal(params.branch, trigger.head_branch);
      return { data: { workflow_runs: runs } };
    },
    listJobsForWorkflowRun: async (params) => {
      assert.equal(params.run_id, trigger.id);
      return { data: { jobs } };
    },
    reRunJobForWorkflowRun: async ({ job_id }) => { calls.push(job_id); },
  };
  await retry({
    context: { repo: { owner: 'fixture', repo: 'devdesk' }, payload: {
      repository: { full_name: repository }, workflow_run: trigger,
    } },
    github: { rest: { actions, checks: { listAnnotations: async ({ check_run_id }) => ({
      data: (annotations[check_run_id] ?? []).map(message => ({ message })),
    }) } } },
    core: { info() {} },
  });
  return calls;
}
const lost = { id: 11, name: 'Rust (macos-latest)', conclusion: 'cancelled', steps: [] };
const required = { id: 12, name: 'Required Rust matrix', conclusion: 'failure', steps: [{}] };
const failed = run(1, { conclusion: 'failure', head_branch: 'main' });

test('a job that no hosted runner acquired is run again', async () => {
  const annotations = { 11: ['Longer queue times.', unacquired] };
  assert.deepEqual(await retried(failed, [lost, required], { annotations }), [11]);
  assert.deepEqual(await retried({ ...failed, conclusion: 'cancelled' }, [lost], { annotations }), [11]);
});
test('real failures and requested cancellations are never run again', async () => {
  const started = { ...lost, steps: [{ conclusion: 'cancelled' }] };
  const broken = { ...lost, conclusion: 'failure', steps: [{ conclusion: 'failure' }] };
  assert.deepEqual(await retried(failed, [lost, required]), []);
  for (const job of [started, broken])
    assert.deepEqual(await retried(failed, [job, required], { annotations: { 11: ['Process failed'] } }), []);
});
test('runner retries are bounded and never disturb a newer run or a fork', async () => {
  const annotations = { 11: [unacquired] };
  const again = (patch, options) => retried({ ...failed, ...patch }, [lost], { annotations, ...options });
  assert.deepEqual(await again({ run_attempt: 3 }), [11]);
  assert.deepEqual(await again({ run_attempt: 4 }), []);
  assert.deepEqual(await again({ conclusion: 'success' }), []);
  assert.deepEqual(await again({ head_repository: { full_name: 'fork/devdesk' } }), []);
  assert.deepEqual(await again({}, { runs: [failed, { ...failed, id: 9, run_number: 2 }] }), []);
  assert.deepEqual(await again({}, { runs: [{ ...failed, run_attempt: 2 }] }), []);
});
test('runner retry covers every workflow that uses hosted macOS', () => {
  const read = (name) => readFileSync(new URL('../../.github/workflows/' + name, import.meta.url), 'utf8');
  const workflow = read('runner-retry.yml');
  const watched = JSON.parse(workflow.match(/^    workflows: (\[.*\])$/m)[1]);
  const macos = readdirSync(new URL('../../.github/workflows/', import.meta.url))
    .map(read).filter(source => /os: \[.*macos-/.test(source)).map(source => source.match(/^name: (.+)$/m)[1]);
  assert.deepEqual(watched.sort(), macos.sort());
  assert.match(workflow, /ref: \$\{\{ github\.event\.repository\.default_branch \}\}/);
});
