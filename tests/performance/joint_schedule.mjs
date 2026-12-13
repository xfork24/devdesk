// One clock for local rehearsal and independent load machines.
export function actions(clients, seconds, bursts = 0, reconnect = 0) {
  if (
    ![clients, seconds, bursts, reconnect].every(Number.isInteger) ||
    clients < 1 ||
    seconds < 1 ||
    bursts < 0 ||
    bursts > 30 ||
    bursts * 10 > seconds ||
    reconnect < 0 ||
    reconnect > clients ||
    (reconnect && seconds < 120)
  )
    throw Error("Invalid offered window");
  const plan = [];
  const add = (kind, n, at, client, extras = {}) =>
    plan.push({ kind, n, at, client, ...extras });
  for (const [kind, every] of [
    ["read", 1],
    ["write", 10],
    ["navigate", 20],
  ]) {
    for (let n = 0; n * every < seconds * clients; n++)
      add(kind, n, (n * every) / clients, n % clients);
  }
  for (let cycle = 0; cycle < bursts; cycle++)
    for (let i = 0; i < clients; i++) {
      const id = cycle * clients + i + seconds * clients;
      add("read", id, cycle * 10 + 2, i, { burst: cycle });
      add("write", id, cycle * 10 + 6, i, { burst: cycle });
    }
  for (let cycle = 0; cycle < 10; cycle++)
    for (let i = 0; i < reconnect; i++)
      add("reconnect", cycle, ((cycle + 0.5) * seconds) / 10, i);
  return plan.sort((a, b) => a.at - b.at);
}

export function evaluate(plan, rows, seconds) {
  const key = (r) => [r.kind, r.client, r.sequence ?? r.n].join("/");
  const requested = new Map(plan.map((t) => [key(t), t]));
  const seen = new Set(),
    issues = [],
    windows = [],
    bursts = new Map();
  const fail = (kind, info) => issues.push({ kind, info });
  const buckets = new Map();
  for (const task of plan) {
    const period = Math.floor(task.at / 300);
    const id = period + "/" + task.kind;
    if (!buckets.has(id))
      buckets.set(id, {
        period,
        kind: task.kind,
        count: 0,
        complete: 0,
        samples: [],
      });
    buckets.get(id).count++;
  }
  for (const r of rows) {
    if (r.kind === "initial") continue;
    const id = key(r),
      t = requested.get(id);
    if (!t || seen.has(id)) {
      fail("unexpected", id);
      continue;
    }
    seen.add(id);
    if (
      r.error ||
      !Number.isFinite(r.sent) ||
      !Number.isFinite(r.done) ||
      r.done < r.sent ||
      r.correct === false ||
      !Number.isFinite(r.scheduled_ms) ||
      r.scheduled_ms < 0
    ) {
      fail("incorrect", id);
      continue;
    }
    const bucket = buckets.get(Math.floor(t.at / 300) + "/" + r.kind);
    bucket.complete++;
    if (t.burst !== undefined) {
      const label = r.kind + "/" + t.burst;
      if (!bursts.has(label)) bursts.set(label, []);
      bursts.get(label).push(r);
    } else bucket.samples.push(r.scheduled_ms);
  }
  for (const [id, list] of bursts) {
    const start = Math.min(...list.map((r) => r.sent)),
      spread = Math.max(...list.map((r) => r.sent)) - start;
    const end = Math.max(...list.map((r) => r.done)) - start;
    if (spread > 100 || end > (id.startsWith("read/") ? 1000 : 2000))
      fail("burst", { id, spread, end });
  }
  for (const [id, b] of buckets) {
    const sorted = b.samples.sort((a, b) => a - b);
    const p = (q) => sorted[Math.ceil(q * sorted.length) - 1] ?? null;
    const [p95, p99] = {
      read: [200, 500],
      write: [300, 1000],
      navigate: [1000, 2000],
      reconnect: [3000, 3000],
    }[b.kind];
    const result = {
      window_start: b.period * 300,
      end: Math.min(seconds, (b.period + 1) * 300),
      kind: b.kind,
      offered: b.count,
      completed: b.complete,
      p95: p(0.95),
      p99: p(0.99),
    };
    windows.push(result);
    if (b.complete / b.count < 0.999 || p(0.95) > p95 || p(0.99) > p99)
      fail("window", id);
  }
  if (seen.size !== requested.size) fail("unsent", requested.size - seen.size);
  return {
    offered: requested.size,
    observed: seen.size,
    windows,
    issues,
    passed: !issues.length,
  };
}
