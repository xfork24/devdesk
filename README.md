# DevDesk

**A local-first, domain-agnostic platform for workflows and agent orchestration.**

DevDesk runs business workflows built from agents, deterministic tools and people. One Host can
run several domains at once. Each domain ships its own data model, workflows, rules and optional
workbench as a versioned package. The same platform manages execution, permissions, evidence and
recovery for every domain.

**English** · [简体中文](README.zh-CN.md)

## Contents

- [What DevDesk does](#what-devdesk-does)
- [L0-L3 architecture](#l0-l3-architecture)
- [Quick start](#quick-start)
- [Domain packages](#domain-packages)
  - [Develop](#develop)
  - [Load and activate](#load-and-activate)
  - [Run and upgrade](#run-and-upgrade)
- [Deployment and data](#deployment-and-data)
- [Build and test DevDesk](#build-and-test-devdesk)
- [Documentation](#documentation)
- [License](#license)

## What DevDesk does

- **Run different domains on one Host.** Each browser tab selects its own domain and project.
  Projects keep their own data, configuration and execution history.
- **Coordinate agents, tools and people.** The `agent`, `rust` and `manual` drivers share the same
  workflow rules. The Host freezes the adopted configuration, checks outputs and evidence, and
  waits at configured human approval gates.
- **Keep execution traceable.** The Host records external operation intent and reconciles
  uncertain results before retrying. Project state, artifacts and archives stay with the Host
  dataset.

The [release manifest](scripts/release/domains.json) includes two packages from this repository and one from the configured external report repository.

| Domain package | What it demonstrates |
| --- | --- |
| [Domain onboarding](docs/plugins/domain-onboarding.md) | A workbench for domain analysis, implementation handoff, trial installation and release approval. |
| [Pile-driving reports](docs/plugins/README.md) | Asynchronous image processing and spreadsheet delivery, with optional human review. |
| [Software development](docs/plugins/software-development.md) | A lights-out software factory in which a Team Manager Agent coordinates delivery through independent tests, review and PR merge. The package adopts L1 Git and test capabilities and retains configured human approvals. |

## L0-L3 architecture

| Layer | Owns | Boundary and examples |
| --- | --- | --- |
| **L0 · Core platform** | Host and Web Core. Project state, configuration revisions, workflow scheduling, human approval, evidence, Agent/Harness sessions, credentials, storage, RPC/SSE and the browser shell. | L0 defines generic execution and authorization rules. It registers L1 capabilities, loads domain packages and runs their workers and pages under scoped access. The main sources are in `crates/{domain,spi,core,adapters,host}/`, `web/src/core/` and `kernel/core/`. |
| **L1 · Host extensions** | Reusable execution capabilities. Extensions can provide tools, workflow inputs, workspace leases and lifecycle hooks. | `core.workspace/1` provides generic file workspaces. `engineering.git/1` provides Git, worktrees and GitHub PRs. `engineering.tests/1` provides test execution. The Host makes a group available to projects whose packages declare it. Native extensions can also be registered as reviewed external processes. |
| **L2 · Domain services** | Business objects and rules, agents, workflows, workers, evidence and delivery criteria. | A domain package declares L0 APIs and optional L1 groups. The service owns business decisions and runs without a browser. |
| **L3 · Domain frontends** | Workbenches, verification screens, external websites and mobile apps. Users submit requests, follow progress, review drafts, cancel work and retrieve files. | A domain ZIP can include its own L3 pages. External frontends deploy independently. Web Core, SDK and Kit are shared L0 infrastructure. |

The [service design](docs/design/domain-services.md) gives bundled and external frontends the same versioned L2 business contract through the L0 Host. The [service API](docs/design/reference/domain-service-api.md) supports scoped requests, resumable events, interactions, cancellation and file exchange. Trusted workbench operations require a Host session.

```mermaid
flowchart TB
    SDK["Domain SDK"] -->|"Builds"| ZIP["Domain ZIP · L2 + optional L3"]
    ZIP -->|"Review and activate"| Host["L0 · Host"]
    Host -->|"Dispatches tools"| Ext["L1 · Host extensions"]
    Host -->|"Runs handlers"| Worker["L2 · ESM or WASM worker"]
    Web["L0 · Web Core"] <-->|"RPC and SSE"| Host
    Web <-->|"Capability bridge"| UI["L3 · Bundled domain UI"]
    External["L3 · External website"] -->|"Website backend · service API"| Host
```

The default Host build includes the engineering extensions. A build with
`--no-default-features` omits the engineering crates and keeps `core.workspace/1`. The Domain
SDK builds domain packages independently. For an engineering-like domain that can reuse Git, worktrees,
tests and PRs, implement the new business rules in L2 and declare the existing L1 groups.
Add L1 code when the domain needs a new host capability. See the
[architecture and source map](docs/design/domain-platform.md) and
[external extension contract](docs/crates/devdesk-core/domain-protocol-and-extensions.md#5-外部-l1-扩展).

## Quick start

1. Obtain the Host and Web Core [build artifacts](#build-and-test-devdesk), verify them with the
   accompanying SHA-256 files, and unpack them. The command below uses the macOS arm64 Host.

   ```bash
   ./devdesk-core-host-0.6.0-aarch64-apple-darwin/devdesk-host \
     --data ./data --web-dir ./devdesk-core-web-0.6.0
   ```

2. Open [the local workbench](http://127.0.0.1:4317). Configuration, discussions, history, and settings are available before activating a domain.
3. To open an industry workbench, [install and activate a domain ZIP](#load-and-activate).
   For an initial business workflow, see the [domain onboarding workbench](docs/plugins/domain-onboarding.md).

The Host defaults to `./data`. Use `--setup` to select a dataset in the browser. For an existing
dataset, check [version compatibility](#deployment-and-data) first.
The [run guide](docs/design/run-binary.md) lists the artifacts and deployment options.

## Domain packages

### Develop

Use the standalone Domain SDK (`devdesk-domain-sdk-0.6.0.tar.gz`), Node.js and the Python
`jsonschema` dependency. The SDK generates the package manifest and file digests from the source.

```bash
export DEVDESK_SDK=/absolute/path/to/unpacked-sdk
domain_sdk() { node "$DEVDESK_SDK/cli/devdesk-domain.mjs" "$@"; }

domain_sdk init work-requests ./work-requests
domain_sdk add-service intake ./work-requests
domain_sdk check ./work-requests
domain_sdk test ./work-requests
domain_sdk build ./work-requests --out ./work-requests-0.1.0.zip
```

| Package source | Purpose |
| --- | --- |
| `domain.json` | Package ID and version, `requires.rpc`, `requires.extensions`, and the runtime and UI entries. |
| `entity-types/` and `catalog/` | Business object schemas and relationships, role bindings, workflows, standards and tool definitions. |
| `services/` | One directory per service, with its contract, ESM handler, fixtures and tests. `add-service` scaffolds one. |
| `runtime/` | Single-worker layout for shared ESM or WASM handlers. Use `init --layout v2` or `init --runtime wasm` to scaffold it. |
| `ui/` and `web/` | Optional UI contributions and React source using the shared Web SDK and Kit. |

The Host can instantiate HTTP, OpenAPI and MCP integration templates from the package. Configure
connections, credentials and project bindings on the Host. For signing and target compatibility,
use `devdesk-domain sign` and `devdesk-domain verify`.
[Developer guide](docs/onboard/README.md) · [CLI and packaging](docs/sdk/cli-and-packaging.md)

### Load and activate

1. For an ESM worker, pull the Node image pinned in the target Host's `/capabilities` on the
   Docker Engine used by that Host. WASM workers run inside the Host.
2. In **Domain Management**, import the ZIP, review its signature and requested capabilities,
   and confirm installation. The Host checks package format 2, domain protocol 3 and capability
   dependencies, and verifies the Ed25519 signature when the package carries one.
3. Activate the installed version. Each domain has one active version, and the Host can keep
   multiple domains active. The domain switcher selects which workbench this tab opens.

### Run and upgrade

- **Workflows and tools.** Create or select a project in the domain workbench, then start a domain
  workflow. L0 schedules the steps, invokes the L1 and L2 tools the package is authorized to use,
  checks evidence and records results. Configure model credentials and prepare the Harness
  and Sandbox when running Agent steps.
- **Workers and pages.** ESM handlers run in pooled, read-only Docker workers without network
  access. WASM handlers run under memory and execution limits. Web Core loads domain pages in
  sandboxed iframes by default. The capability bridge and the Host check RPC grants and project
  ownership.
- **Independent versions.** Install a new ZIP and activate its version for the same domain.
  The Host checks compatibility and ongoing work. Other domains keep their current versions.
  Deactivation keeps the installed ZIP, and package removal preserves project data and history.

[Domain lifecycle](docs/design/domain-platform.md#安装激活和版本) ·
[Worker runtime](docs/sdk/worker-runtime.md) ·
[Testing and release](docs/onboard/testing-and-release.md)

## Deployment and data

- **Local or remote.** The default listener is `127.0.0.1:4317`. For remote use, configure
  `DEVDESK_ACCESS_TOKEN` and set `--public-url` for wildcard binds or when the public origin
  differs from the listener. The [run guide](docs/design/run-binary.md) covers HTTPS proxies,
  macOS Keychain and Linux sandbox setup.
- **Browser or API.** Omit `--web-dir` for API-only operation. Both kinds of client use HTTP,
  JSON-RPC 2.0 and SSE. See the [RPC reference](docs/design/reference/rpc.md).
- **Local data.** Core databases and the package registry live in `data/core/`. Project data
  defaults to `data/<domain-id>/projects/<project-id>/`. A Host holds an exclusive dataset
  lock, and each project database has its own lock.
- **Compatibility.** Global SQLite uses v25. Project and global discussion databases use v66.
  The Host rejects older project and discussion databases before writing. Use
  `devdesk-host storage migrate --data PATH` to migrate v64 datasets offline. For v65 and
  other versions, archive the original dataset and initialize a new one in an empty directory.
  [Storage and recovery](docs/design/data-and-recovery.md)

## Build and test DevDesk

Use the Rust, Node.js and Python versions pinned in `rust-toolchain.toml`, `.nvmrc` and
`.python-version`. The development script starts DevDesk locally. The `all` release target builds
the Host, Web Core, SDK and the two repository-owned domain archives. For the explicit `pile-driving-report` target, the external
report repository root is configured via `path` in [scripts/release/domains.json](scripts/release/domains.json)
(overridable via `DEVDESK_REPORT_SOURCE`).
Use `./scripts/release/package.sh host web sdk` to build the platform independently.

```bash
./scripts/dev/dev.sh --data ./data --port 4317

./scripts/release/package.sh all
```

The release script writes archives and checksum files under `dist/` by default. The
[tests guide](tests/README.md) describes prerequisites for Rust, SDK, HTTP and browser tests.
The full local regression entry point is `./scripts/check/check.sh`.

## Documentation

| Goal | Start here |
| --- | --- |
| Design or integrate a domain | [Onboarding guide](docs/onboard/README.md) · [Domain SDK](docs/sdk/README.md) · [Built-in packages](docs/plugins/README.md) |
| Understand or extend the platform | [L0/L1/L2/L3 architecture](docs/design/domain-platform.md) · [Rust crate guide](docs/crates/README.md) · [Web architecture](docs/web/README.md) |
| Deploy or integrate a client | [Run guide](docs/design/run-binary.md) · [RPC reference](docs/design/reference/rpc.md) · [Permissions and credentials](docs/design/security.md) |
| Find project references | [Documentation index](docs/README.md) · [Test index](tests/README.md) · [Repository guidelines](AGENT.md) |

## License

Third-party components carry their own licenses. This repository has no root-level `LICENSE`
file.
