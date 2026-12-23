# CLAUDE.md

This file provides guidance to Claude Code (claude.ai/code) when working with code in this repository.

## Read first

- [AGENT.md](AGENT.md) is the long-form (Chinese) repository guide and the doc map (`docs/design`, `docs/crates`, `docs/onboard`, `docs/sdk`, `docs/plugins`, `docs/web`, `docs/kernel`). Current behavior is defined by source, `schemas/`, `sql/` and release manifests, not by prose.
- **The repo was slimmed (48 commits after `before-code-cleanup`) and then restored on branch `restore/cleanup-regressions`, which is merged into `main`.** AGENT.md, README, `scripts/README.md`, `tests/README.md` and `docs/` may still carry drift from that period. Treat them as intent and verify against code. See "State after the cleanup" below and [docs/cleanup-audit.md](docs/cleanup-audit.md).
- Docs and many comments are Chinese. Commits use `<type>: <description>` (feat, fix, refactor, docs, test, chore, perf, ci).

## Commands

Toolchain is pinned: Rust 1.99.1 (`rust-toolchain.toml`, edition 2024), Node 24 (`.nvmrc`), Python 3.12 (`.python-version`; deps in `scripts/check/requirements.txt`).

```bash
./scripts/dev/dev.sh --data ./data --port 4317     # build Web Core + debug Host, sign (macOS), run
cargo check --workspace --locked --all-targets     # clean, 0 warnings
cargo test --workspace --locked
cargo test -p devdesk-core --locked <name>         # one test in one crate
cargo test -p devdesk-adapters --features test-fixtures --test workflows --locked <name>   # one integration test file
cargo build --locked --no-default-features -p devdesk-host   # Host without the engineering L1 crates

./scripts/check/check-style.sh                     # rustfmt, clippy -D warnings, ESLint, tsc, Prettier, Web build
./scripts/check/check-architecture.sh              # crate DAG + kernel/domain-package separation
node scripts/check/check-web-boundaries.mjs        # Web core/sdk/kit/domain import boundaries
./scripts/check/check-defaults.sh                  # kernel + built-in catalogs reference integrity
./scripts/check/check-permissions.sh               # needs: pip install -r scripts/check/requirements.txt

npm --prefix web ci && npm --prefix web run build:core     # Web Core -> web/dist/core
npm --prefix web run lint | typecheck | format:check
python3 plugins/software-development/build.py target/web/software-development.zip
python3 plugins/domain-onboarding/build.py target/web/domain-onboarding.zip
./scripts/release/package.sh host web sdk          # targets: host web sdk software-development domain-onboarding pile-driving-report | all; output in dist/
```

`./scripts/check/check.sh` (full gate), `check-docs.py` (green), `check-live.sh` (needs real models) and `check-domain-onboarding.sh` exist again after the restore; the parts that need Docker, a real Host or Chromium were not run during the restore.

## Architecture

DevDesk is a local-first, domain-agnostic host for workflows run by agents, deterministic tools and people. One `devdesk-host` process holds an exclusive lock on one data set and serves several domains at once over HTTP, JSON-RPC 2.0 and SSE.

**Layers (responsibility, not crate boundaries; one artifact can span layers):**
- **L0** core platform: Host + Web Core. Owns config revisions, scheduling, approvals, evidence, Agent/Harness sessions, credentials, storage, RPC. Generic concepts (model, harness, sandbox, role, capability, agent, skill, tool, delivery, workflow, standard, spec) and their built-in defaults live in `kernel/core`, embedded at build time by `crates/adapters/build.rs`.
- **L1** host extensions: reusable capabilities behind a versioned SPI. `core.workspace/1` always; `engineering.git/1` and `engineering.tests/1` (crates `engineering`, `engineering-adapters`, default feature `builtin-engineering`; tools in `kernel/engineering`). A domain package opts in via `requires.extensions`.
- **L2** domain services: a domain ZIP (`domain.json`, `entity-types/`, `catalog/`, optional `runtime/` ESM or WASM workers, optional `ui/` + `web/`). Business rules run without a browser. Built-ins: `plugins/software-development`, `plugins/domain-onboarding`. A third, `pile-driving-report`, lives in an external repo configured in `scripts/release/domains.json`.
- **L3** frontends: bundled domain pages (sandboxed iframes via Web Core) or external sites. Both call the same L2 contract through the Host.

**Rust crate DAG** (enforced by `check-architecture.sh`): `domain <- spi <- core <- {engineering, adapters} <- engineering-adapters <- host`. `domain` and `core` are `forbid(unsafe_code)` and do no I/O. `core` declares ports (`crates/core/src/application/ports.rs`: `ProjectStore`, `ArtifactStore`, `Harness`, `ToolExecutor`, ...) and decides authoritative state; `adapters` implements them (SQLite, Docker, six Harness protocols, credentials, permission backends); `host` wires everything and is the only binary. Kernel production code must not name any domain package or engineering-specific term.

