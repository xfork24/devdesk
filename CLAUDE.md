# CLAUDE.md

This file provides guidance to Claude Code (claude.ai/code) when working with code in this repository.

## Read first

- [AGENT.md](AGENT.md) is the long-form (Chinese) repository guide. [docs/README.md](docs/README.md) is the doc map: `design`, `runtime` (production cluster), `crates`, `onboard`, `sdk`, `plugins`, `web`, `kernel`. `docs/plans` and `docs/benchmarks` are records of past work, not descriptions of current behavior.
- Current behavior is defined by source, `schemas/`, `sql/` and release manifests, not by prose. When they disagree, trust the code and fix the page.
- Docs and many comments are Chinese. Commits use `<type>: <description>` (feat, fix, refactor, docs, test, chore, perf, ci).

## Commands

Toolchain is pinned: Rust 1.99.1 (`rust-toolchain.toml`, edition 2024) and Node 24 (`.nvmrc`). Use Python 3.13, as CI does, in a virtual environment with `scripts/check/requirements.txt`.

```bash
./scripts/dev/dev.sh --data ./data --port 4317     # build Web Core + debug Host, sign (macOS), run the development Host
cargo check --workspace --locked --all-targets
cargo test --workspace --locked
cargo test -p devdesk-core --locked <name>         # one test in one crate
cargo test -p devdesk-adapters --features test-fixtures --test workflows --locked <name>   # one integration test file
cargo build --locked --no-default-features -p devdesk-host   # Host without the engineering L1 crates

./scripts/check/check-style.sh                     # rustfmt, clippy -D warnings, ESLint, tsc, Prettier, Web build
./scripts/check/check-architecture.sh              # crate DAG + kernel/domain-package separation
node scripts/check/check-web-boundaries.mjs        # Web core/sdk/kit/domain import boundaries
./scripts/check/check-defaults.sh                  # kernel + built-in catalogs reference integrity
./scripts/check/check-permissions.sh
python3 scripts/check/check-docs.py                # doc links and crate file inventories; --write refreshes the inventories
node --test sdk/domain/tests/*.test.mjs            # domain SDK
python3 scripts/check/runtime-suites.py --list     # production cluster suites (Docker, MinIO, a built Host)

npm --prefix web ci && npm --prefix web run build:core     # Web Core -> web/dist/core
npm --prefix web run lint | typecheck | format:check
python3 plugins/software-development/build.py target/web/software-development.zip
python3 plugins/domain-onboarding/build.py target/web/domain-onboarding.zip
./scripts/release/package.sh host web sdk          # targets: host web sdk sdk-template software-development domain-onboarding pile-driving-report | all; output in dist/
```

`./scripts/check/check.sh` is the full gate and needs Docker and Chromium. `check-live.sh` needs real models.

Build scripts and SDK tests use `DEVDESK_SDK` when it is set. Point it at `$PWD/sdk/domain` or unset it, otherwise another checkout's SDK is tested.

### Generated files that go stale

| After changing | Run |
|---|---|
| Rust files added, moved or removed | `python3 scripts/check/check-docs.py --write` |
| `sdk/domain`, `sdk/service-client`, `kernel/`, the RPC list, or a schema the SDK ships | `./scripts/release/package.sh sdk-template` (rebuilds the SDK archive in the package template) |
| `sdk/domain/rules/authoring.md` | `devdesk-domain template refresh-sdk` (the CLI is `node sdk/domain/cli/devdesk-domain.mjs`), then a new revision of the software development package's authoring skill with `devdesk-domain rules --write <skill>.md` |
| The software development package's catalog, when a role gains a required skill (`scripts/check/role-coverage.json`) | `python3 plugins/software-development/build.py --runtime-only tests/fixtures/domain-packages/software-development-current.zip` (the package the Rust tests install) |
| A catalog record (new revision) | `scripts/release/catalog-cascade.py`, then `scripts/release/catalog-prune.py plugins/<package>` to drop the revisions nothing names any more, then `node sdk/domain/cli/usage-index.mjs --write <catalog>`, and raise the version in the package's `domain.json` |

## Architecture

DevDesk is a domain-agnostic platform for services and workflows run by agents, deterministic tools and people. There is one executable, `devdesk-host`, with two forms:

- **Development Host** (default): one process holds an exclusive lock on one data set (SQLite and local files) and serves several domains at once over HTTP, JSON-RPC 2.0 and SSE. It does modelling, development, workflows, agents, trials and acceptance.
- **Production cluster** (`--role control | runtime | adapter`, plus the offline `preflight`, `migrate` and `import-rsi`): several processes over PostgreSQL and S3-compatible storage. It runs the public services of signed packages that need no host extension. Code is in `crates/host/src/cluster/`, the manual in [docs/runtime](docs/runtime/README.md).

Both use the same rules for step progression, capabilities and transactions, in `crates/core` (`service_runtime`, `service_binding`, `service_transactions`). Put such a rule there, not in one of the two hosts.

