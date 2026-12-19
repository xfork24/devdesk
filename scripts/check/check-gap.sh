#!/usr/bin/env bash
# Gap-plan gates (docs/plans/architecture-gap-acceptance/PLAN.md): --fast, --mid, --full.
# --fast: fixed part only; add the targeted tests for what you changed.
# --mid:  fast + all unit tests and the main integration tests (without configured_workflows).
# --full: the whole workspace, no fail-fast. Needs DEVDESK_TEST_PYTHON_RUNTIME for material_package.
set -euo pipefail
cd "$(dirname "$0")/../.."

mode="${1:---fast}"

step() { printf '\n== %s\n' "$*"; }

fast() {
  step "fmt";          cargo fmt --all --check
  step "clippy";       cargo clippy --workspace --all-targets --locked -- -D warnings
  step "architecture"; python3 scripts/check/check-architecture.py
  step "docs";         python3 scripts/check/check-docs.py >/tmp/check-docs.out 2>&1 || true; tail -5 /tmp/check-docs.out
  # Only the three known dead links to catalog/workflow/*.json are allowed.
  if [ "$(grep -c 'missing link target' /tmp/check-docs.out || true)" -gt 3 ]; then
    echo "check-docs: more than the 3 known dead links" >&2; exit 1
  fi
  step "rpc inventory"; python3 tests/entrypoints/rpc_contract_inventory.py
  step "node entrypoints"; node --test tests/entrypoints/service_lifecycle_reducer.mjs tests/entrypoints/service_client.mjs
}

mid() {
  fast
  step "unit tests";        cargo test --workspace --locked --lib --bins
  step "adapters";          cargo test -p devdesk-adapters --features test-fixtures --locked --tests
  step "engineering";       cargo test -p devdesk-engineering --locked
  step "host";              cargo test -p devdesk-host --locked
}

full() {
  step "workspace"
  cargo test --workspace --locked --no-fail-fast
}

case "$mode" in
  --fast) fast ;;
  --mid)  mid ;;
  --full) full ;;
  *) echo "usage: $0 --fast|--mid|--full" >&2; exit 2 ;;
esac
printf '\n%s passed in %ss\n' "$mode" "$SECONDS"