**Invariants that span many files:**
- Configuration is immutable `identity:revision` sources (`source_definitions` is the only store). A run freezes its source closure, and old revisions must stay readable. Behavior changes need a new revision, not an edit.
- External side effects are Intent-First: persist intent, execute outside the transaction, reconcile the receipt; unknown outcomes are reconciled before any retry.
- Business writes carry `command_id` + original version and commit atomically via `resource_versions`. Clients address a domain by `epoch`/`domain_epoch`, and stale epochs are rejected.
- Drivers `manual | rust | agent | agent_auto` share dispatch/admission/completion rules. Plan changes go `preview -> quiesce -> apply`.
- Public contracts live in `schemas/` (Draft 2020-12), `crates/spi/src/rpc_contracts.json` and `schemas/rpc.schema.json`. Adding an RPC or event means updating all three plus the Host route. SQLite baselines are `sql/global/schema.sql` (v25) and `sql/project/schema.sql` (v66); older data is rejected, not migrated.
- Web layering: `web/src/sdk` (`@devdesk/web-sdk`) <- `web/src/kit` (`@devdesk/web-kit`) <- `web/src/core`. Domain pages externalize react/sdk/kit through `/assets/devdesk-ui.mjs` and `/assets/devdesk-kit.mjs` and must never import Web Core.

**Design direction (partly target, not implemented):** the Host is single-process today, but L2 service contracts must not bind to local execution, so a multi-process/multi-host split stays possible. Domain onboarding and software development are two internal teams of one operator ("company") that call each other through `workflow.delegation.*` and domain-service calls. Integrated customer domains are separate organizations whose storage, secrets, cost and experience must be isolated ([docs/design/organization-boundaries.md](docs/design/organization-boundaries.md)); that isolation is not implemented. Per-agent personal experience and recursive self-improvement (RSI) for agents, workflows and the platform are goals; see the audit for how much of it still exists.

## State after the cleanup

The slimming has been reverted: `restore/cleanup-regressions` (merged into `main`) re-adds everything removed (RSI driver, `storage` commands, layered storage, tests/CI guards, `docs/plans`), on top of `before-code-cleanup` plus the real fix `ac2d7245`. RSI and layered storage are kept on purpose. `cargo test --workspace` and `check-style.sh` are green. **Some guards stripped by the 12-18 checkpoint commit `690b8ceb` are deliberately not restored** (maintainer decision: sha256/digest checks are too strict for development and testing). What the current code does:

- **Not enforced:** config-source immutability (`source_no_delete` only blocks deletes; `catalog_source_update` replaced `source_immutable_update`, and writes use `ON CONFLICT DO UPDATE`), the per-file SHA-256 in a package manifest, the review digest passed to `domain.install`, `preview_hash` on a direct `configuration.change.apply` command, compatibility between two versions of one domain (`retains_active_contract` compares only the package id), `RegressionWaiver`.
- **Enforced:** an Ed25519 package signature whenever the ZIP carries one (`domain_packages/signature.rs`), a trusted signature when `DEVDESK_REQUIRE_SIGNED_DOMAINS=1`, a domain release policy or a managed release asks for it, `preview_hash` on workflow plan changes, rework and configuration changes a manager publishes, `preview_digest` on improvement adoption and rollback.

`fa02dc44` (12-17) is the last commit with all of the original guards. Details in [docs/cleanup-audit.md](docs/cleanup-audit.md).

The notes below describe the slimmed `main` before this merge. They are history, not the current state:

- Removed from Rust: `core/workflow/improvement/*` (the RSI driver: intake, evaluation, adoption, release, rollback) with the five `workflow.improvement.*` RPCs; `devdesk-host storage plan|migrate|upgrade-global|rollback|backup|restore|admit`; `feature_pack`, `history_archive`, `feature_cache`, `feature_projection`, `project_migration` (layered storage; only `payload_store`, `domain_work_purge`, `project_storage` remain). Still present: experience directory/index, `peer_learning`, `agent_rsi` config, the kernel `agent-improvement` capability and the software-development improvement workflows. These now have no backend driver.
- `schemas/rpc.schema.json`, `scripts/release/platform-release.{mjs,md}` and `tests/browser/kernel/domain-onboarding.spec.ts` still name `workflow.improvement.*`.
- The test suite shrank sharply (about 1388 to 601 Rust tests, 219 to 23 Playwright cases). `tests/entrypoints/`, `tests/live/`, `docs/plans/` and `docs/benchmarks/` are gone, so most links to them in AGENT.md and `docs/` are dead.
- `cargo fmt --check` reports drift, and `check-architecture.sh` fails (missing `scripts/check/engineering-debt-ratchet.json`).
- Catalogs keep only the newest revision per family (Standard `engineering-delivery:22`, Feature workflow v22, Task v18). There the `:21` revisions were gone; test fixtures such as `tests/support/defaults.rs` (`standard-engineering-delivery:21`) still name them. `crates/host/src/domains/release/lifecycle.rs` no longer hard-codes a revision: the delegation entry workflow is the highest bound revision, then the package default.

Before deleting or refactoring, `rg` the entry points, references and load paths first, and compare with `git show before-code-cleanup:<path>` when something looks like it should exist.
