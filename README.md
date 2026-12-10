<div align="center">

# DevDesk

**A local-first workbench for building lights-out factories with autonomous agent orchestration.**

The `software-development` plugin implements a **lights-out software factory**: a Team Manager Agent
autonomously coordinates requirements, design, implementation, testing, independent review and
delivery through to a merged pull request. DevDesk verifies workspace checkpoints, real test runs,
independent reviews and remote merge receipts, pausing whenever the workflow requires a human
decision.

![Version](https://img.shields.io/badge/version-v0.6.0-365c49?style=flat-square)
![Rust](https://img.shields.io/badge/Rust-1.99.1-365c49?style=flat-square)
![Node](https://img.shields.io/badge/Node-24-365c49?style=flat-square)
![Protocol](https://img.shields.io/badge/protocol-JSON--RPC%202.0%20%C2%B7%20SSE-365c49?style=flat-square)
![Platforms](https://img.shields.io/badge/platforms-macOS%20%C2%B7%20Linux-365c49?style=flat-square)

**English** | [简体中文](README.zh-CN.md)

[Overview](#overview) · [Quick Start](#quick-start) · [Deployment](#deployment-options) · [Architecture](#architecture) · [Features in Depth](#features-in-depth) · [Protocol & Agent](#protocol-and-agent-surface) · [Documentation](#documentation)

</div>

---

One DevDesk Host can run several domains at once. The **L0 Host and Web Core** provide the workflow
engine, local storage, access controls and browser shell. **L1 extensions** provide reusable host
capabilities such as Git, test execution and file workspaces. **L2 domain packages** ship business
objects, workflows, roles, validation rules, optional JavaScript or WASM handlers, and React pages
as independently versioned ZIPs. Non-browser clients can use the same Host via HTTP, JSON-RPC 2.0
and SSE.

## Overview

| Capability | What it does |
| :--- | :--- |
| **Multi-domain workbench** | One Rust Host can run software development, ecommerce and other domains together. Each browser tab selects its own domain and project. |
| **Installable domain plugins** | Business catalogs, sandboxed runtime handlers and React pages ship as deterministic ZIP packages with per-file SHA-256 digests. Batch import, activation, deactivation and removal happen at runtime without rebuilding the Host. |
| **Evidence-based delivery** | Workflow gates verify concrete receipts — workspace checkpoints, real Docker test runs, independent reviews, remote source revisions and merge receipts — rather than trusting model self-reports. |
| **Unified workflow drivers** | `agent`, `rust` and `manual` dispatch all enforce the same dependency, permission, output, acceptance and human-provenance rules. |
| **Replaceable agent runtimes** | Codex (`0.167.0`), DeepSeek Harness / DSH (`0.2.2-rc.1`), Pi (`1.6.0`), OpenCode (`2.4.1`), MiniMax Code / mcode (`0.7.9`) and ZCode (`3.18.2`) run inside Docker sandboxes; role bindings select models, tools, skills and permissions. |
| **Enforced two-layer permissions** | Harness and Sandbox permission profiles are checked against 8 pinned enforcement backends; any unenforced rule blocks execution (`permission_unsupported`) rather than silently degrading. |
| **One protocol, many clients** | Browser and non-browser clients use HTTP, SSE and JSON-RPC 2.0. Agents call authorized platform, domain and external tools through their harness sessions. |
| **Tiered storage & recovery** | Global DB v25 and project DB v65 pair with a versioned extension ledger, cold history, terminal work packages and intent-first recovery. |

## Quick Start

### 1. Run the Host and Web Core

Download or build the Host and Web Core archives alongside their `.sha256` checksum files, then
verify, unpack and launch (replace `aarch64-apple-darwin` with your target triple):

```bash
host_archive=devdesk-core-host-0.6.0-aarch64-apple-darwin.tar.gz
web_archive=devdesk-core-web-0.6.0.tar.gz
if command -v sha256sum >/dev/null; then
  sha256sum -c "$host_archive.sha256" "$web_archive.sha256"
else
  shasum -a 256 -c "$host_archive.sha256" "$web_archive.sha256"
fi &&
  tar -xzf "$host_archive" &&
  tar -xzf "$web_archive" &&
  "./${host_archive%.tar.gz}/devdesk-host" --data ./data --web-dir "./${web_archive%.tar.gz}"
```

Open **<http://127.0.0.1:4317>**. Without `--data`, the Host opens or initializes `./data`; pass
`--setup` to choose a dataset directory in the browser setup page. Omit `--web-dir` to run in
API-only mode.

The empty domain includes the built-in administrator role and shared workbench views. In
**Processes and Specifications**, run the built-in smoke workflow (`builtin-devdesk-workflow-smoke:1`)
using the `rust` driver to verify receipts and human confirmation without model credentials.

#### Release artifacts

| Artifact | Contents |
| :--- | :--- |
| `devdesk-core-host-0.6.0-<target>.tar.gz` | Rust Host binary, embedded `kernel/core` & `kernel/engineering` catalogs, and permission backend assets. |
| `devdesk-core-web-0.6.0.tar.gz` | Web Core SPA, shared `@devdesk/web-sdk` / `@devdesk/web-kit` runtimes, and package schemas. |
| `devdesk-domain-sdk-0.6.0.tar.gz` | `@devdesk/domain-sdk`: CLI, Host capability snapshot, worker bootstrap, schemas, kernel catalogs, Web `.d.ts` and build baselines. |
| `software-development-0.6.44.zip` | Engineering Standard v17, Feature v17 / Task v14 workflows, 6 runtime handlers, test reporters and engineering UI. |
| `ecommerce-outbound-0.1.18.zip` | Order placement, warehouse operations and logistics delivery workflows, 13 handlers and fulfillment UI (no engineering extensions). |

> `core` in `devdesk-core-host` / `devdesk-core-web` denotes the **domain-agnostic core
> distribution**, not the `devdesk-core` Rust crate.

### 2. Install and run a domain plugin

For the built-in packages or any package with an ESM worker, pull the pinned Node worker image on
the Host's Docker Engine. WASM domain workers run inside the Host.

```bash
docker pull node@sha256:4660b1ca8b28d6d1906fd644abe34b2ed81d15434d26d845ef0aced307cf4b6f
```

In **Domain Management**, import a ZIP, review its signature and requested capabilities, then
confirm installation and activate it. Several domains can be active together. Use the domain
switcher to pick the workbench for the current tab.

- **Software Development (`software-development-0.6.44.zip`)**:
  1. Verify GitHub authentication in **Settings → GitHub Connection** and connect a repository via **Open GitHub Project**.
  2. Configure model credentials, prepare the Harness/Sandbox and review Engineering Standard v17 role bindings and test discovery in project settings (choose `agent`, `rust` or `manual` dispatch).
  3. Create a Feature with your initial requirement and start it in **Execution and Delivery**; approve configured human checkpoints and track source publication, regression, PR merge and local sync receipts. See the [software-development plugin guide](docs/plugins/software-development.md).
- **Ecommerce Outbound (`ecommerce-outbound-0.1.18.zip`)**:
  1. Create a shop project by title (no Git repository or engineering extension required).
  2. Configure warehouses, carriers and stock items in **Fulfillment Settings**, create orders in **Fulfillment Workbench**, and run order placement, warehouse operations and logistics delivery. See the [ecommerce-outbound plugin guide](docs/plugins/ecommerce-outbound.md).

### 3. Develop your own domain plugin

Use the released **Domain SDK** (`devdesk-domain-sdk-0.6.0.tar.gz`) to scaffold, validate and build
a standalone domain ZIP without cloning this repository:

- Follow the [15-minute plugin onboarding quickstart](docs/onboard/quickstart.md) and [onboarding guide](docs/onboard/README.md).
- Consult the [Domain SDK documentation](docs/sdk/README.md) for the Kernel SDK contract, `devdesk-domain` CLI, worker runtime and Web build tooling.
- Use [ecommerce-outbound](docs/plugins/ecommerce-outbound.md) as an L2 package built on L0 alone, or [software-development](docs/plugins/software-development.md) as an L2 package that adopts the L1 Git and test extensions.
- For a new engineering domain, declare `engineering.git/1` and `engineering.tests/1` in `requires.extensions` and implement your workflows, standards and pages in L2. Develop a separate L1 extension when you need a new host capability. Package templates can use the Host's existing HTTP, OpenAPI and MCP connectors. See [where to implement a new domain](docs/design/domain-platform.md#接入新领域时改哪一层).

### 4. Build and verify from source

Toolchains are pinned in `rust-toolchain.toml` (**Rust 1.99.1**), `.nvmrc` (**Node 24**) and
`.python-version` (**Python 3.12** locally; Rust CI runs Python 3.13).

```bash
# Development server (installs missing web deps, builds Web Core + debug Host, signs on macOS)
./scripts/dev/dev.sh --data ./data --port 4317

# Build independent release artifacts into dist/ (each with a .sha256 file)
./scripts/release/package.sh host
./scripts/release/package.sh web
./scripts/release/package.sh sdk
./scripts/release/package.sh software-development
./scripts/release/package.sh ecommerce-outbound
```

Host builds use the size-optimized profile by default (`host --profile speed` for speed, `host --profile symbols` to keep symbols) and do not require Node, Web artifacts or plugin sources. On macOS, configure a stable signing identity before building if you use Keychain credentials — see [macOS signing and Keychain](docs/crates/devdesk-adapters/signing-and-keychain.md).

```bash
# Full local regression suite (requires Docker and Playwright Chromium)
python3 -m venv .venv
source .venv/bin/activate
python3 -m pip install -r scripts/check/requirements.txt
npm --prefix web ci
(cd web && npx playwright install chromium)
./scripts/check/check.sh
```

## Deployment Options

| Mode | Data & Processes | Access & Security |
| :--- | :--- | :--- |
| **Local (default)** | Exclusive Host dataset (`./data`) + per-workload Docker workers | Loopback only (`127.0.0.1:4317`), passwordless local session |
| **Remote** | Same layout on the Host machine; Git, Docker and credentials stay on the Host | Requires `DEVDESK_ACCESS_TOKEN` (32–512 printable non-space ASCII chars); set `--public-url` behind HTTPS reverse proxies or wildcard binds (`0.0.0.0`/`::`) |

```bash
# Export DEVDESK_ACCESS_TOKEN first, then run from the unpacked archive directory:
"./${host_archive%.tar.gz}/devdesk-host" --host 192.168.1.10 --port 4317 --data ./data \
  --web-dir "./${web_archive%.tar.gz}"
```

On Linux hosts with AppArmor enabled, restricted nested sandboxes (`docker-nested-v1`) require
installing DevDesk's named AppArmor policy (`devdesk-harness-v1`):

```bash
./devdesk-host sandbox-policy --print
./devdesk-host sandbox-policy --check
sudo ./devdesk-host sandbox-policy --install
```

See the [Run & Deployment Guide](docs/design/run-binary.md) for HTTPS reverse proxy setup, Ollama
host-gateway rules, and symptom troubleshooting.

## Architecture

| Layer | Responsibilities | Source |
| --- | --- | --- |
| **L0 · Core platform** | Project state, configuration revisions, workflow scheduling, evidence, permissions, Agent/Harness sessions, storage and the browser shell. | `crates/{domain,spi,core,adapters,host}/`, `kernel/core/`, `sql/`, `web/src/core/` |
| **L1 · Host extensions** | `core.workspace/1` for generic file workspaces, `engineering.git/1` for Git and GitHub PRs, `engineering.tests/1` for tests, and independently registered external processes. | `crates/engineering/`, `crates/engineering-adapters/`, `kernel/engineering/`, `crates/adapters/src/extensions/` |
| **L2 · Domain packages** | Business entities, roles, workflows, delivery standards, integration templates, workers and optional pages. | `plugins/software-development/`, `plugins/ecommerce-outbound/` |

The Domain SDK in `sdk/domain/` builds and validates L2 archives independently. The default Host
includes the engineering extensions. Building `devdesk-host` with `--no-default-features` omits
the engineering crates and keeps `core.workspace/1`. See the [domain platform architecture](docs/design/domain-platform.md).

### Clients, Host and storage

```mermaid
flowchart TB
    P["Domain plugin ZIP"] -->|Import| W["Browser<br/>Web Core & domain pages"]
    B["Unpacked Web Core"] -->|--web-dir| API
    W <-->|HTTP, JSON-RPC 2.0 & SSE| API
    N["Non-browser client"] <-->|JSON-RPC 2.0 & SSE| API

    subgraph H["DevDesk Host process"]
        API["HTTP & SSE entry<br/>Auth, Origin & CSRF checks"]
        WS["Workspace router<br/>Project scope & domain epoch"]
        S["Background scheduler<br/>9 scheduling stages"]
        Pkg["Domain package adapter"]
        C["Core engine<br/>Dispatch, rules & OCC commits"]
        A["Storage & execution adapters"]
        API --> WS
        S --> WS
        WS -->|Package RPCs & assets| Pkg
        WS -->|Commands & queries| C
        C -->|Ports| A
    end

    Pkg --> R[("Package registry<br/>ZIPs, enabled versions & per-domain epochs")]
    A --> G[("Global DBs<br/>Catalogs, settings & discussions")]
    A --> E[("Project directories<br/>Project DBs, payloads, archives & repos")]
```

### Execution and external services

```mermaid
flowchart LR
    Pkg["Domain package<br/>adapter"] <-->|"ESM over stdio or WASM ABI v1"| D["Domain handler<br/>Docker ESM or in-process WASM"]
    A["Execution<br/>adapters"] <-->|Harness protocol & MCP bridge| K["Agent harness<br/>Docker worker"]
    K <-->|Model API| M["Model provider"]
    A <-->|Sealed test runs & receipts| T["Project test<br/>Docker worker"]
    A <-->|Git & Pull Requests| R["Git remote & GitHub"]
    A <-->|NDJSON RPC| X["External L1 extension"]
    A -->|Credential access| V["macOS Keychain / Linux Secret Service"]
```

### Rust workspace & crate layering

```mermaid
flowchart TD
    H["devdesk-host<br/>HTTP/SSE, CLI, project routing, scheduler & assembly"]
    EA["devdesk-engineering-adapters<br/>CliGit, CommandTests, GitHubPullRequests & hooks"]
    E["devdesk-engineering<br/>engineering.git/1 & engineering.tests/1 descriptors"]
    A["devdesk-adapters<br/>SQLite, archives, Docker, 6 Harnesses, OAuth, packages"]
    C["devdesk-core<br/>Engine, workflows, OCC, extension registry & port traits"]
    D["devdesk-domain<br/>Pure business types, source contracts & validation"]
    H --> EA
    H --> E
    H --> A
    H --> C
    H --> D
    EA --> E
    EA --> A
    EA --> C
    EA --> D
    E --> C
    E --> D
    A -->|Implements ports| C
    A --> D
    C --> SPI["devdesk-spi<br/>Domain protocol, RPC & extension contracts"]
    C --> D
    SPI --> D
```

`scripts/check/check-architecture.sh` enforces this compile-time DAG, keeps `devdesk-domain` free of
I/O, clocks and environment access, prevents `devdesk-host` from mutating business state directly,
and enforces zero domain or engineering vocabulary leaks in kernel production crates.

## Features in Depth

### Domain packages, kernel catalogs & extension groups

- **Embedded catalogs**. The Host embeds the generic `kernel/core/` catalog, and the engineering configuration is available to domain packages that declare the corresponding L1 groups. See [Kernel Catalog Docs](docs/kernel/README.md).
- **Versioned domain ZIPs (`plugins/` & `sdk/domain/`)**: Manifest format `2` and domain protocol `3` bundle immutable `configurations/`, optional ESM or WASM handlers under `runtime/`, and optional `ui/` contributions. ESM uses pooled, read-only, network-disabled Docker workers. WASM runs inside the Host with memory and execution limits.
- **Lifecycle controls**. Each enabled domain has one active version and its own epoch. Activating, deactivating or upgrading one domain leaves the others available. Deactivation keeps the installed ZIP. Package removal preserves project data and history. See [Domain Platform Architecture](docs/design/domain-platform.md#安装激活和版本).

### Web Core, `@devdesk/web-sdk` and `@devdesk/web-kit`

Web Core (`web/src/core/`) loads domain pages in sandboxed iframes by default. The Host scopes
assets to the page and authorizes bridged RPCs against the package manifest and project ownership.
Pages use the same SDK interfaces through a `MessageChannel`. A package with a currently trusted
signature can explicitly request inline rendering. The Web SDK and Kit ship as shared modules.

- `@devdesk/web-sdk` (`sdk: 1`) provides `DomainLayout`, `useDomain()` (epoch, project, route, scoped `request`/`invoke`, `events`, `streamGeneration`), `ProjectSelector`, `DomainStorageSection`, `ActionFeedback`, `QueryCache` and runtime event invalidation.
- `@devdesk/web-kit` (`kit: "0.6"`) provides reusable configuration editors, `WorkflowManager`, `WorkflowInstanceView`, `RoleConversation`, `AgentCatalog`, `PermissionResources`, `Integrations`, `CallHistory` and `WorkbenchSettings`.
- `scripts/check/check-web-boundaries.mjs` and `sdk/domain/eslint.mjs` enforce strict 3-layer separation (`core` → `kit` → `sdk`) and zero cross-imports between Web Core and plugins. See [Web Documentation](docs/web/README.md).

### Workflows, drivers & evidence gates

Steps declare typed input/output ports backed by `Delivery`, `Spec` and `Standard` revisions. All
three drivers (`manual`, `rust`, `agent`) share the same readiness, budget (`max_turns: 8`,
`timeout_seconds: 300`, `retry_limit: 5`), explicit `time_limits`, acceptance and completion rules.

```mermaid
flowchart TD
    R["Agent returns structured result"] --> V{"Validated status"}
    V -->|needs_input| I["waiting_input"]
    V -->|self_repair| S{"Repair allowed?"}
    S -->|Yes| N["New turn in<br/>original session"]
    N --> R
    S -->|No| M["Manager review"]
    V -->|needs_manager| M
    V -->|blocked or invalid| F["Record failure"]
    V -->|completed| O{"Valid outputs?"}
    O -->|No| F
    O -->|Yes| H{"Human confirmation?"}
    H -->|Yes| C["waiting_confirmation"]
    H -->|No| A["awaiting_acceptance"]
    C -->|Approved & accepted| D["Step complete"]
    A -->|Accepted| D
    D --> X["Check downstream readiness<br/>& workflow completion"]
```

Domain plugins define custom delivery gates through `operation_evidence` verifiers. In
`software-development`, `software-development.delivery.authorize` enforces revision-bound code
reviews, sealed Red/Green independent tests, project regression, exact source publication, human
approval (on mainline) and synchronized PR merge receipts, with architect-guided rework on
`delivery_conflict`. See [Workflow Architecture](docs/design/workflow.md) and [Software Development Plugin](docs/plugins/software-development.md).

### Permissions, credentials & sandboxes

Execution must satisfy **both** Harness and Sandbox v2 permission profiles enforced by 8 pinned
backends (`docker-default-v1`, `docker-nested-v1`, `codex-native-v1`, `dsh-native-v1`,
`pi-extension-v1`, `opencode-plugin-v1`, `mcode-hooks-v1`, `zcode-hooks-v1`). Saved API keys and
OAuth tokens live in the system credential store (signed `devdesk-host` accesses macOS Keychain
directly; Linux uses `secret-tool` / Secret Service); configurations store only opaque references.
Note that the default full-access binding treats the entire harness container as one trust scope.
See [Security & Credentials](docs/design/security.md) and [Permissions & Backends](docs/kernel/permissions-and-backends.md).

### Data, tiered storage, concurrency & recovery

The Host uses `./data` by default: core databases, credentials and package registry live under
`data/core/`, while each domain's projects live under `data/<domain-id>/projects/<project-id>/` (or
a custom parent configured in **Settings → Data and Runtime**, protected by per-Host and per-project
locks).

- **Baselines and compatibility**. Global DB **v25** supports offline upgrade from v24 via `devdesk-host storage upgrade-global`. Project and global discussion databases use **v65**. The Host rejects v64 and older databases before writing. Archive the original dataset and initialize a new one in an empty directory. [Data and recovery](docs/design/data-and-recovery.md#sqlite-基线与数据目录布局)
- **Extension ledger**. L0 stores versioned extension operations, resources and state in `extension_operations`, `extension_resources` and `extension_state`. The engineering extensions use these tables for repository operations, worktrees and code revisions.
- **Tiered storage**: Hot SQLite state pairs with content-addressed `payloads/`, cold gzip history archives (`history_archive`), immutable terminal work packages (`feature_pack`), 7-day read caches (`feature_cache`), disposable projections (`feature_projection`) and permanent work purge (`domain.entity.purge`).
- **Concurrency & intent-first recovery**: Versioned writes carry `command_id` and expected revisions checked atomically against `resource_versions`. External operations persist intent before executing outside transactions and reconcile unknown outcomes on restart. See [Data, Concurrency & Recovery](docs/design/data-and-recovery.md).

### Quality & limits

Five test tiers (unit/domain, adapter SQLite/protocol, HTTP & Playwright E2E, Docker-native protocol
acceptance, and dedicated-resource live acceptance) verify distinct layers without conflating mock
passes with real delivery. The 100-active-frontend capacity target is tracked in the [concurrency
acceptance contract](docs/plans/single-host-concurrency/ACCEPTANCE.md). See [Quality & Limits](docs/design/quality-and-limits.md).

## Protocol and Agent Surface

| Route | Purpose | Key constraint |
| :--- | :--- | :--- |
| `GET /connection` | Probe product, protocol and auth requirement | Cross-origin discovery only, with no session issued |
| `POST /session` | Exchange connection key for a session cookie | `HttpOnly`, `SameSite=Strict`; key never in URL |
| `POST /rpc` | Application commands and queries | JSON-RPC 2.0 (4 MiB cap), `id` required; no batch/notification |
| `GET /oauth/integrations/callback` | External integration OAuth callback | PKCE S256 state verification |
| `GET /events` | Project / configuration SSE stream | Explicit scope; 4-stream browser budget (`stream-deferred`) |
| `GET /domain-events` | Domain directory SSE stream | Carries the directory clock and each enabled domain's epoch |
| `GET /domain-assets/{domain_id}/{epoch}/{digest}/{*path}` | Same-origin package assets | Requires a valid session and matching domain version |
| `GET /domain-sandbox/{domain_id}/{epoch}/{digest}/{contribution}` | Sandboxed domain page | Asset-token authorization and a separate CSP |
| `GET /sandbox-assets/{asset_token}/{*path}` | Assets for the sandboxed page | Only assets authorized for the page |
| `GET /artifacts/{id}` | Read verified project artifact | Requires `project_id` (and `domain_epoch` for domain projects) |
| `GET /capabilities` | Host protocol, extensions, handlers & lifecycle | Capability declaration does not imply live pass |
| `POST /setup` | Open or initialize dataset | Requires Host instance ID and lifecycle revision |
| `POST /shutdown` | Request graceful shutdown | Trusted user origin and lifecycle preconditions |

Agents use capability-scoped tools. Platform tools, domain tools (`implementation: "domain"`), native harness tools, external
HTTP/MCP tools and read-only experience tools (`agent.experience.*`) are strictly gated by capability
bindings, session/turn identity and frozen permissions. See [Tools & Interfaces](docs/design/interfaces.md),
[RPC Reference](docs/design/reference/rpc.md) and [Tools & Primitives](docs/design/reference/tools-and-primitives.md).

## Documentation

DevDesk's documentation is organized into **seven focused directories** under [docs/README.md](docs/README.md):

| Directory | Focus | Start here |
| :--- | :--- | :--- |
| `docs/design/` | Platform layers, runtime semantics, storage, security, deployment and protocol | [Domain platform](docs/design/domain-platform.md) · [Design index](docs/design/README.md) · [Run guide](docs/design/run-binary.md) |
| `docs/crates/` | Rust workspace handbook across all 7 crates, the SPI, execution flows and tests | [Crates handbook](docs/crates/README.md) · [Execution flows](docs/crates/execution-flows.md) |
| `docs/onboard/` | Step-by-step plugin developer tutorials from scaffolding to release | [Onboarding index](docs/onboard/README.md) · [15-minute quickstart](docs/onboard/quickstart.md) |
| `docs/kernel/` | Embedded `kernel/core` & `kernel/engineering` catalogs and 8 permission backends | [Kernel docs](docs/kernel/README.md) · [Core catalog](docs/kernel/core-catalog.md) · [Permissions & backends](docs/kernel/permissions-and-backends.md) |
| `docs/sdk/` | `@devdesk/domain-sdk` contracts, CLI, deterministic packaging, worker runtime & Web tooling | [SDK docs](docs/sdk/README.md) · [Kernel SDK](docs/sdk/kernel-sdk.md) · [CLI & packaging](docs/sdk/cli-and-packaging.md) |
| `docs/plugins/` | Built-in `software-development` (0.6.44) and `ecommerce-outbound` (0.1.18) plugins | [Plugins overview](docs/plugins/README.md) · [Software development](docs/plugins/software-development.md) · [Ecommerce outbound](docs/plugins/ecommerce-outbound.md) |
| `docs/web/` | Web Core shell, `@devdesk/web-sdk`, `@devdesk/web-kit`, builds & frontend standards | [Web docs](docs/web/README.md) · [Core workbench](docs/web/core-workbench.md) · [Build & standards](docs/web/build-and-standards.md) |

Additional repository references: [Repository guidelines (AGENT.md)](AGENT.md) · [Test index](tests/README.md) · [Script index](scripts/README.md) · [SQLite baselines](sql/README.md) · [JSON Schemas](schemas/README.md) · [Glossary](docs/design/glossary.md) · [Plans archive](docs/plans/README.md) · [Benchmarks](docs/benchmarks/README.md).

## License

This repository currently provides **no root-level `LICENSE` file**. Third-party components keep
their own licenses alongside their dependencies or permission assets — for example the Moby seccomp
and AppArmor bases under `permissions/backends/docker/upstream/`, the OpenAI Codex CLI
(`Apache-2.0`) and DeepSeek Harness (`MIT`) harness definitions.
