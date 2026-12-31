#!/usr/bin/env bash
# Run the current performance set one benchmark at a time and keep every raw result.
#
#   tests/performance/run_all.sh target/perf/<name>
#
# Builds first, then waits until the 1-minute load average stays below MAX_LOAD
# (default 9 on 8 cores; 0 = do not wait) with no other compiler or test binary
# running, for two minutes, before each measurement. A failing benchmark does not stop the
# others; the exit status is non-zero if any of them failed.
#   PYTHON=...    interpreter with `jsonschema`, used to build the domain package
#   SKIP_BUILD=1  reuse the binaries, Web Core and packages already in target/
#   SMOKE=1       tiny samples and no load gate: checks that every step runs; the
#                 numbers are meaningless
#   GATE=0        skip the final comparison with docs/benchmarks/baseline.json
#                 (the runs a new baseline is made from); SMOKE=1 skips it too
set -uo pipefail
cd "$(git rev-parse --show-toplevel)" || exit 1

out=${1:?usage: run_all.sh OUTPUT_DIRECTORY}
case $out in /*) ;; *) out=$PWD/$out ;; esac
if [ -e "$out" ]; then
  echo "output already exists: $out" >&2
  exit 1
fi
mkdir -p "$out" || exit 1
log="$out/run.log"
failed=0
max_load=${MAX_LOAD:-9}
python=${PYTHON:-python3}

# Sample sizes of a measured run, and the reduced ones that only check the plumbing.
service_sizes=(--samples 100 --burst 200 --concurrency 1,2,4,8,16 --cold-rounds 5
  --release-rounds 5 --interactive 30 --history-batches 8)
handoff_sizes=(--runs 6 --steps 12)
mixed_seconds=30
fixture_history=20
browser_samples=10
cold_samples=5
if [ -n "${SMOKE:-}" ]; then
  service_sizes=(--samples 8 --burst 8 --concurrency 1,4 --cold-rounds 1
    --release-rounds 1 --interactive 1 --history-batches 1)
  handoff_sizes=(--runs 1 --steps 3)
  mixed_seconds=10
  fixture_history=2
  browser_samples=1
  cold_samples=1
  max_load=100000
fi

say() { echo "$(date '+%F %T') $*" | tee -a "$log"; }
load() { uptime | sed 's/.*load average[s]*: *//'; }

# Another checkout compiling or testing distorts latency even between its bursts of
# load, so a quiet window also requires that no compiler or test binary is running.
others_busy() { pgrep -f 'bin/rustc |/target/.*/deps/[a-z_]+-[0-9a-f]{16}' >/dev/null; }

wait_quiet() {
  local quiet=0
  [ -n "${SMOKE:-}" ] && return
  [ "$max_load" -eq 0 ] && return
  while [ "$quiet" -lt 6 ]; do
    if [ "$(load | awk '{print int($1)}')" -lt "$max_load" ] && ! others_busy; then
      quiet=$((quiet + 1))
    else
      quiet=0
    fi
    sleep 20
  done
}

step() {
  local name=$1 status
  shift
  say "start $name load=[$(load)]"
  "$@" >"$out/$name.log" 2>&1
  status=$?
  if [ "$status" -eq 0 ]; then
    say "ok    $name load=[$(load)]"
  else
    say "FAIL  $name exit=$status load=[$(load)] see $out/$name.log"
    failed=1
  fi
}

test_binary() {
  sed -n "s/.*Executable .*(\(.*\/deps\/$1-[0-9a-f]*\)).*/\1/p" "$out/build-tests.log" | tail -1
}

build_tests() {
  cargo test --release --locked -p devdesk-host --no-run &&
    cargo test --release --locked -p devdesk-adapters --features test-fixtures \
      --test workflow_performance --test workflow_storage_scaling \
      --test advisory_read_bounds --no-run
}

if [ -z "${SKIP_BUILD:-}" ]; then
  step build-host cargo build --release --locked -p devdesk-host
  step build-web sh -c 'npm --prefix web ci && npm --prefix web run build:core'
  step build-package-software "$python" -B plugins/software-development/build.py \
    target/web/software-development.zip
  step build-package-intake "$python" -B tests/fixtures/intake/build.py \
    target/web/intake-service.zip
fi
step build-tests build_tests
if [ "$failed" -ne 0 ]; then
  say "build failed, nothing measured"
  exit 1
fi

{
  echo "head=$(git rev-parse HEAD)"
  echo "changed_files=$(git status --porcelain | wc -l | tr -d ' ')"
  uname -a
  sysctl -n hw.memsize hw.ncpu 2>/dev/null
  docker version --format 'docker={{.Server.Version}}'
  node --version
  "$python" --version
} >"$out/environment.txt" 2>&1

host=target/release/devdesk-host
say "load gate: $max_load (0 = none)"
wait_quiet
step service-calls "$python" -B tests/performance/domain_service_calls.py \
  --host "$host" --package target/web/intake-service.zip --output "$out/service-calls" \
  "${service_sizes[@]}"
wait_quiet
step workflow-handoffs "$python" -B tests/performance/workflow_handoffs.py \
  --host "$host" --web web/dist/core --output "$out/workflow-handoffs" \
  "${handoff_sizes[@]}"
mixed_load() {
  local name=$1
  shift
  wait_quiet
  step "$name" "$python" -B tests/performance/joint_frontends.py \
    --test-binary "$(test_binary devdesk_host)" --output "$out/$name" \
    --clients 16 --seconds "$mixed_seconds" "$@" \
    --package target/web/software-development.zip --web-dir web/dist/core
}
# 256-step workflows compare with earlier reports; 20 steps is closer to real use.
# Short chains drain within seconds, so that profile keeps replacing them.
mixed_load mixed-load-1x --scale 1
mixed_load mixed-load-10x --scale 10
mixed_load mixed-load-10x-20steps --scale 10 --steps 20 --renew
wait_quiet
step navigation env DEVDESK_BROWSER_SAMPLES="$browser_samples" \
  DEVDESK_COLD_SAMPLES="$cold_samples" "$python" -B tests/performance/workbench_fixture.py \
  --host "$host" --web-dir web/dist/core --package target/web/software-development.zip \
  --output "$out/navigation" --history "$fixture_history" --browser
wait_quiet
step workflow-components env DEVDESK_WORKFLOW_PERF_OUTPUT="$out/workflow-components.json" \
  "$(test_binary workflow_performance)" --ignored --nocapture
wait_quiet
step storage-scaling env DEVDESK_STORAGE_PROFILE_OUTPUT="$out/storage-scaling" \
  "$(test_binary workflow_storage_scaling)" --include-ignored
step advisory-bounds "$(test_binary advisory_read_bounds)"
step lifecycle "$python" -B tests/performance/lifecycle_timing.py \
  tests/e2e/onboarding/recordings/silent-1.jsonl
if [ -z "${SMOKE:-}" ] && [ "${GATE:-1}" != 0 ]; then
  step thresholds "$python" -B tests/performance/check_thresholds.py "$out"
  tee -a "$log" <"$out/thresholds.log"
fi

say "finished failed=$failed"
exit "$failed"
