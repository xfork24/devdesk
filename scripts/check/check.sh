#!/usr/bin/env bash
set -euo pipefail
if ! command -v cargo >/dev/null && [ -f "$HOME/.cargo/env" ]; then source "$HOME/.cargo/env"; fi
cd "$(dirname "$0")/../.."
./scripts/check/check-permissions.sh
python3 tests/entrypoints/permission_schema.py
./scripts/check/check-defaults.sh
python3 tests/entrypoints/test_role_coverage.py
python3 tests/entrypoints/test_catalog_prune.py
python3 tests/entrypoints/test_catalog_audit.py
python3 tests/entrypoints/test_skill_blocks.py
python3 tests/entrypoints/test_review_criteria.py
./scripts/check/check-architecture.sh
python3 tests/entrypoints/test_architecture_checker.py
node scripts/check/check-web-boundaries.mjs
python3 scripts/check/check-docs.py
python3 tests/entrypoints/test_docs_checker.py
node --test plugins/*/tests/*.test.mjs plugins/*/services/*/tests/*.test.mjs plugins/*/shared/*/tests/*.test.mjs sdk/domain/tests/*.test.mjs
python3 tests/entrypoints/rpc_contract_inventory.py
python3 tests/entrypoints/test_runtime_suites.py
python3 tests/entrypoints/test_runtime_evidence.py
python3 tests/entrypoints/host_launcher.py
python3 tests/entrypoints/test_trial_delivery.py
python3 tests/entrypoints/test_service_scenarios.py
python3 tests/entrypoints/test_material_extension.py
python3 tests/entrypoints/test_recognition.py
python3 tests/entrypoints/test_page_review.py
node --test tests/entrypoints/ci_workflow_gate.mjs tests/entrypoints/catalog_sources.mjs tests/entrypoints/configuration_query_cache.mjs tests/entrypoints/configuration_links.mjs tests/entrypoints/domain_sdk.mjs tests/entrypoints/domain_worker.mjs tests/entrypoints/domain_branches.mjs tests/entrypoints/intake_handlers.mjs tests/entrypoints/web_boundaries.mjs tests/entrypoints/material_digest.mjs
python3 -m unittest discover -s tests/live -p 'test_*.py'
python3 -m unittest discover -s tests/performance -p 'test_*.py'
python3 -m unittest discover -s tests/e2e/onboarding -p 'test_*.py'
python3 plugins/software-development/build.py target/web/software-development.zip
python3 tests/fixtures/intake/build.py target/web/intake-register.zip --ui
python3 plugins/domain-onboarding/build.py target/web/domain-onboarding.zip
./scripts/check/check-style.sh
python3 tests/entrypoints/prepare_domain_worker_runtime.py
cargo test --workspace --locked
cargo build --locked -p devdesk-host
./scripts/platform/macos/sign-macos.sh target/debug/devdesk-host
bash scripts/check/check-domain-onboarding.sh
python3 tests/entrypoints/lifecycle_contract.py target/debug/devdesk-host
python3 tests/entrypoints/event_tail_contract.py target/debug/devdesk-host
python3 tests/entrypoints/http_contract.py target/debug/devdesk-host
python3 tests/entrypoints/template_reset.py target/debug/devdesk-host
python3 tests/entrypoints/dataset_protocol.py target/debug/devdesk-host
python3 tests/entrypoints/runtime_preparation.py target/debug/devdesk-host --development-dotenv
python3 tests/entrypoints/prepare_browser_runtime.py
npm --prefix web run test:e2e
cargo build --release --locked -p devdesk-host
./scripts/platform/macos/sign-macos.sh target/release/devdesk-host
python3 tests/entrypoints/lifecycle_contract.py target/release/devdesk-host
python3 tests/entrypoints/event_tail_contract.py target/release/devdesk-host
python3 tests/entrypoints/http_contract.py target/release/devdesk-host --standalone
python3 tests/entrypoints/template_reset.py target/release/devdesk-host
python3 tests/entrypoints/dataset_protocol.py target/release/devdesk-host
python3 tests/entrypoints/runtime_preparation.py target/release/devdesk-host
DEVDESK_E2E_PROFILE=release npm --prefix web run test:e2e
