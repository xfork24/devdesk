#!/usr/bin/env python3
"""Local open-arrival HTTP/SSE load with durable writes and ongoing workflow work.

All scheduled requests, generator queuing, failures and raw replies are counted.
The opt-in fixture owns a fresh dataset. This is local W1 evidence, not formal P6.
"""
import argparse
from collections import defaultdict
from contextlib import closing
from concurrent.futures import ThreadPoolExecutor, wait
import hashlib
import gzip
import http.client
import json
import math
import os
from pathlib import Path
import select
import shutil
import signal
import sqlite3
import subprocess
import sys
import threading
import time
import urllib.error
import urllib.parse
import urllib.request
import uuid

from pathlib import Path as _Path
import sys as _sys
_sys.path.insert(0, str(_Path(__file__).resolve().parents[1] / "support"))
from host_session import session_body
from joint_exchange import publish, start_remote
from scheduling_evidence import dispatch_phases, read_target, scheduler_trace

# Writing the history is not measured. Ten projects at scale 10 need more than 15 minutes on a busy machine.
SEED_SECONDS = 3600



class RpcTransport:
    """Optional one socket per foreground worker. Never replay a failed POST."""

    def __init__(self, persistent):
        self.persistent = persistent
        self.worker = threading.local()
        self.connections = []
        self.lock = threading.Lock()

    def close(self):
        # Only called after worker shutdown.
        for connection in self.connections:
            connection.close()
        self.connections.clear()

    def exchange(self, request, row):
        start = time.monotonic()
        connection = None
        try:
            if self.persistent and row["label"] in ("read", "write"):
                connection = getattr(self.worker, "connection", None)
                if connection is None:
                    factory = http.client.HTTPSConnection if request.type == "https" else http.client.HTTPConnection
                    connection = self.worker.connection = factory(request.host, timeout=30)
                    with self.lock:
                        self.connections.append(connection)
                row["reused"] = connection.sock is not None
                connection.request("POST", request.selector, request.data, dict(request.header_items()))
                response = connection.getresponse()
            else:
                response = urllib.request.urlopen(request, timeout=30)
            with response:
                headers = time.monotonic()
                row["headers_ms"] = (headers - start) * 1000
                row["host_request_id"] = response.headers.get("x-devdesk-request-id")
                row["server_timing"] = response.headers.get("server-timing")
                body = response.read()
                received = time.monotonic()
                row["body_ms"] = (received - headers) * 1000
                row["bytes"] = len(body)
                if response.status != 200:
                    raise ValueError(f"RPC HTTP {response.status}")
                value = json.loads(body)
                row["decode_ms"] = (time.monotonic() - received) * 1000
                return value
        except Exception:
            if connection is not None:
                connection.close()
            raise


def frontend_methods(mix):
    methods=['query.execution_workspace','query.workflow_progress','query.workflow_instance','query.history','query.tool_calls','query.workspace','query.workflow_management_summary','query.orchestration','query.workflow_driver']
    workspace = {"query.workspace", "query.execution_workspace"}
    if mix == "mixed":
        return methods
    return [m for m in methods if (m in workspace) == (mix == "workspace")]


def stats(values):
    values = sorted(values)
    def p(f):
        return values[max(0, math.ceil(len(values) * f) - 1)] if values else None
    return {"count": len(values), "p50_ms": p(.5), "p95_ms": p(.95), "p99_ms": p(.99), "max_ms": values[-1] if values else None}