**Layers (responsibility, not crate boundaries; one artifact can span layers):**
- **L0** core platform: Host + Web Core. Owns config revisions, scheduling, approvals, evidence, Agent/Harness sessions, credentials, storage, RPC. Generic concepts (model, harness, sandbox, role, capability, agent, skill, tool, delivery, workflow, standard, spec) and their built-in defaults live in `kernel/core`, embedded at build time by `crates/adapters/build.rs`.
- **L1** host extensions: reusable capabilities behind a versioned SPI. `core.workspace/1` always; `engineering.git/1` and `engineering.tests/1` (crates `engineering`, `engineering-adapters`, default feature `builtin-engineering`; tools in `kernel/engineering`); the signed external extension `material.document/1` in `extensions/`. A domain package opts in via `requires.extensions`.
- **L2** domain services: a domain package (`domain.json`, `services/`, `shared/`, optional entity types, `catalog/`, ESM or WASM workers, `ui/` + `web/`), built into one ZIP. Business rules run without a browser. Built-ins: `plugins/software-development`, `plugins/domain-onboarding`. A third, `pile-driving-report`, lives in an external repo configured in `scripts/release/domains.json`.
- **L3** frontends: bundled domain pages (sandboxed iframes via Web Core) or external sites. Both call the same L2 contract through the Host.

**Rust crate DAG** (enforced by `check-architecture.sh`): `domain <- spi <- core <- {engineering, adapters} <- engineering-adapters <- host`. `domain` and `core` are `forbid(unsafe_code)` and do no I/O. `core` declares ports (`crates/core/src/application/ports.rs`: `ProjectStore`, `ArtifactStore`, `Harness`, `ToolExecutor`, ...) and decides authoritative state; `adapters` implements them (SQLite, PostgreSQL, Docker, seven Harness protocols, credentials, permission backends); `host` wires everything and is the only binary. Kernel production code must not name any domain package or engineering-specific term.

**Invariants that span many files:**
- Configuration is addressed as `identity:revision` (`source_definitions` is the only store). A run freezes its source closure, and old revisions must stay readable. Behavior changes need a new revision, not an edit. The packaged catalogs ship only the newest revision of most records, plus the older workflows that services still bind.
- External side effects are Intent-First: persist intent, execute outside the transaction, reconcile the receipt; unknown outcomes are reconciled before any retry. In the cluster only the Adapter holds outbound credentials.
- Business writes carry `command_id` + original version and commit atomically via `resource_versions`. Clients address a domain by `epoch`/`domain_epoch`, and stale epochs are rejected. In the cluster every commit is checked against the lease, and an expired lease cannot write.
- Drivers `manual | rust | agent-workflow | agent-auto` share dispatch/admission/completion rules. Plan changes go `preview -> quiesce -> apply`.
- Public contracts live in `schemas/` (Draft 2020-12), `crates/spi/src/rpc_contracts.json` and `schemas/rpc.schema.json`. Adding an RPC or event means updating all three plus the Host route.
- SQLite baselines are `sql/global/schema.sql` (v26) and `sql/project/schema.sql` (v67). `devdesk-host storage migrate --data PATH` upgrades global v24 and v25 and project v64 and v66 offline; anything older is rejected. The PostgreSQL schema is in `sql/runtime/` as one script per version, applied by `devdesk-host --role migrate`; a released version is never edited, the next change is a new number registered in `service_cluster/versions.rs`. The operating scripts are in the same directory.
- Web layering: `web/src/sdk` (`@devdesk/web-sdk`) <- `web/src/kit` (`@devdesk/web-kit`) <- `web/src/core`. Domain pages externalize react/sdk/kit through `/assets/devdesk-ui.mjs` and `/assets/devdesk-kit.mjs` and must never import Web Core.

**Teams and organizations:** Domain onboarding and software development are two internal teams of one operator ("company") that call each other through `workflow.delegation.*` and domain-service calls. Integrated customer domains are separate organizations whose storage, secrets, cost and experience must be isolated ([docs/design/organization-boundaries.md](docs/design/organization-boundaries.md)). That isolation is a target and is not implemented: keep different customers in separate data sets or clusters.

**Self-improvement (RSI):** the driver is in `crates/core/src/workflow/improvement/` with the five `workflow.improvement.*` RPCs, and covers agents, workflows and the platform. Implemented parts and limits are in [docs/design/agent-runtime.md](docs/design/agent-runtime.md).

## Guards that are deliberately off

The checkpoint commit `690b8ceb` removed several sha256/digest guards. The maintainer decided not to restore them, because they were too strict for development and testing. Do not assume they protect you, and do not add them back without asking.

- **Not enforced:** immutability of a stored config source (`source_no_delete` only blocks deletes, an update just advances the catalog clock), the per-file SHA-256 in a package manifest, `preview_hash` on a direct `configuration.change.apply` command, compatibility between two versions of one domain (`retains_active_contract` compares only the package id).
- **Enforced:** an Ed25519 package signature whenever the ZIP carries one (`domain_packages/signature.rs`), a trusted signature when `DEVDESK_REQUIRE_SIGNED_DOMAINS=1`, a domain release policy or a managed release asks for it, the review digest passed to `domain.install`, `preview_hash` on workflow plan changes, rework and configuration changes a manager publishes, `preview_digest` on improvement adoption and rollback. The cluster separately checks the signature or an authorized digest before it admits a package.

`fa02dc44` is the last commit with all of the original guards. [docs/cleanup-audit.md](docs/cleanup-audit.md) is the dated record of that cleanup and the restore that followed. Where it differs from the lists above, the lists are current.

Before deleting or refactoring, `rg` the entry points, references and load paths first.
