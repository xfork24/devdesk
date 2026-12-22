#!/usr/bin/env bash
# Synthetic inputs and isolated loopback Hosts only. Paid Agent tests have separate entry points.
set -euo pipefail
cd "$(dirname "$0")/../.."
export DEVDESK_PYTHON="${DEVDESK_PYTHON:-$(command -v python3)}"
# Isolated trials deliberately get a fresh HOME. Preserve only the local
# Docker socket selected by the caller, as the Host does for managed trials.
if [[ -z "${DOCKER_HOST:-}" ]]; then
  endpoint="$(docker context inspect --format '{{.Endpoints.docker.Host}}' 2>/dev/null || true)"
  if [[ "$endpoint" == unix:///* ]]; then
    export DOCKER_HOST="$endpoint"
  fi
fi
host=target/debug/devdesk-host
out=target/web/domain-onboarding.zip
mkdir -p target/web
node --test tests/entrypoints/report_sdk.mjs
"$DEVDESK_PYTHON" -B tests/entrypoints/report_materials.py
"$DEVDESK_PYTHON" -B tests/entrypoints/material_v4.py
"$DEVDESK_PYTHON" -B tests/entrypoints/report_package.py --multi --host "$host" --web web/dist/core
"$DEVDESK_PYTHON" -B tests/entrypoints/report_samples.py Samples.test_holdout_comparison Samples.test_independent_errors
"$DEVDESK_PYTHON" -B plugins/domain-onboarding/build.py "$out"
# Both CI and check.sh prepare software-development.zip before this gate.
# These checks use an independent site or a headless client and no external domain checkout.
service_checks=target/web/service-checks
"$DEVDESK_PYTHON" -B tests/fixtures/intake/build.py target/web/intake-service.zip
"$DEVDESK_PYTHON" -B tests/entrypoints/service_stream.py --host "$host" --out "$service_checks/streams"
"$DEVDESK_PYTHON" -B tests/entrypoints/service_signatures.py --host "$host" --out "$service_checks/signatures"
"$DEVDESK_PYTHON" -B tests/entrypoints/workbench_services.py --host "$host"
"$DEVDESK_PYTHON" -B tests/entrypoints/workbench_service_receipt.py --host "$host"
"$DEVDESK_PYTHON" -B tests/entrypoints/service_intake_site.py --host "$host" --out "$service_checks/site" \
  --software target/web/software-development.zip --onboarding "$out"
"$DEVDESK_PYTHON" -B tests/entrypoints/domain_onboarding.py --host "$host" --archive "$out"
"$DEVDESK_PYTHON" -B tests/entrypoints/delegation_smoke.py --host "$host" --nested
"$DEVDESK_PYTHON" -B tests/entrypoints/delegation_restart.py --host "$host" --nested
"$DEVDESK_PYTHON" -B tests/entrypoints/software_intake.py --archive target/web/software-development.zip
"$DEVDESK_PYTHON" -B tests/entrypoints/report_trial.py --host "$host"
DEVDESK_TRIAL_WEB="$PWD/web/dist/core" \
DEVDESK_TRIAL_PLAYWRIGHT="$PWD/web/node_modules/playwright/index.mjs" \
DEVDESK_TRIAL_BROWSER_BIN="$(node -p "require('./web/node_modules/playwright').chromium.executablePath()")" \
DEVDESK_TRIAL_ROWS=500 \
  "$DEVDESK_PYTHON" -B tests/entrypoints/report_trial.py --host "$host"
"$DEVDESK_PYTHON" -B tests/entrypoints/report_trial.py --host "$host" --discrepancies
"$DEVDESK_PYTHON" -B tests/entrypoints/report_trial.py --host "$host" --large-web web/dist/core
run_onboarding_web_case() {
  local test="$1"
  shift
  "$DEVDESK_PYTHON" -B "tests/entrypoints/$test.py" --host "$host" --web web/dist/core "$@"
}
run_onboarding_web_case release_smoke
"$DEVDESK_PYTHON" -B tests/entrypoints/release_restart.py --host "$host"
run_onboarding_web_case release_smoke --withdraw
run_onboarding_web_case release_smoke --holdout mismatch
run_onboarding_web_case release_smoke --holdout opt_in
run_onboarding_web_case onboarding_web --withdraw
run_onboarding_web_case onboarding_web --interrupt
run_onboarding_web_case report_template_upgrade
run_onboarding_web_case upgrade_smoke
run_onboarding_web_case upgrade_smoke --drift
run_onboarding_web_case upgrade_smoke --permission-probe