def renew_at(total):
    """Remaining steps at which a chain's replacement starts: the two overlap until it ends.

    Four, not fewer: an idle Host finishes a step in about 0.2 s, and the last three
    of twenty can be over before the replacement is selected.
    """
    return max(4, total // 32)


def dispatch_latency(project_databases, start_ms, end_ms, outstanding=None, unknown=None):
    rows=[]
    for database in project_databases.values():
        with closing(sqlite3.connect(database.as_uri()+'?mode=ro',uri=True)) as connection:
            connection.execute('BEGIN')
            accepts={}
            for body,created in connection.execute("SELECT data,created_at FROM governance_records WHERE type='workflow_decision'"):
                decision=json.loads(body)
                if decision.get('operation') == 'accept':
                    key = decision.get('execution_id')
                    # Repeated acceptance is ambiguous, even if the times match.
                    accepts[key] = None if key in accepts else created
            for identity,body,created in connection.execute("SELECT id,data,created_at FROM governance_records WHERE type='workflow_instance'"):
                instance=json.loads(body)
                source=connection.execute("SELECT data FROM source_definitions WHERE type='workflow' AND reference=?",(instance['workflow_ref'],)).fetchone()
                if source is None:continue
                definitions={s['key']:s for s in json.loads(source[0])['steps']}
                steps={s['step']:s for s in instance['steps']}
                for key,step in steps.items():
                    started=step.get('started')
                    dependencies=definitions[key].get('dependencies',[])
                    # These benchmark graphs are fixed serial control/Docker
                    # chains with no Human/conditional/business-input gates.
                    if not dependencies:
                        continue
                    stamps = [accepts.get(steps[d]['id']) for d in dependencies]
                    if None in stamps:
                        # Never-started steps with unsatisfied dependencies are
                        # ordinary blocked work, not censored ready samples.
                        if unknown is not None and started is not None and start_ms <= started <= end_ms:
                            unknown.append(dict(project=database.parent.name, instance=identity,
                                                execution=step['id'], reason='missing_or_repeated_accept'))
                        continue
                    ready=max(stamps)
                    if started is None or started > end_ms:
                        if outstanding is not None and ready <= end_ms:
                            outstanding.append(dict(project=database.parent.name, instance=identity,
                                                    execution=step['id'], age_ms=end_ms-ready))
                        continue
                    if started < start_ms:
                        continue
                    rows.append({'project':database.parent.name,'instance':identity,'execution':step['id'],'dependency_accept_field_ms':ready,'started_field_ms':started,'ms':started-ready})
    return rows


def validate_stopped_fixture(dataset, fixture, real_runtime):
    result={'databases':[],'errors':[],'running_containers':[],'boundary':'After private Host shutdown; read-only integrity, registered Artifact hashes and writer/worker checks. No state repair or checkpoint command.'}
    for database in sorted(dataset.rglob('*.sqlite3')):
        item={'database':str(database.relative_to(dataset)),'wal_bytes_after_shutdown':Path(str(database)+'-wal').stat().st_size if Path(str(database)+'-wal').exists() else 0}
        try:
            with sqlite3.connect(database.as_uri()+'?mode=ro',uri=True,timeout=5) as connection:
                item['quick_check']=[row[0] for row in connection.execute('PRAGMA quick_check')]
                item['foreign_key_errors']=connection.execute('PRAGMA foreign_key_check').fetchall()
                tables={row[0] for row in connection.execute("SELECT name FROM sqlite_master WHERE type='table'")}
                if 'executions' in tables:item['unrevoked_writers']=connection.execute('SELECT count(*) FROM executions WHERE writer_revoked=0').fetchone()[0]
                if 'orchestration_leases' in tables:item['retained_leases']=connection.execute('SELECT id,epoch,expires_at FROM orchestration_leases').fetchall()
                checked=0
                if 'artifacts' in tables:
                    for identity,relative,digest in connection.execute('SELECT id,relative_path,sha256 FROM artifacts'):
                        path=database.parent/relative
                        if not path.is_file() or not path.resolve().is_relative_to(database.parent.resolve()) or hashlib.sha256(path.read_bytes()).hexdigest()!=digest:
                            result['errors'].append({'artifact_integrity':identity,'database':item['database']})
                        checked+=1
                item['registered_artifacts_checked']=checked
                if item['quick_check']!=['ok'] or item['foreign_key_errors'] or item.get('unrevoked_writers',0):result['errors'].append({'database_integrity_or_writer':item})
        except Exception as error:
            item['error']=repr(error);result['errors'].append({'database_observation':item})
        result['databases'].append(item)
    if real_runtime and fixture:
        for project in sorted({root['project_id'] for root in fixture['roots']}):
            try:
                process=subprocess.run(['docker','ps','-q','--filter','label=devdesk.project='+project],capture_output=True,text=True,timeout=10,check=True)
                result['running_containers'].extend(process.stdout.split())
            except Exception as error:result['errors'].append({'docker_cleanup_observation':repr(error),'project':project})
        if result['running_containers']:result['errors'].append({'running_containers_after_shutdown':result['running_containers']})
    return result


def storage_trace(output, rpc_rows, browser):
    if browser:
        samples = output / "browser-rpc.jsonl"
        if not samples.is_file():
            return {}
        with samples.open() as stream:
            rpc_rows = [row for line in stream if (row := json.loads(line))["phase"] == "load"]
    else:
        rpc_rows = [row for row in rpc_rows if row["label"] in {"read", "write"}]
    requests = {str(row.get("host_request_id")): row for row in rpc_rows
                if row.get("host_request_id") is not None}
    crates = Path(__file__).resolve().parents[2] / "crates"
    inventories = [crates / name / "src/rpc_contracts.json" for name in ("spi", "engineering")]
    read_methods = {
        entry["method"]
        for inventory in inventories
        for entry in json.loads(inventory.read_text())["entries"]
        if entry["access"] == "read"
    }
    spans = ["sqlite.pool_wait", "sqlite.read_pool_wait", "sqlite.submit_pool_wait",
             "sqlite.connection_budget_wait", "sqlite.busy_wait", "sqlite.budget_sleep",
             "sqlite.queue", "sqlite.evict_idle", "sqlite.open", "sqlite.first_sql",
             "sqlite.configure", "sqlite.mount", "sqlite.statement", "sqlite.read_retry",
             "facts.clock", "facts.project", "facts.writers", "workspace.directory_overlay",
             "workspace.configuration_version",
             "resource.sql_transaction", "sqlite.table_read_decode"]
    rpc_stages = ("rpc.pre_worker", "rpc.blocking_wait", "rpc.admission", "rpc.dispatch", "rpc.serialize",
                  "catalog.read", "catalog.build", "catalog.join", "display.exact_source", "display.source_labels")
    method_times = defaultdict(lambda: defaultdict(list))
    catalog_counts = defaultdict(lambda: defaultdict(int))
    times = defaultdict(list)
    busy_reasons = defaultdict(int)
    locks = defaultdict(int)
    codes = defaultdict(int)
    lifecycle = defaultdict(int)
    peaks = defaultdict(int)
    first_codes = defaultdict(int)
    failed_methods = defaultdict(int)
    seen = set()
    matched = 0
    checkout_calls = 0
    checkout_bounds = None
    checkout_buckets = []
    with (output / "server.log").open() as stream:
        for line in stream:
            if not line.startswith("{"):
                continue
            try:
                trace = json.loads(line)
            except json.JSONDecodeError:
                continue
            request_id = str(trace.get("request_id"))
            row = requests.get(request_id)
            if row is None or request_id in seen or not trace.get("method"):
                continue
            seen.add(request_id)
            matched += 1
            if trace.get("error_code") == "storage_busy":
                error = row.get("error")
                reason = error.get("message") if isinstance(error, dict) else None
                busy_reasons[reason or "unavailable"] += 1
            kind = "read" if trace["method"] in read_methods else "write"
            observed = trace.get("measurement", {})
            counters = observed.get("counters", {})
            for key in ("reused", "opened", "closed", "evicted", "last_close", "budget_queued", "candidates", "stale_candidate", "owner_pool_hit"):
                lifecycle[key] += counters.get("sqlite." + key, 0)
            for key in ("lane_depth", "budget_depth", "permits"):
                if "sqlite." + key in counters:
                    peaks[key] = max(peaks[key], counters["sqlite." + key])
            error = row.get("error") or {}
            message = str(error.get("message", "") if isinstance(error, dict) else error).lower()
            native = [e for e in observed.get("sqlite_errors", []) if e.get("primary") in (5, 6)]
            retried = counters.get("sqlite.read_retry", 0)
            final = counters.get("sqlite.read_lock_final", 0)
            # A budget timeout or a recovered busy callback alone is not a lock failure.
            text_lock = any(m in message for m in ("database is locked", "database table is locked",
                                                    "database schema is locked", "database is busy"))
            if retried:
                locks["retried_requests"] += 1
                if not error and not trace.get("error_code"):
                    locks["retry_success"] += 1
            if native or text_lock or final:
                locks["affected_requests"] += 1
                first_codes[str(native[0].get("extended", "unknown")) if native else "unknown"] += 1
            if text_lock or (final and (error or trace.get("error_code"))):
                locks["failed_requests"] += 1
                failed_methods[trace["method"]] += 1
                locks[kind + "_failures"] += 1
                codes[str(native[-1].get("extended", "unknown")) if native else "unknown"] += 1
            histogram = observed.get("read_pool_checkout_histogram")
            if histogram:
                if checkout_bounds is None:
                    checkout_bounds = histogram["bounds_ms"]
                    checkout_buckets = [0] * len(histogram["counts"])
                if checkout_bounds != histogram["bounds_ms"]:
                    raise ValueError("Read pool histogram changed within one build")
                checkout_buckets = [a + b for a, b in zip(checkout_buckets, histogram["counts"])]
            measurement = observed.get("spans", {})
            method = trace["method"]
            durations = method_times[method]
            if isinstance(trace.get("request_ms"), (float, int)) and isinstance(row.get("ms"), (float, int)):
                durations["request"].append(trace["request_ms"])
                durations["round_trip_minus_host"].append(row["ms"] - trace["request_ms"])
            for stage in rpc_stages:
                if stage in measurement:
                    durations[stage].append(measurement[stage]["total_ms"])
            for key, counter in counters.items():
                if key.startswith(("catalog.", "display.")):
                    if key.endswith("_bytes"):
                        catalog_counts[method][key] = max(catalog_counts[method][key], counter)
                    else:
                        catalog_counts[method][key] += counter
            for stage in ("catalog.build", "catalog.cache_hit"):
                catalog_counts[method][stage] += measurement.get(stage, {}).get("calls", 0)
            checkout_calls += measurement.get("sqlite.pool_wait", {}).get("calls", 0)
            for stage in spans:
                if stage in measurement:
                    times[(kind, stage)].append(measurement[stage]["total_ms"])
    checkout_count = sum(checkout_buckets)
    cumulative = 0
    upper_p95 = None
    if checkout_count and checkout_bounds:
        for bound, count in zip(checkout_bounds, checkout_buckets):
            cumulative += count
            if cumulative >= math.ceil(checkout_count * 0.95):
                upper_p95 = bound
                break
    counts = lifecycle["opened"] + lifecycle["reused"]
    return {
        "trace_coverage": matched / len(requests) if requests else None,
        "opens_per_10000_matched": lifecycle["opened"] * 10000 / matched if counts and matched else None,
        "closes_per_10000_matched": lifecycle["closed"] * 10000 / matched if counts and matched else None,
        "reuse_share": lifecycle["reused"] / counts if counts else None,
        "matched_offered_requests": matched, "offered_request_ids_with_responses": len(requests),
        "read_pool_checkouts": {
            "count": checkout_count, "p95_upper_bound_ms": upper_p95,
            "bounds_ms": checkout_bounds, "counts": checkout_buckets,
        },
        "observed_checkouts": checkout_calls, "storage_busy": sum(busy_reasons.values()),
        "storage_busy_reasons": dict(busy_reasons),
        "sqlite_locks": {**locks, "final_extended": dict(codes)},
        "first_lock_extended": dict(first_codes),
        "lock_failures_by_method": dict(failed_methods),
        "connection_counts": dict(lifecycle),
        "observed_connection_peaks": dict(peaks),
        "catalog_by_method": dict(catalog_counts),
        "rpc_by_method": {method: {name: stats(samples) for name, samples in stages.items()}
                          for method, stages in method_times.items()},
        "per_request_stage_totals": {
            kind: {stage: stats(times[kind, stage]) for stage in spans}
            for kind in ["read", "write"]
        },
    }


def checkpoint_after_load(dataset):
    """Measure one passive checkpoint after the workload window on its private databases."""
    observations = []
    for database in sorted(dataset.rglob("*.sqlite3")):
        started = time.monotonic()
        wal = database.with_name(database.name + "-wal")
        bytes_before = wal.stat().st_size if wal.exists() else 0
        with sqlite3.connect(database.as_uri() + "?mode=rw", uri=True, timeout=0.1) as connection:
            busy, log_frames, checkpointed = connection.execute(
                "PRAGMA wal_checkpoint(PASSIVE)"
            ).fetchone()
        observations.append({
            "database": str(database.relative_to(dataset)),
            "busy": busy,
            "log_frames": log_frames,
            "checkpointed_frames": checkpointed,
            "wal_bytes_before": bytes_before,
            "ms": (time.monotonic() - started) * 1000,
        })
    return observations


def scheduling_shape(projects, active=None, roots=None, hot=False):
    if hot and (active is not None or roots is not None):
        raise ValueError('Do not mix --hot-project with explicit root counts')
    active = (1 if hot else min(2, projects)) if active is None else active
    roots = (4 if hot else 2) if roots is None else roots
    if projects not in (1, 2, 10, 50, 100) or not 1 <= active <= projects or roots not in (1, 2, 4):
        raise ValueError('Invalid project / active project / root combination')
    return active, roots


def validate_shape(fixture, projects, active, roots):
    opened = fixture['projects']
    counts = defaultdict(int)
    for item in fixture['roots']:
        counts[item['project_id']] += 1
    if (len(set(opened)) != projects or len(opened) != projects or
            counts != {project: roots for project in opened[:active]} or
            len({item['id'] for item in fixture['roots']}) != active * roots):
        raise RuntimeError('Fixture does not match requested active projects and independent roots')


def supply_gaps(intervals, slots, start_ms, end_ms):
    # One extra replacement on a busy slot cannot cover a missing sibling.
    missing = []
    for slot in range(slots):
        cursor = start_ms
        rows = sorted((row for row in intervals if row['slot'] == slot), key=lambda r: r['start_ms'])
        for row in rows:
            if cursor < row['start_ms']:
                missing.append({'slot': slot, 'start_ms': cursor, 'end_ms': row['start_ms']})
            cursor = max(cursor, row['end_ms'])
        if cursor < end_ms:
            missing.append({'slot': slot, 'start_ms': cursor, 'end_ms': end_ms})
    return missing


def pending_root_supply(project_databases, slot_roots, start_ms, end_ms):
    intervals=[];missing=[]
    slots={(root["project_id"], root["id"]): n for n, group in enumerate(slot_roots) for root in group}
    projects={root['project_id']for roots in slot_roots for root in roots}
    for project in projects:
        roots=[root for group in slot_roots for root in group if root['project_id']==project]
        with sqlite3.connect(project_databases[project].as_uri()+'?mode=ro',uri=True) as connection:
            connection.execute('BEGIN')
            for root in roots:
                selected=connection.execute("SELECT time FROM events WHERE kind='workflow.driver.select' AND target=? ORDER BY id LIMIT 1",(root['id'],)).fetchone()
                saved=connection.execute("SELECT data FROM governance_records WHERE type='workflow_instance' AND id=?",(root['id'],)).fetchone()
                if not selected or not saved:
                    missing.append(root);continue
                steps=json.loads(saved[0])['steps']
                last=connection.execute("SELECT created_at FROM governance_records WHERE type='workflow_decision' AND json_extract(data,'$.operation')='accept' AND json_extract(data,'$.execution_id')=? ORDER BY rowid LIMIT 1",(steps[-1]['id'],)).fetchone()
                began=max(start_ms,selected[0]);ended=min(end_ms,last[0] if last else end_ms)
                if began<ended:intervals.append({'slot':slots[(project,root['id'])],'project_id':project,'root_id':root['id'],'selected_field_ms':selected[0],'last_step_accept_field_ms':last[0]if last else None,'start_ms':began,'end_ms':ended})
    points=defaultdict(int);points[start_ms]=0;points[end_ms]=0
    for row in intervals:points[row['start_ms']]+=1;points[row['end_ms']]-=1
    timeline=sorted(points);count=0;minimum=None;gaps=[]
    for at,following in zip(timeline,timeline[1:]):
        count+=points[at]
        if following<=at:continue
        minimum=count if minimum is None else min(minimum,count)
        if count<4:gaps.append({'start_ms':at,'end_ms':following,'pending_roots':count})
    return {'target_roots':len(slot_roots),'below_target_intervals':supply_gaps(intervals,len(slot_roots),start_ms,end_ms),'minimum_pending_roots':minimum,'intervals':intervals,'below_four_intervals':gaps,'unobserved_roots':missing,'scope':'Fixed serial benchmark graphs only: driver-select Event.time through last-step accept.created_at, clipped to the offered window. Both are pre-COMMIT fields, not exact readiness timestamps. A pending root alone does not prove execution; completion counters and actual Docker receipts are checked separately.'}


def run(args):
    args.output.mkdir(parents=True, exist_ok=False)
    output = args.output.resolve()
    tooling = {}
    for name in ['joint_frontends.py','scheduling_evidence.py','joint_browser.mjs','joint_schedule.mjs']:
        source=Path(__file__).with_name(name)
        tooling[name]=hashlib.sha256(source.read_bytes()).hexdigest()
        shutil.copy2(source,output/name)
    (output/'invocation.json').write_text(json.dumps({'arguments':{key:str(value) if isinstance(value,Path) else value for key,value in vars(args).items()},'tooling_sha256':tooling},indent=2))
    dataset = output / 'dataset'
    dataset.mkdir()
    (output / '.active-frontends-fixture').touch()
    binary = output / 'host-tests'
    shutil.copy2(args.test_binary, binary)
    binary.chmod(0o700)
    environment = {**os.environ, 'DEVDESK_ACTIVE_FRONTEND_DATASET': str(dataset),
                   'DEVDESK_PERFORMANCE_HISTORY_SCALE': str(args.scale), 'DEVDESK_PERFORMANCE_PROJECTS': str(args.projects),
                   'DEVDESK_PERFORMANCE_STEPS': str(args.steps)}
    environment.pop("DEVDESK_PERFORMANCE_HOT_PROJECT", None)
    environment.update(DEVDESK_PERFORMANCE_ACTIVE_PROJECTS=str(args.active_projects),
                       DEVDESK_PERFORMANCE_ROOTS_PER_PROJECT=str(args.roots_per_project))
    if args.exchange:
        args.exchange.mkdir(mode=0o700)
    if args.browser:
        if not (args.web_dir/'index.html').is_file():raise ValueError('Build web core or supply --web-dir')
        if not args.package.is_file():raise ValueError('Build a full software Web ZIP or supply --package')
        environment['DEVDESK_PERFORMANCE_PACKAGE']=str(args.package.resolve())
        environment['DEVDESK_PERFORMANCE_WEB_DIR']=str(args.web_dir.resolve())
    if args.real_runtime:
        if not args.host_binary or not args.test_image: raise ValueError('Actual runtime needs a production Host and pinned test image')
        environment.update(DEVDESK_PERFORMANCE_REAL_RUNTIME='1',DEVDESK_PERFORMANCE_TEST_IMAGE=args.test_image)
    if args.hot_project: environment['DEVDESK_PERFORMANCE_HOT_PROJECT']='1'
    environment.pop('DEVDESK_ACCESS_TOKEN', None)
    if args.trace: environment['DEVDESK_PERF_LOG']='1'
    rows, samples, failures, streams, reconnects, sse_threads = [], [], [], [], [], []
    stream_renewals, stream_renewals_lock = {}, threading.Lock()
    rpc_log_lock=threading.Lock()
    def record_rpc(row):
        encoded=json.dumps(row)+'\n'
        with rpc_log_lock:
            rows.append(row)
            with (output/'rpc.jsonl').open('a') as stream:stream.write(encoded)
    event_lock=threading.Lock()
    event_sink=gzip.open(output/'events.jsonl.gz','wt',compresslevel=1)
    event_counts={'all':0,'timed':0,'max_ms':None,'negative_clock_samples':0,'overflow_samples':0}
    event_hist={}
    def record_event(event):
        encoded=json.dumps(event)+'\n'
        with event_lock:
            if stop.is_set():return
            event_sink.write(encoded)
            event_counts['all']+=1
            if 'commit_field_to_receive_ms' in event:
                delay=event['commit_field_to_receive_ms']
                event_counts['timed']+=1
                event_counts['max_ms']=max(event_counts['max_ms'] or delay,delay)
                if delay<0:event_counts['negative_clock_samples']+=1
                if delay>60000:event_counts['overflow_samples']+=1
                bucket=max(-1,min(60000,math.ceil(delay)))
                event_hist[bucket]=event_hist.get(bucket,0)+1
    def event_stats():
        with event_lock: counts=event_counts.copy();hist=sorted(event_hist.items())
        def percentile(q):
            target=math.ceil(counts['timed']*q);seen=0
            for bucket,count in hist:
                seen+=count
                if seen>=target:return bucket
            return None
        return {**counts,'p50_ms':percentile(.5),'p95_ms':percentile(.95),'p99_ms':percentile(.99),'histogram_resolution_ms':1,'histogram_overflow_ms':60000,'raw':'events.jsonl.gz'}
    stop = threading.Event()
    renew_stop = threading.Event()
    log = (output / 'server.log').open('w')
    if args.seed_cache:
        if args.real_runtime or args.browser:
            raise ValueError("Seed reuse only supports private W1 protocol runs")
        seed = args.seed_cache.resolve()
        spec = {"scale": args.scale, "projects": args.projects, "hot": args.hot_project, "steps": args.steps}
        if (args.active_projects, args.roots_per_project) != scheduling_shape(args.projects, hot=args.hot_project):
            spec.update(active=args.active_projects, roots=args.roots_per_project)
        if seed.exists():
            if not (seed/'.active-frontends-fixture').is_file() or seed.stat().st_mode & 0o077:
                raise ValueError('Expected a private W1 fixture')
            if json.loads((seed/'spec.json').read_text()) != spec:
                raise ValueError('Mismatched W1 seed')
        else:
            cache = seed
            seed = cache.with_name(cache.name + '.building-' + uuid.uuid4().hex)
            seed.mkdir(parents=True, mode=0o700)
            (seed/'.active-frontends-fixture').touch()
            (seed/'dataset').mkdir()
            with (seed/'seed.log').open('w') as log_file:
                subprocess.run([str(binary), 'active_frontend_performance::active_frontend_server',
                                '--exact', '--ignored', '--nocapture'], check=True, timeout=SEED_SECONDS,
                               stdout=log_file, stderr=log_file, env={**environment,
                               'DEVDESK_PERFORMANCE_PREPARE_ONLY':'1',
                               'DEVDESK_ACTIVE_FRONTEND_DATASET':str(seed/'dataset')})
            (seed/'spec.json').write_text(json.dumps(spec))
            seed.rename(cache)
            seed = cache
        shutil.copytree(seed/'dataset', dataset, dirs_exist_ok=True)
        shutil.copy2(seed/'performance-seed.json', output/'performance-seed.json')
        environment['DEVDESK_PERFORMANCE_OPEN_SEED']='1'
    elif args.scale or args.real_runtime:
        with (output / 'seed.log').open('w') as seed_log:
            seed_result = subprocess.run([str(binary), 'active_frontend_performance::active_frontend_server', '--exact', '--ignored', '--nocapture'], env={**environment, 'DEVDESK_PERFORMANCE_PREPARE_ONLY':'1'}, stdout=seed_log, stderr=seed_log, timeout=SEED_SECONDS)
        if seed_result.returncode: raise RuntimeError('Dataset factory failed; retained seed.log')
        environment['DEVDESK_PERFORMANCE_OPEN_SEED']='1'
    command=[str(binary), 'active_frontend_performance::active_frontend_server', '--exact', '--ignored', '--nocapture']
    if args.real_runtime:
        production=output/'devdesk-host';shutil.copy2(args.host_binary,production);command=[str(production),'--data',str(dataset),'--port','0']+(['--web-dir',str(args.web_dir.resolve())] if args.browser else [])
    environment["DEVDESK_PERFORMANCE_REVERSE_OPEN"] = "1" if args.reverse_open else "0"
    server = subprocess.Popen(command, env=environment, stdout=subprocess.PIPE, stderr=log)
    try:
        pending, fixture = '', None
        deadline = time.monotonic() + 600
        while time.monotonic() < deadline and server.poll() is None:
            if not select.select([server.stdout], [], [], .1)[0]:
                continue
            chunk = os.read(server.stdout.fileno(), 65536).decode()
            log.write(chunk); log.flush(); pending += chunk
            while '\n' in pending:
                line, pending = pending.split('\n', 1)
                if line.startswith('ACTIVE_FRONTEND_FIXTURE='):
                    fixture = json.loads(line.split('=', 1)[1]); break
                if args.real_runtime and line.startswith('http://'):
                    fixture=json.loads((output/'performance-seed.json').read_text());fixture['origin']=line.strip();break
            if fixture:
                break
        if not fixture:
            raise RuntimeError('Fixture did not initialize; retained server.log')
        validate_shape(fixture, args.projects, args.active_projects, args.roots_per_project)
        database_candidates = defaultdict(list)
        for path in dataset.rglob("project.sqlite3"):
            if path.parent.parent.name == "projects":
                database_candidates[path.parent.name].append(path)
        project_databases = {}
        for project in fixture["projects"]:
            matches = database_candidates[project]
            if len(matches) != 1:
                raise RuntimeError(f"Expected one database for fixture project {project}: {matches}")
            project_databases[project] = matches[0]
        (output / 'fixture.json').write_text(json.dumps(fixture, indent=2))
        origin = fixture['origin']
        session = urllib.request.Request(
            origin + "/session", data=session_body(origin), headers={"Content-Type": "application/json"}
        )
        with urllib.request.urlopen(session, timeout=30) as response:
            cookie = response.headers['Set-Cookie'].split(';', 1)[0]
        transport = RpcTransport(args.keep_alive)
        domain_epoch = None
        def rpc(method, params, label='observe', client=-1, scheduled=None, expected_errors=()):
            params={key:value for key,value in params.items() if key!='write_owner_id'}
            if domain_epoch is not None and 'project_id' in params:
                params['domain_epoch'] = domain_epoch
            if method in ['query.workflow_progress','query.workflow_instance','query.workflow_management_summary','query.workflow_driver']:
                params.pop('feature_id',None)
            sent = time.monotonic()
            scheduled = sent if scheduled is None else scheduled
            row = {'method':method, 'label':label, 'client':client, 'project_id':params.get('project_id'), 'scheduled':scheduled, 'sent':sent, 'generator_queue_ms':(sent-scheduled)*1000}
            try:
                request = urllib.request.Request(origin+'/rpc', json.dumps({'jsonrpc':'2.0','id':str(uuid.uuid4()),'method':method,'params':params}).encode(), {'Cookie':cookie,'Content-Type':'application/json'})
                value = transport.exchange(request, row)
                row['error'] = value.get('error')
                row['expected_error'] = bool(row['error'] and row['error'].get('data',{}).get('code') in expected_errors)
                if row['error'] and not row['expected_error']:
                    failures.append(row)
                return value.get('result')
            except Exception as error:
                row['exception'] = repr(error); failures.append(row)
                return None
            finally:
                row['done']=time.monotonic(); row['ms']=(row['done']-sent)*1000; row['scheduled_ms']=(row['done']-scheduled)*1000
                record_rpc(row)
        if args.real_runtime or args.browser:
            domain = rpc('query.domain.active', {'domain_id': 'software-development'}, 'setup')
            if not domain or not isinstance(domain.get('epoch'), int) or not domain.get('active'):
                raise RuntimeError('The fixture software-development domain is not active')
            domain_epoch = domain['epoch']
            fixture['epoch']=domain_epoch
            (output/'fixture.json').write_text(json.dumps(fixture,indent=2))
            (output/'domain.json').write_text(json.dumps(domain, indent=2))
        if len(fixture['projects'])>2:
            # D2 has ten historical projects, while only two need to run the
            # four continuing work slots. Frontends must nevertheless read and
            # write all ten projects. Extra Drafts are created through ordinary
            # commands before sampling; no workflow or model is started.
            setup_started=time.monotonic()
            frontend_roots=[]
            for project in fixture['projects']:
                active=next((root for root in fixture['roots'] if root['project_id']==project),None)
                if active:
                    frontend_roots.append(active.copy())
                else:
                    database=project_databases[project]
                    with sqlite3.connect(database.as_uri()+'?mode=ro',uri=True) as connection:
                        row=connection.execute("SELECT id,json_extract(data,'$.owner_id') FROM governance_records WHERE type='workflow_instance' AND json_extract(data,'$.parent_execution_id') IS NULL ORDER BY rowid DESC LIMIT 1").fetchone()
                    if row is None:raise RuntimeError('D2 project lacks a real frozen workflow to observe')
                    frontend_roots.append({'project_id':project,'id':row[0],'feature_id':row[1]})
            independent=[context for batch in zip(*fixture.get('d2_contexts', []), strict=True) for context in batch]
            prepared_targets=bool(independent)
            for n in range(0 if prepared_targets else 100):
                project=fixture['projects'][n%len(fixture['projects'])]
                feature=rpc('feature.create',{'project_id':project,'command_id':str(uuid.uuid4()),'payload':{'project_id':project,'title':f'D2 independent frontend {n}','initial_requirement':'Performance context only; no workflow or model may start','start_workflow':False}},'setup',n)
                if not feature:raise RuntimeError('D2 independent frontend Feature creation failed')
                detail=rpc('query.workspace',{'project_id':project,'feature_id':feature['id']},'setup',n)
                if not detail:raise RuntimeError('D2 frontend context query failed')
                context=next(row for row in detail['detail']['contexts'] if row['owner_id']==feature['id'])
                independent.append({'project_id':project,'owner_id':feature['id'],'id':context['id'],'revision':context['revision']})
            fixture['original_contexts']=fixture['contexts']
            fixture['contexts']=independent
            fixture['frontend_roots']=frontend_roots
            (output/'fixture.json').write_text(json.dumps(fixture,indent=2))
            (output/'frontend-scope-setup.json').write_text(json.dumps({'seconds':time.monotonic()-setup_started,'write_targets_prepared_offline':prepared_targets,'write_targets_by_project':{project:sum(c['project_id']==project for c in independent)for project in fixture['projects']},'read_targets':frontend_roots,'scope':'Prepared editable contexts before the offered window. Continuing roots follow the requested active subset; dormant frozen workflows in other projects are observed without fabricating execution.'},indent=2))
        completed_by_root = {}
        if args.exchange:
            publish(args.exchange, fixture, args.load_origin)
        slot_roots = [[root.copy()] for root in fixture['roots']]
        retired = set()
        progress_lock=threading.Lock()
        def record_progress(root,value):
            with progress_lock, (output/'workflow-progress.jsonl').open('a') as stream:
                stream.write(json.dumps({'time':time.monotonic(),'project_id':root['project_id'],'id':root['id'],'status':value['record']['data']['status'],'counts':value['counts']})+'\n')
        def progress():
            values = []
            for roots in slot_roots:
                last = None
                for root in roots.copy():
                    if root['id'] in retired: continue
                    value = rpc('query.workflow_progress', root)
                    if value is None: raise RuntimeError('Workflow progress unavailable')
                    record_progress(root,value)
                    completed_by_root[root['id']] = value['counts']['completed']
                    if value['record']['data']['status'] == 'completed': retired.add(root['id'])
                    last = value
                if last is None: raise RuntimeError('No active logical workflow slot')
                last['counts']['completed'] = sum(completed_by_root.get(root['id'],0) for root in roots)
                values.append(last)
            return values
        def renew():
            # Only the deterministic Rust-driver fixture is replenished, from the
            # workflows it started and left undriven. This never controls a native
            # PM or writes fabricated terminal facts.
            queued=list(fixture.get('queued_roots',[]))
            # A fast Host ends the last four of twenty steps within 0.2 s.
            while not renew_stop.wait(.05):
                try:
                    for slot, root in enumerate(fixture['roots'].copy()):
                        value=rpc('query.workflow_progress',root,'renew_observe')
                        if value is None: raise RuntimeError('Renewal observation failed')
                        record_progress(root,value)
                        completed_by_root[root['id']]=value['counts']['completed']
                        if value['counts']['total']-value['counts']['completed']>renew_at(value['counts']['total']): continue
                        project=root['project_id']
                        spare=next((item for item in queued if item['project_id']==project),None)
                        if spare is None: raise RuntimeError('No undriven workflow left; use a larger --scale')
                        queued=[item for item in queued if item is not spare]
                        header=rpc('query.workflow_management_summary',{'project_id':project,'id':spare['id']},'renew_observe')['record']
                        selected=rpc('workflow.driver.select',{'project_id':project,'command_id':str(uuid.uuid4()),'target':spare['id'],'expected_revision':header['revision'],'payload':{'mode':'rust','expected_driver_epoch':0,'plan_revision_id':header['data']['active_plan_revision_id'],'control_version':header['data']['control_version']}},'renew')
                        if selected is None: raise RuntimeError('Fixture renewal failed: workflow.driver.select')
                        next_root={**spare,'write_owner_id':root['write_owner_id']}
                        fixture['roots'][slot]=next_root
                        for index,target in enumerate(fixture.get('frontend_roots',[])):
                            if target['id']==root['id']:fixture['frontend_roots'][index]=next_root.copy()
                        slot_roots[slot].append(next_root)
                        temporary=output/'fixture-next.json';temporary.write_text(json.dumps(fixture));temporary.replace(output/'fixture.json')
                        if args.exchange:
                            publish(args.exchange, fixture, args.load_origin)
                        with (output/'renewals.jsonl').open('a') as stream:stream.write(json.dumps({'time':time.monotonic(),'slot':slot,'old':root,'new':next_root})+'\n')
                except Exception as error:
                    failures.append({'renewal_error':repr(error)});return
        # Renew from here on: short chains can drain during the setup below.
        renewal_thread=threading.Thread(target=renew,daemon=True) if args.renew else None
        if renewal_thread: renewal_thread.start()
        reconnect_clients = (args.reconnecting_clients or args.clients) if args.sse_reconnect else 0

        def sse(client):
            project = fixture["contexts"][client]["project_id"]
            cursor = None
            cycles = 0
            try:
                while not stop.is_set():
                    headers = {"Cookie": cookie}
                    if cursor:
                        headers["Last-Event-ID"] = cursor
                    began = time.monotonic()
                    query = {
                        "project_id": project, "tail": "true",
                        "configuration": str(args.sse_configuration).lower(),
                    }
                    if domain_epoch is not None:
                        query["domain_epoch"] = domain_epoch
                    url = origin + "/events?" + urllib.parse.urlencode(query)
                    request = urllib.request.Request(url, headers=headers)
                    reconnect_next = False
                    opened = time.monotonic()
                    # Keep idle streams open across the Host's 15-second keepalive.
                    with urllib.request.urlopen(request, timeout=30) as response:
                        streams.append(response)
                        reconnect = {
                            "client": client, "cycle": cycles, "resume_cursor": cursor,
                            "connected_ms": (time.monotonic() - began) * 1000,
                        } if cycles else None
                        pending_id = None
                        until = time.monotonic() + 10
                        while not stop.is_set():
                            line = response.readline().decode()
                            if not line:
                                break
                            if line.startswith("id:"):
                                pending_id = line[3:].strip()
                                if not pending_id.startswith(project + ":"):
                                    failures.append({"client": client, "foreign_event": pending_id})
                            elif line.startswith("data:"):
                                value = json.loads(line[5:].strip())
                                event = {"client": client, "time": time.monotonic(),
                                         "id": pending_id, "kind": value.get("kind")}
                                if isinstance(value.get("time"), (int, float)):
                                    event["commit_field_to_receive_ms"] = time.time() * 1000 - value["time"]
                                record_event(event)
                                if reconnect is not None:
                                    reconnect["first_event_ms"] = (time.monotonic() - began) * 1000
                                    roots = fixture.get("frontend_roots", fixture["roots"])
                                    root = next(target for target in roots if target["project_id"] == project)
                                    result = rpc("query.workflow_progress", root, "reconnect_verify", client)
                                    reconnect["state_read_ms"] = (time.monotonic() - began) * 1000
                                    if not result or result["record"]["id"] != root["id"]:
                                        failures.append({"client": client, "reconnect_state_unavailable": cycles})
                                    reconnects.append(reconnect)
                                    reconnect = None
                            elif not line.strip():
                                if pending_id:
                                    cursor = pending_id
                                pending_id = None
                                if client < reconnect_clients and cycles < 10 and time.monotonic() >= until:
                                    cycles += 1
                                    reconnect_next = True
                                    break
                    if not reconnect_next and not stop.is_set() and time.monotonic() - opened >= 60:
                        # The Host ends each stream after fifteen minutes. A browser resumes from its cursor.
                        with stream_renewals_lock:
                            stream_renewals[client] = stream_renewals.get(client, 0) + 1
                        continue
                    if not reconnect_next:
                        if not stop.is_set():
                            failures.append({"client": client, "unexpected_stream_end": cycles})
                        return
            except Exception as error:
                if not stop.is_set():
                    failures.append({"client": client, "sse_error": repr(error)})

        def committed_work():
            totals={'workflow_step_updates':0,'workflow_state_commits':0,'completed_docker_tests':0,'workflow_events':0}
            for database in project_databases.values():
                with sqlite3.connect(database.as_uri()+'?mode=ro',uri=True,timeout=1) as connection:
                    connection.execute('BEGIN')
                    totals['workflow_step_updates']+=connection.execute("SELECT coalesce(sum(revision-1),0) FROM resource_versions WHERE kind='workflow_step'").fetchone()[0]
                    totals['workflow_events']+=connection.execute("SELECT count(*) FROM events WHERE kind='workflow.runtime'").fetchone()[0]
                    # WorkflowCommit emits exactly one method event in the
                    # same transaction. No-op observations return beforehand.
                    totals['workflow_state_commits']+=connection.execute("SELECT count(*) FROM events WHERE kind IN ('workflow.step.dispatch','workflow.step.accept','runtime.workflow.observe','workflow.complete')").fetchone()[0]
                    if args.real_runtime:
                        totals['completed_docker_tests'] += connection.execute("""
                            SELECT count(*)
                            FROM governance_records c JOIN source_definitions s
                                ON s.reference = json_extract(c.data, '$.request.definition.ref')
                            WHERE c.type = 'platform_call'
                                AND json_extract(c.data, '$.status') = 'succeeded'
                                AND json_extract(c.data, '$.receipt.status') = 'succeeded'
                                AND json_extract(s.data, '$.qualified_name') = 'tests.run'
                        """).fetchone()[0]
            return {'time':time.monotonic(),**totals}
        def monitor():
            while not stop.wait(1):
                process=subprocess.run(['ps','-p',str(server.pid),'-o','%cpu=,rss=,time='],capture_output=True,text=True)
                fields=process.stdout.split()
                generator=subprocess.run(['ps','-p',str(os.getpid()),'-o','%cpu=,rss=,time='],capture_output=True,text=True).stdout.split()
                wal=[]
                for f in dataset.rglob('*-wal'):
                    try:
                        wal.append(f.stat().st_size)
                    except FileNotFoundError:
                        # Closing an idle owner can remove its WAL during a sample.
                        pass
                sample={'time':time.monotonic(),'host_ps':fields,'generator_ps':generator,'max_wal_bytes':max(wal,default=0),'total_wal_bytes':sum(wal)}
                if not args.boundary_observation and len(samples)%5==0:
                    try: sample['committed_work']=committed_work()
                    except Exception as error: sample['work_observation_error']=repr(error)
                samples.append(sample)
                with (output/'resources.jsonl').open('a') as stream:stream.write(json.dumps(sample)+'\n')
        threading.Thread(target=monitor,daemon=True).start()
        def monitor_workers():
            # Read only this fixture's project-labelled containers. Docker VM
            # and generator resources are not attributed to the Host process.
            projects=sorted({root['project_id'] for root in fixture['roots']})
            while not stop.wait(5):
                observed={'time':time.monotonic(),'containers':[]}
                try:
                    ids=[]
                    for project in projects:
                        result=subprocess.run(['docker','ps','-q','--filter','label=devdesk.project='+project],capture_output=True,text=True,timeout=5,check=True)
                        ids.extend(result.stdout.split())
                    if ids:
                        result=subprocess.run(['docker','stats','--no-stream','--format','{{json .}}',*ids],capture_output=True,text=True,timeout=8,check=True)
                        observed['containers']=[json.loads(line) for line in result.stdout.splitlines() if line]
                except Exception as error:
                    observed['observation_error']=repr(error)
                with (output/'worker-resources.jsonl').open('a') as stream: stream.write(json.dumps(observed)+'\n')
        if args.real_runtime: threading.Thread(target=monitor_workers,daemon=True).start()
        if not args.browser:
            for client in range(args.clients):
                thread=threading.Thread(target=sse,args=(client,),daemon=True);sse_threads.append(thread);thread.start()
            deadline=time.monotonic()+30
            while len(streams)<args.clients and time.monotonic()<deadline: time.sleep(.05)
            if len(streams)!=args.clients: raise RuntimeError('SSE subscriptions incomplete')
        before=progress()
        if args.startup_ready_seconds:
            started = time.monotonic()
            deadline = started + args.startup_ready_seconds
            ready_steps = 3 if args.real_runtime else 1  # Current Git revision, checkpoint and first Docker test.
            while True:
                counts = [row["counts"] for row in before]
                if any(row["failed"] for row in counts):
                    raise RuntimeError("A workflow failed before the offered window")
                ready = all(ready_steps <= row["completed"] < row["total"] for row in counts)
                elapsed = time.monotonic() - started
                with (output/"startup-progress.jsonl").open("a") as stream:
                    stream.write(json.dumps({"elapsed_seconds": elapsed, "ready": ready, "counts": counts}) + "\n")
                if ready:
                    break
                if time.monotonic() >= deadline:
                    raise RuntimeError("Workflow readiness not established before the offered window")
                time.sleep(1)
                before = progress()
        work_before=committed_work()
        (output/'progress-before.json').write_text(json.dumps(before))
        start=time.monotonic()
        start_wall_ms=time.time()*1000
        scheduled_count=0
        browser_result=None
        burst_results=[]
        work_offer_end=None
        if args.browser:
            if args.exchange:
                browser_result = start_remote(args.exchange, output, [args.clients, args.seconds, args.burst_cycles, reconnect_clients])
            else:
                browser_result=subprocess.run(['node',str(Path(__file__).with_name('joint_browser.mjs')),str(output/'fixture.json'),str(output),str(args.clients),str(args.seconds),str(args.burst_cycles),str(reconnect_clients)],capture_output=True,text=True)
            (output/'browser-process.log').write_text(browser_result.stdout+'\n'+browser_result.stderr)
            if browser_result.returncode: failures.append({'browser_exit':browser_result.returncode})
            else:
                browser_summary=json.loads((output/'browser-summary.json').read_text())
                scheduled_count=browser_summary['scheduled_actions']
                reconnects.extend(json.loads(line) for line in (output/'browser-actions.jsonl').read_text().splitlines()
                                  if '"reconnect"' in line and json.loads(line).get('kind')=='reconnect' and not json.loads(line).get('error'))
                for item in reconnects:item['state_read_ms']=item['recovery_ms']
        elif args.burst_cycles:
            versions=[context.get('revision',1) for context in fixture['contexts']]
            with ThreadPoolExecutor(max_workers=128) as pool:
                def group(label, requests, expected_errors=()):
                    nonlocal scheduled_count
                    barrier=threading.Barrier(len(requests)+1)
                    scheduled=[None]
                    def issue(client,method,params):
                        barrier.wait(timeout=30)
                        return rpc(method,params,label,client,scheduled[0],expected_errors)
                    futures=[pool.submit(issue,n,*request) for n,request in enumerate(requests)]
                    scheduled_count+=len(requests)
                    scheduled[0]=time.monotonic()
                    barrier.wait(timeout=30)
                    results=[future.result() for future in futures]
                    elapsed=(time.monotonic()-scheduled[0])*1000
                    return results,elapsed
                def write_request(n,revision,command_id=None):
                    context=fixture['contexts'][n]
                    return 'context.update',{'project_id':context['project_id'],'command_id':command_id or str(uuid.uuid4()),'target':context['id'],'expected_revision':revision,'payload':{'content':f'Burst cycle {cycle}, client {n}'}}
                for cycle in range(args.burst_cycles):
                    reads,writes=[],[]
                    read_ms=write_ms=None
                    if not args.pure_competition:
                        requests=[('query.workflow_progress',fixture['roots'][n%len(fixture['roots'])]) for n in range(args.clients)]
                        reads,read_ms=group(f'burst-read-{cycle}',requests)
                        writes,write_ms=group(f'burst-write-{cycle}',[write_request(n,versions[n]) for n in range(args.clients)])
                        for n,result in enumerate(writes):
                            if result:versions[n]+=1
                    # One original resource version, distinct commands: exactly
                    # one succeeds. Replay the winning command byte for byte.
                    competing=[write_request(0,versions[0]) for _ in range(args.clients)]
                    outcomes,compete_ms=group(f'burst-compete-{cycle}',competing,('revision_conflict',))
                    winners=[n for n,result in enumerate(outcomes) if result]
                    replay_ok=False
                    if len(winners)==1:
                        winner=winners[0];versions[0]+=1
                        replay=rpc(*competing[winner],f'burst-replay-{cycle}')
                        replay_ok=replay==outcomes[winner]
                    result={'cycle':cycle,'clients':args.clients,'reads_completed':sum(r is not None for r in reads),'writes_completed':sum(r is not None for r in writes),'compete_winners':len(winners),'replay_identical':replay_ok,'read_group_ms':read_ms,'write_group_ms':write_ms,'compete_group_ms':compete_ms}
                    burst_results.append(result)
                    offered=0 if args.pure_competition else args.clients
                    if result['reads_completed']!=offered or result['writes_completed']!=offered or len(winners)!=1 or not replay_ok:failures.append({'burst_correctness':result})
                    # Read all independent revisions after each round: an HTTP
                    # success or replay cannot hide a lost/duplicate update.
                    for n,context in enumerate(fixture['contexts'][:1 if args.pure_competition else args.clients]):
                        detail=rpc('query.workflow_contexts',{'project_id':context['project_id'],'owner_id':context.get('owner_id',context['project_id']),'context_id':context['id']},'burst-verify',n)
                        if not detail or detail.get('context',{}).get('revision')!=versions[n]:failures.append({'burst_read_back':cycle,'client':n,'expected_revision':versions[n]})
            if time.monotonic()-start<args.seconds:time.sleep(args.seconds-(time.monotonic()-start))
        else:
            locks=[threading.Lock() for _ in range(max(1,args.clients))]
            versions=[context.get('revision',1)for context in fixture['contexts'][:args.clients]] if args.clients else [1]
            last_written=[None]*max(1,args.clients)
            read_count=int(args.seconds*args.read_rps) if args.clients else 0
            write_count=int(args.seconds*args.write_rps) if args.clients else 0
            tasks=sorted([(n/args.read_rps,'read',n) for n in range(read_count)]+[(n/args.write_rps,'write',n) for n in range(write_count)])
            scheduled_count=len(tasks)
            methods = frontend_methods(args.read_mix)
            (output/'offered.json').write_text(json.dumps({'started':start,'seconds':args.seconds,'read_requests':read_count,'write_requests':write_count,'clients':args.clients,'drain_deadline_seconds':45,'all_scheduled_count':scheduled_count},indent=2))
            def execute(kind, n, scheduled):
                client=n%args.clients
                context=fixture['contexts'][client]
                if kind=='write':
                    with locks[client]:
                        result=rpc('context.update',{'project_id':context['project_id'],'command_id':str(uuid.uuid4()),'target':context['id'],'expected_revision':versions[client],'payload':{'content':f'Open-arrival client {client} write {n}'}},'write',client,scheduled)
                        if result:
                            versions[client]+=1
                            last_written[client]=f'Open-arrival client {client} write {n}'
                else:
                    frontend_roots=fixture.get('frontend_roots',fixture['roots'])
                    root, method = read_target(n, args.clients, frontend_roots, methods, args.uniform_methods)
                    params={**root,'view':'status'} if method=='query.workflow_instance' else {**root,'view':'summary'} if method=='query.workflow_driver' else root if method in ['query.workflow_progress','query.workflow_management_summary'] else {'project_id':root['project_id'],'root_instance_id':root['id']} if method=='query.orchestration' else {'project_id':root['project_id'],'limit':20,'view':'summary'} if method in ['query.history','query.tool_calls'] else {'project_id':root['project_id']}
                    result=rpc(method,params,'read',client,scheduled)
                    if result and method in ['query.workspace','query.execution_workspace'] and result['active_project']['id']!=root['project_id']:
                        failures.append({'client':client,'wrong_project':method})
            pool=ThreadPoolExecutor(max_workers=128)
            try:
                futures=[]
                for at,kind,n in tasks:
                    remaining=start+at-time.monotonic()
                    if remaining>0: time.sleep(remaining)
                    futures.append(pool.submit(execute,kind,n,start+at))
                if not tasks: time.sleep(args.seconds)
                work_offer_end=committed_work()
                done,pending=wait(futures,timeout=45)
                if pending:
                    failures.append({'generator_drain_deadline':True,'unfinished_at_cutoff':len(pending)})
                for future,(at,kind,n) in zip(futures,tasks):
                    if future in pending and future.cancel():
                        cutoff=time.monotonic()
                        row={'method':'context.update' if kind=='write' else read_target(n,args.clients,fixture.get('frontend_roots',fixture['roots']),methods,args.uniform_methods)[1],'label':kind,'client':n%args.clients,'scheduled':start+at,'done':cutoff,'not_sent':True,'error':{'code':'generator_drain_deadline'},'ms':None,'scheduled_ms':(cutoff-start-at)*1000,'generator_queue_ms':(cutoff-start-at)*1000,'censored_at_cutoff':True}
                        failures.append(row);record_rpc(row)
                for future in futures:
                    if future.cancelled():continue
                    future.result()
            finally:
                pool.shutdown(wait=True,cancel_futures=True)
                transport.close()
            for client,version in enumerate(versions[:args.clients]):
                # A committed read validates every independent edit, not just its HTTP receipt.
                context=fixture['contexts'][client]
                detail=rpc('query.workflow_contexts',{'project_id':context['project_id'],'owner_id':context.get('owner_id',context['project_id']),'context_id':context['id']},'verify',client)
                actual=detail.get('context',{}) if detail else {}
                valid=actual.get('id')==context['id'] and actual.get('revision')==version and (last_written[client] is None or actual.get('content')==last_written[client])
                with (output/'committed-context-readbacks.jsonl').open('a') as stream:stream.write(json.dumps({'client':client,'project_id':context['project_id'],'context_id':context['id'],'expected_revision':version,'actual_revision':actual.get('revision'),'last_content_matches':last_written[client] is None or actual.get('content')==last_written[client],'passed':valid})+'\n')
                if not valid:
                    failures.append({'client':client,'expected_revision':version,'read_back':detail})
        if len(reconnects) != reconnect_clients * 10:
            failures.append({'incomplete_reconnections':len(reconnects),'expected':reconnect_clients * 10})
        renew_stop.set()
        if renewal_thread:
            renewal_thread.join(timeout=35)
            if renewal_thread.is_alive(): failures.append({'renewal_did_not_stop':True})
        after=progress()
        work_after=committed_work()
        stop.set()
        (output/'progress-after.json').write_text(json.dumps(after))
        advances=[e['counts']['completed']-b['counts']['completed'] for b,e in zip(before,after)]
        if any(n<=0 for n in advances): failures.append({'background_stalled':advances})
        if any(e['record']['data']['status'] in ['completed','cancelled'] for e in after): failures.append({'work_drained':True})
        if any(e['counts']['failed'] or e['record']['data']['status'] in ['failed','needs_reconciliation'] for e in after): failures.append({'workflow_failure':after})
        summary={'local_only':True,'formal_p6':False,'workload':'W1 test ports, real HTTP/core/SQLite/scheduler','clients':args.clients,'seconds':args.seconds,'scale':args.scale,'projects':args.projects,'read_rps':args.read_rps,'write_rps':args.write_rps,'scheduled':scheduled_count,'workflow_advances':advances,'failure_count':len(failures),'failures':failures,'host_rss_peak_kib':max((int(s['host_ps'][1]) for s in samples if len(s['host_ps'])>1),default=0),'max_wal_bytes':max((s['max_wal_bytes'] for s in samples),default=0),'identity':{'binary_sha256':hashlib.sha256(binary.read_bytes()).hexdigest(),'dataset':str(dataset)}}
        summary['local_only'] = not bool(args.exchange)
        summary.update(active_projects=args.active_projects, roots_per_project=args.roots_per_project)
        summary['load_origin'] = args.load_origin
        summary['arrival_mode']='competition_only' if args.pure_competition else 'synchronized_burst' if args.burst_cycles else 'browser_actions' if args.browser else 'open_arrival'
        summary['write_targets_by_project']={project:sum(c['project_id']==project for c in fixture['contexts'][:args.clients])for project in fixture['projects']}
        summary['read_requests_by_project']={project:sum(r.get('project_id')==project for r in rows if r['label']=='read')for project in fixture['projects']}
        if args.burst_cycles:summary['read_rps']=summary['write_rps']=None
        for label in ['read','write']:
            selected=[r for r in rows if r['label']==label]
            attempted=[r for r in selected if not r.get('not_sent')]
            summary[label]=stats([r['ms'] for r in attempted]);summary[label]['scheduled_latency']=stats([r['scheduled_ms'] for r in attempted]);summary[label]['generator_queue']=stats([r['generator_queue_ms'] for r in attempted]);summary[label]['bytes_max']=max((r.get('bytes',0) for r in attempted),default=0);summary[label]['not_sent']=sum(bool(r.get('not_sent')) for r in selected);summary[label]['failed_attempts']=sum(bool(r.get('error') or r.get('exception')) for r in attempted)
        summary['read_mix'] = args.read_mix
        summary['transport'] = {method: {field: stats([r[field] for r in rows if r['label'] in ('read', 'write')
                                                    and r['method'] == method and field in r])
                                       for field in ('headers_ms', 'body_ms', 'decode_ms')}
                                for method in sorted({r['method'] for r in rows if r['label'] in ('read', 'write')})}
        summary['keep_alive'] = args.keep_alive
        summary['uniform_methods'] = args.uniform_methods
        summary['reverse_open'] = args.reverse_open
        summary['boundary_observation']=args.boundary_observation
        summary['committed_work_before']=work_before
        summary['committed_work_after']=work_after
        if work_offer_end:
            summary['committed_work_offer_end']=work_offer_end
            summary['offered_window_work_per_second']={key:(work_offer_end[key]-value)/(work_offer_end['time']-work_before['time']) for key,value in work_before.items() if key!='time'}
        summary['committed_work_delta']={key:work_after[key]-value for key,value in work_before.items() if key!='time'}
        summary['committed_work_per_second']={key:value/(work_after['time']-work_before['time']) for key,value in summary['committed_work_delta'].items()}
        summary['work_telemetry_scope']='Separate read-only SQLite snapshots; workflow_step sum(revision-1) counts durable logical step changes; state_commits counts the one same-transaction WorkflowCommit method event for dispatch/accept/changed observation/completion, not empty ticks. New roots start at revision 1. Docker count requires succeeded actual tests.run platform calls.'
        summary['event_commit_field_to_receive']=event_stats()
        summary['event_timing_boundary']='Same-machine wall clock from persisted pre-COMMIT Event.time to complete SSE data line; conservative, not exact COMMIT or browser rendering latency.'
        summary['sse_stream_renewals']={'clients':len(stream_renewals),'total':sum(stream_renewals.values())}
        summary['sse_reconnections']={'enabled':args.sse_reconnect,'completed':len(reconnects),'expected':reconnect_clients*10,'clients':reconnect_clients,'state_read':stats([r['state_read_ms'] for r in reconnects])}
        if args.sse_reconnect:
            (output/'sse-reconnections.json').write_text(json.dumps(reconnects, indent=2))
        (output/'reconnections.jsonl').write_text(''.join(json.dumps(r)+'\n' for r in reconnects))
        summary['elapsed_seconds']=time.monotonic()-start
        summary['replenished']=args.renew
        if args.trace:
            checkpoints = checkpoint_after_load(dataset)
            summary['passive_checkpoints_after_load'] = checkpoints
            log.flush()
            summary['storage_trace'] = storage_trace(output, rows, args.browser)
            (output/'checkpoint-after-load.json').write_text(json.dumps(checkpoints, indent=2))
        timing_start=start_wall_ms
        if args.browser and (output/'browser-window.json').exists():timing_start=json.loads((output/'browser-window.json').read_text())['began']
        if args.trace:
            with (output/'server.log').open() as stream:
                summary['scheduler_trace'] = scheduler_trace(stream, timing_start, timing_start + args.seconds*1000)
            (output/'scheduler-trace.json').write_text(json.dumps(summary['scheduler_trace'], indent=2))
        outstanding, unknown = [], []
        dispatches=dispatch_latency(project_databases,timing_start,timing_start+args.seconds*1000, outstanding, unknown)
        summary['unknown_dependency_times'] = len(unknown)
        (output/'unknown-dependency-times.json').write_text(json.dumps(unknown, indent=2))
        summary['undispatched_at_end'] = {
            'count': len(outstanding), 'age_ms': stats([r['age_ms'] for r in outstanding]),
            'scope': 'Unique dependency accept fields through cutoff with no successor start by cutoff. Fixed chains only.'
        }
        (output/'undispatched-at-end.json').write_text(json.dumps(outstanding, indent=2))
        if args.trace:
            with (output/'server.log').open() as stream:
                summary['dispatch_phases'] = dispatch_phases(stream, dispatches, timing_start, timing_start + args.seconds*1000)
        (output/'dependency-dispatch.jsonl').write_text(''.join(json.dumps(row)+'\n' for row in dispatches))
        summary['dependency_accept_to_dispatch']=stats([row['ms'] for row in dispatches])
        summary['dependency_dispatch_timing_scope']='Fixed benchmark chains only; dependency accept record.created_at to successor started wall-clock fields, both pre-COMMIT. Not exact SQL COMMIT or pure scheduler queue time. Initial nodes omitted; only successor starts within the offered window.'
        supply=pending_root_supply(project_databases,slot_roots,timing_start,timing_start+args.seconds*1000)
        (output/'pending-root-supply.json').write_text(json.dumps(supply,indent=2))
        summary['pending_root_supply']=supply
        if supply['below_target_intervals'] or supply['unobserved_roots']:
            failures.append({'pending_work_supply_not_proven':supply})
            summary['failure_count']=len(failures)
        if args.real_runtime:
            summary['workload']='W2 production Host, actual Git/Docker/Artifact'
            summary['identity']['fixture_binary_sha256']=summary['identity']['binary_sha256']
            summary['identity']['binary_sha256']=hashlib.sha256(production.read_bytes()).hexdigest()
            if work_offer_end and work_offer_end['completed_docker_tests'] <= work_before['completed_docker_tests']:
                failures.append({'no_docker_test_completed_in_offered_window': True})
                summary['failure_count']=len(failures)
        summary['by_method']={m:stats([r['ms'] for r in rows if r['method']==m and r['label'] in ['read','write'] and not r.get('not_sent')]) for m in sorted({r['method'] for r in rows})}
        for method,measurement in summary['by_method'].items():
            selected=[r for r in rows if r['method']==method and r['label'] in ['read','write']]
            measurement.update(bytes_max=max((r.get('bytes',0) for r in selected),default=0),not_sent=sum(bool(r.get('not_sent')) for r in selected),failed=sum(bool(r.get('error') or r.get('exception')) for r in selected),scheduled_latency=stats([r['scheduled_ms'] for r in selected if not r.get('not_sent')]))
        if args.browser and (output/'browser-windows.json').exists():
            summary['browser_windows']=json.loads((output/'browser-windows.json').read_text())
        if args.burst_cycles and not args.browser:
            summary['burst']={'cycles':args.burst_cycles,'rounds':burst_results,'read_group':None if args.pure_competition else stats([r['read_group_ms'] for r in burst_results]),'write_group':None if args.pure_competition else stats([r['write_group_ms'] for r in burst_results]),'compete_group':stats([r['compete_group_ms'] for r in burst_results]),'expected_revision_conflicts':sum(bool(r.get('expected_error')) for r in rows)}
        (output/'summary.json').write_text(json.dumps(summary,indent=2))
        print(json.dumps(summary,indent=2))
        if failures: raise RuntimeError('Joint load has failures; retained all samples')
    finally:
        renew_stop.set()
        stop.set()
        # Stop the private Host first so blocked SSE reads terminate cleanly.
        if server.poll() is None:
            server.send_signal(signal.SIGINT)
            try: server.wait(timeout=30)
            except subprocess.TimeoutExpired: server.kill(); server.wait()
        for thread in sse_threads:thread.join(timeout=2)
        for response in streams: response.close()
        event_sink.close()
        log.close()
        stopped=validate_stopped_fixture(dataset,fixture,args.real_runtime)
        (output/'post-stop-validation.json').write_text(json.dumps(stopped,indent=2))
        if 'summary' in locals():
            summary['post_stop_validation']=stopped
            summary['cleanup_failure_count']=len(stopped['errors'])
            if stopped['errors']:
                failures.append({'post_stop_validation_errors':stopped['errors']})
                summary['failure_count']=len(failures)
            (output/'summary.json').write_text(json.dumps(summary,indent=2))
        if stopped['errors'] and not sys.exc_info()[0]:raise RuntimeError('Private fixture post-stop integrity or worker checks failed; all evidence retained')


if __name__=='__main__':
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--seed-cache', type=Path, help='Dedicated private W1 seed shared by paired runs')
    parser.add_argument('--test-binary',type=Path,required=True)
    parser.add_argument('--output',type=Path,required=True)
    parser.add_argument('--clients',type=int,default=100,choices=[0,1,2,4,10,16,25,50,100])
    parser.add_argument('--seconds',type=int,default=30)
    parser.add_argument('--startup-ready-seconds', type=int, default=0,
                        help='Wait for every root to complete its first step (first Docker test in W2) before measuring')
    parser.add_argument('--read-mix', choices=['mixed', 'workspace', 'exclude-workspace'], default='mixed')
    parser.add_argument('--read-rps',type=float,default=100)
    parser.add_argument('--write-rps',type=float,default=10)
    parser.add_argument('--scale',type=int,choices=[0,1,10],default=0)
    parser.add_argument('--projects',type=int,choices=[1,2,10,50,100],default=2)
    parser.add_argument('--active-projects',type=int)
    parser.add_argument('--roots-per-project',type=int,choices=[1,2,4])
    parser.add_argument('--steps',type=int,default=256,help='Steps of each fixture workflow')
    parser.add_argument('--exchange', type=Path, help='New private shared directory for the independent browser driver')
    parser.add_argument('--load-origin', help='Explicit public HTTPS origin of this isolated test Host')
    parser.add_argument('--browser',action='store_true')
    parser.add_argument('--package',type=Path,default=Path('target/web/software-development.zip'))
    parser.add_argument('--web-dir',type=Path,default=Path('web/dist/core'))
    parser.add_argument('--keep-alive', action='store_true')
    parser.add_argument('--uniform-methods', action='store_true')
    parser.add_argument('--reverse-open', action='store_true')
    parser.add_argument('--trace',action='store_true')
    parser.add_argument('--boundary-observation',action='store_true', help='Read committed work only at window boundaries')
    parser.add_argument('--sse-reconnect',action='store_true',help='Ten disconnect/resume/state-read cycles per selected subscriber; use a 120s or longer load')
    parser.add_argument('--sse-configuration',action='store_true',help='Subscribe to the catalog clock as the Web application does')
    parser.add_argument('--reconnecting-clients',type=int,help='Number of subscribers to reconnect; defaults to all')
    parser.add_argument('--pure-competition', action='store_true', help='Only race one revision, replay the winner and check the target. No preceding read or write group.')
    parser.add_argument('--burst-cycles',type=int,default=0,help='Separate synchronized read, independent write, same-version competition and exact replay rounds')
    parser.add_argument('--renew',action='store_true',help='Replenish only the deterministic Rust fixture before its finite control roots drain')
    parser.add_argument('--real-runtime',action='store_true',help='Actual Git/Docker with the production Host after private fixture preparation')
    parser.add_argument('--hot-project',action='store_true',help='Four active roots and 100 distinct editable targets in one project')
    parser.add_argument('--host-binary',type=Path)
    parser.add_argument('--test-image')
    args=parser.parse_args()
    if (args.real_runtime or args.browser) and (args.projects not in (2,10) or args.active_projects is not None or args.roots_per_project is not None):
        parser.error('Custom scheduler shapes require the W1 protocol fixture')
    try:
        args.active_projects, args.roots_per_project = scheduling_shape(
            args.projects, args.active_projects, args.roots_per_project, args.hot_project)
    except ValueError as error:
        parser.error(str(error))
    if args.reverse_open and not args.seed_cache:
        parser.error('--reverse-open needs --seed-cache')
    if (args.keep_alive or args.uniform_methods) and args.burst_cycles:
        parser.error('--keep-alive and --uniform-methods require open arrivals')
    if args.keep_alive and (args.browser or args.real_runtime):
        parser.error('--keep-alive requires local RPC')
    if args.uniform_methods and (args.browser or args.real_runtime):
        parser.error('--uniform-methods requires local RPC')
    if args.browser and args.read_mix != 'mixed':
        parser.error('--read-mix is only for the local RPC driver')
    if bool(args.exchange) != bool(args.load_origin) or (args.exchange and not args.browser):
        parser.error('Use --browser, --exchange and --load-origin together for remote load')
    if args.sse_reconnect and args.seconds<120: parser.error('Reconnect scene needs at least 120 seconds')
    if args.reconnecting_clients is not None and (not args.sse_reconnect or not 1<=args.reconnecting_clients<=args.clients): parser.error('Select between 1 and the total client count when reconnecting')
    if args.steps < 2: parser.error('A fixture workflow has at least two steps')
    if args.real_runtime and args.renew: parser.error('Renewal is limited to the W1 deterministic fixture')
    if args.pure_competition and (not args.burst_cycles or args.browser):
        parser.error('Pure competition requires a protocol burst')
    if args.burst_cycles and (args.clients!=100 or not 1<=args.burst_cycles<=30 or (args.browser and args.seconds<args.burst_cycles*10)): parser.error('Burst scene requires 100 clients and 1..30 cycles with at least ten seconds per browser cycle')
    if not 0 <= args.startup_ready_seconds <= 900: parser.error('Readiness wait must be between 0 and 900 seconds')
    if not 10<=args.seconds<=3600 or args.read_rps<0 or args.write_rps<0 or (args.clients and (args.read_rps==0 or args.write_rps==0)): parser.error('Invalid duration/rate')
    run(args)
