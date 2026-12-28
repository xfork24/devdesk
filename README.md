# DevDesk

**A platform for building industry workflows as domain services, and for running them in production.**

**English** · [简体中文](README.zh-CN.md)

A piece of industry work, such as turning site photos into a daily report, reviewing an expense, or taking in a development request, becomes a *domain service* in DevDesk. It has defined inputs and outputs, a version, delivery conditions and approval rules, and it is carried out by agents, deterministic tools and people together. Services live in a domain package. You model, build and accept the package on a local development Host, sign it, and deploy it to a production cluster where websites, business systems and other services call it.

The platform carries no industry knowledge. It handles what every domain needs and few can afford to build well: scheduling, permissions, evidence, human decisions, failure recovery, and external operations such as charging a card or shipping goods.

- [What DevDesk is for](#what-devdesk-is-for)
- [From business need to production](#from-business-need-to-production)
- [Core abstractions](#core-abstractions)
- [Four layers and how to extend them](#four-layers-and-how-to-extend-them)
- [Runtime](#runtime)
- [Architecture choices](#architecture-choices)
- [Quick start](#quick-start)
- [Build a domain service](#build-a-domain-service)
- [Deploy to production](#deploy-to-production)
- [Current status](#current-status)
- [Repository and documentation](#repository-and-documentation)

## What DevDesk is for

DevDesk is for teams that want agents to take part in real business work, where results are delivered, someone is accountable, and a failure has to be explained and resumed. A chat with a model leaves three problems open:

| Problem | What DevDesk does |
|---|---|
| The model says "done" but nothing proves it | A step completes on a test report, a tool receipt, a record in the target system, or a person's signature |
| The model, prompt or workflow changes midway, so a failure cannot be reviewed | Configuration, package and contract are frozen at start. Retries and recovery use the same basis |
| A crash or timeout leaves it unclear whether an external operation happened | Intent is recorded before execution. An unknown result is looked up under its original identity and is never blindly resent |

It is two things at once:

- **A development platform.** Two built-in packages, domain onboarding and software development, use agent teams to help with interviews, modelling, coding, testing and trials. You can also skip them and write packages directly with the SDK.
- **A runtime platform.** The same executable runs as a cluster that accepts business requests, takes over from failed nodes, rolls out versions gradually and tracks external business transactions.

It is not a general chat application, and it does not ship ready-made rules for any industry.

## From business need to production

```mermaid
flowchart LR
  subgraph Dev["Development Host"]
    A["Interview and model"] --> B["Sign requirements"] --> C["Build and test"] --> D["Trial and accept"]
  end
  D --> E["Signed ZIP"] --> F["Preflight"]
  subgraph Prod["Production cluster"]
    G["Distribute and roll out"] --> H["Serve business requests"]
  end
  F --> G
  H -.->|"Approved failures and feedback"| A
```

1. **Interview and model.** Business users describe the work in plain language with real material, and confirm readable rules, workflows and examples.
2. **Build and test.** Rules become a service contract and handlers. Add workflows, roles and skills when several roles have to cooperate.
3. **Trial and accept.** The package runs in isolation on real material, and business users sign off.
4. **Sign and preflight.** The signed package is checked against the target's capabilities and grants, so gaps show up before deployment.
5. **Distribute and roll out.** A new version is staged, then promoted by percentage once nodes are ready. Accepted requests stay on their original version.
6. **Feed back.** Failure records approved for export return to development as input for improving skills, workflows or the platform.

## Core abstractions

```mermaid
flowchart TB
  Pkg["Domain package<br/>signed ZIP"] -->|"declares"| Svc["Domain service<br/>contract + integer version"]
  Svc -->|"accepts"| Req["Service request<br/>request_id"]
  Req -->|"advances step by step"| H["Handler<br/>(input, state, receipt) → (state, effect)"]
  H -->|"file, material, complete"| Out["Delivery"]
  H -->|"interaction"| Person["A person's answer or approval"]
  H -->|"transaction"| Biz["External business operation"]
  H -->|"workflow"| WF["Workflow"]
  WF --> Team["Role + Capability = Agent<br/>tools, sub-workflows, people"]
  Team -->|"checked against Delivery and Spec"| Out
```

| Abstraction | Meaning |
|---|---|
| **Domain package** | The unit of release and signing. Holds services, business objects, roles, workflows, specs, handlers and optional pages |
| **Domain service** | One piece of work offered to callers. Its contract states inputs, outputs, interaction modes, allowed operations, dependencies and transactions |
| **Service request** | One accepted call. Deduplicated by `request_key`. It can be queried, answered, cancelled and collected, and it ends exactly once |
| **Handler and effect** | A handler is a stateless function that can only return what it wants to happen next. The platform decides whether to do it and writes the result as a receipt |
| **Checkpoint** | The recoverable state saved with each commit. Any compatible node can continue from it |
| **Workflow** | A directed graph of steps. A step is an agent, a tool, a sub-workflow or a control step, driven by people, rules or a supervising agent |
| **Role, Capability, Agent** | A Role states responsibilities. A Capability combines a model, Harness, tools and skills. An Agent binds the two |
| **Delivery, Spec, Standard** | The structure of a deliverable, the rules its content must pass, and a fixed set of workflows and specs that belong together |

All configuration is referenced as `identity:revision` and frozen when work starts. See the [data model](docs/design/domain-model.md) and [glossary](docs/design/glossary.md) (most documentation under `docs/` is in Chinese).

## Four layers and how to extend them

| Layer | Responsible for | Location |
|---|---|---|
| **L0 · Kernel** | Projects and entities, configuration, scheduling, agent sessions, permissions, evidence, the domain service protocol, storage, shared Web components | `crates/`, `kernel/core`, `web/` |
| **L1 · Reusable capabilities** | Operations without business meaning: file workspaces, Git and pull requests, test runs, OCR, document and spreadsheet processing | `crates/engineering*`, `extensions/`, `sdk/domain/lib/materials` |
| **L2 · Domain services** | Business objects, rules, workflows, handlers, delivery conditions | `plugins/` or a separate repository |
| **L3 · Domain frontends** | Submission, progress, review, approval, collection | Pages in the package, external websites, mobile apps |

Calls go from L3 to L2, then to L0 and the L1 capabilities the package declares. Work does not depend on a page being open, and one service can have no frontend or several.

**Extending L2** is the usual case: write a domain package and leave the kernel alone. Business rules stay in the package, which names the capabilities it needs and never contains addresses or credentials.

**Extending L1** is for a missing reusable operation. Capabilities register behind a versioned interface such as `engineering.git/1`, and a package must declare them in `requires.extensions`. A new one can be compiled into the Host or shipped as a signed extension in its own process. [`material.document/1`](extensions/material-document/README.md) is an example of the latter.

**Changing L0** is only for a missing domain-neutral mechanism. Kernel source may not name any domain package or industry term, and an [architecture check](scripts/check/check-architecture.sh) enforces this.

A package meant for production cannot declare `requires.extensions`. Work that needs Git or engineering containers stays on the development Host.

See the [platform architecture](docs/design/domain-platform.md) and the [external L1 contract](docs/crates/devdesk-core/domain-protocol-and-extensions.md#5-外部-l1-扩展).

## Runtime

DevDesk has one executable, `devdesk-host`. It starts as a development Host by default, and `--role` starts a production role.

```mermaid
flowchart TB
  subgraph Dev["Development Host · one process"]
    DH["Workbench, workflows, agents, trials"] --> SQ[("SQLite and local files")]
  end
  subgraph Prod["Production cluster"]
    App["Business application"] --> C["Control<br/>accept, interact, release"]
    C --> PG[("PostgreSQL")]
    C --> S3[("Object storage")]
    R["Runtime<br/>execute steps"] --> PG
    R --> S3
    AD["Adapter<br/>dispatch and look up"] --> PG
    AD --> Ext["Payment, inventory and other systems"]
    AG["Agent executor<br/>sandboxed model turns"] --> C
  end
  K["Shared execution kernel · crates/core"]
  DH -.-> K
  C -.-> K
  R -.-> K
  AD -.-> K
```

Besides the long-running service roles (`control`, `runtime`, `adapter`, `agent`), offline operational commands are provided via `--role preflight` (configuration check, deployment preflight, and offline replay), `--role migrate` (PostgreSQL schema upgrades and tenant DB account isolation), and `--role import-rsi` (importing approved production evidence into a development dataset).

| | Development Host | Production cluster |
|---|---|---|
| Purpose | Modelling, development, workflows and agents, trials, acceptance | Serving business requests |
| State | SQLite. One process owns a dataset exclusively | PostgreSQL and object storage. Processes keep no business state |
| Packages | Any domain package, several active at once | Public services in signed packages, without host extensions |
| Recovery | Continues from the dataset after a restart | Another node continues from the checkpoint after the lease expires |
| External operations | Stop at "authorization required" | Dispatched, looked up and compensated by the Adapter through a ledger |

**One package, one set of decisions.** Step progression, capability checks, error classification and transaction rulings live in `crates/core`. The development Host and the cluster call the same code and differ only in storage and execution rights.

**The database decides who may execute.** The cluster elects no leader. The executor of each request holds a lease, and every commit checks its epoch, step number and write generation, so results from a stale node are rejected.

**External operations have their own ledger.** Each one is identified by a business key and goes through approval, permit, dispatch and evidence. When several systems must cooperate, a Saga declares dependencies and reversing actions. Target systems must support idempotency, lookup and closing an attempt.

See the [runtime architecture](docs/design/domain-service-runtime.md).

## Architecture choices

| Choice | Reason | Cost |
|---|---|---|
| Single process with SQLite for development, several roles with PostgreSQL for production | Development needs no database setup, and production nodes are replaceable | Two storage adapters, kept consistent by running the same package on both |
| Handlers are stateless and only return effects | The platform can intercept, authorize, replay and take over every step | State that spans calls must be modelled explicitly |
| Record intent, execute, then reconcile | The real outcome can be established after a crash | Every kind of external operation needs a way to be looked up |
| One write authority, no home-grown consensus | Execution rights are decided in a single database transaction | Failover depends on an external PostgreSQL high-availability setup |
| No two-phase commit across systems | External systems rarely support it | Failures rely on compensation, and irreversible operations need a person |
| Configuration is published as revisions and frozen at run time | Runs, retries and audits can restore their original basis | Old and new revisions coexist, and updates must be adopted explicitly |
| Business rules live only in domain packages | One kernel serves different industries | Generic interfaces have to hold up across several domains |

## Quick start

`rust-toolchain.toml` and `.nvmrc` pin Rust and Node.js. Use Python 3.13, as CI does. Docker is required for agents, tests and ESM handlers.

```bash
python3 -m venv .venv && .venv/bin/pip install -r scripts/check/requirements.txt
```

```bash
./scripts/dev/dev.sh --data ./data --port 4317
```

The script builds Web Core and the Host, packs and enables the two built-in packages, and starts the development Host. On macOS the first run installs a local signing identity for Keychain access. Open <http://127.0.0.1:4317> for the workbench.

With packaged artifacts:

```bash
./devdesk-host --data ./data --web-dir ./devdesk-core-web-0.6.0
```

Without `--web-dir` the Host serves only its API. The [development Host guide](docs/design/run-binary.md) covers model credentials, image preparation, remote access and upgrading an existing dataset.

## Build a domain service

```bash
export DEVDESK_SDK="$PWD/sdk/domain"
sdk() { node "$DEVDESK_SDK/cli/devdesk-domain.mjs" "$@"; }

sdk init work-requests ./work-requests
sdk add-service intake ./work-requests
sdk check ./work-requests
sdk test ./work-requests
```

Each service is a directory. `service.json` holds the contract and `src/handler.mjs` the handler. The service below delivers directly in silent mode and asks a person to review first in interactive mode:

```js
function process({ mode, input, state, receipt }) {
  const text = input.text.trim();
  if (mode === "none") {
    return { state: null, effect: { kind: "complete", files: [], result: { text, reviewed: false } } };
  }
  if (!state) {
    return {
      state: { asked: true },
      effect: { kind: "interaction", role: "reviewer", message: text, actions: ["accept", "reject"] },
    };
  }
  if (receipt.action === "reject") return { state, effect: { kind: "fail", message: "rejected by reviewer" } };
  return { state, effect: { kind: "complete", files: [], result: { text, reviewed: true } } };
}

export const handlers = { "work-requests.intake.process": process };
```

To match, add `interactive` to `modes` in the contract, declare the reviewer's actions and answer format in `interactions`, and add `reviewed` to `output_schema`. No process is held while waiting. When the answer arrives, the handler is called again with a `receipt`.

| In the package | Contents |
|---|---|
| `domain.json` | Package ID, version, required interfaces and extensions |
| `services/<service>/` | Contract, handler, fixtures and tests |
| `shared/` | Code used by several services |
| `entity-types/`, `catalog/` | Business objects, roles, skills, workflows, deliveries and specs |
| `ui/`, `web/` | Optional bundled pages |

Hot-reload into a running development Host:

```bash
sdk dev ./work-requests --url http://127.0.0.1:4317 --watch
```

Build and sign:

```bash
sdk keygen --out-private ./publisher.pem --out-public ./publisher.pub
sdk build ./work-requests --out ./work-requests.zip --sign-key ./publisher.pem --key-id my-key --publisher "My Team"
```

Keep the private key on the build machine and out of the repository. Import the ZIP in the workbench's domain management page, review and activate it, then try it in a project. See the [developer guide](docs/onboard/README.md) for the full tutorial, and [domain onboarding](docs/plugins/domain-onboarding.md) for the process that involves business users.

## Deploy to production

Production needs PostgreSQL, S3-compatible object storage and a gateway that terminates TLS. A deployment scope is one environment, one tenant, one project and one version of one public service. Several services can share a process.

**1. Validate configuration and preflight.** Check each deployment file offline first, then verify trust, grants and dependencies for the signed package against the target configuration.

```bash
./devdesk-host --role preflight --config /etc/devdesk/runtime.json --for runtime
sdk preflight ./work-requests.zip --host ./devdesk-host --target ./target.json --inventory
sdk preflight ./work-requests.zip --host ./devdesk-host --target ./target.json
```

**2. Start the roles.** Each role has its own private configuration file with mode `0600`. Concurrency, quotas, tokens, publisher keys and stall thresholds are only the initial values: [change them while the service runs](docs/runtime/operations.md#配置变更). Routing, targets, dependencies and several other settings [are fixed at first start](docs/runtime/deployment.md#配置文件与现行规则), so decide them before initializing the database. Nodes that run ESM handlers need a container engine and the handler image pulled in advance. On Linux, [install the shipped systemd units](docs/runtime/deployment.md#在-linux-上安装).

```bash
DEVDESK_CLUSTER_CONFIG=/etc/devdesk/control.json ./devdesk-host --role control --port 4318
```

```bash
DEVDESK_CLUSTER_CONFIG=/etc/devdesk/runtime.json ./devdesk-host --role runtime
```

If a service uses a Saga, also start `--role adapter`, which holds the credentials for external systems. If it runs managed agent turns, also start `--role agent`.

**3. Submit a request.** Callers use a stable `request_key`. After a lost connection, the same key returns the original result.

```bash
curl -fsS http://127.0.0.1:4318/rpc \
  -H "Authorization: Bearer $REQUESTER_TOKEN" -H 'Content-Type: application/json' \
  --data '{"jsonrpc":"2.0","id":1,"method":"service.submit","params":{"project_id":"<project>","service":"work-requests.intake","version":1,"request_key":"order-001","interaction_mode":"none","input":{"text":"hello"}}}'
```

**4. Release new versions.** A managed release goes through distribute, stage, node readiness, partial rollout and full promotion. A rollback affects only later requests. Business operations that already happened are reversed through compensation.

| Task | Manual |
|---|---|
| Write configuration, set up a gateway, deploy several services | [Deployment](docs/runtime/deployment.md) |
| Validate deployment files offline and browse the schema field table | [Configuration check & fields](docs/runtime/configuration.md) |
| Preflight, trust, rollout, rollback, platform upgrades | [Releases](docs/runtime/releases.md) |
| Bind OCR, models, agent roles and quotas | [Capabilities](docs/runtime/capabilities.md) |
| Deploy the Agent executor and model gateway | [Agent executor](docs/runtime/agent-executor.md) |
| Connect payment, inventory and other systems | [Business transactions](docs/runtime/transactions.md) |
| Node takeover, database failover, backups and tenant DB accounts | [Storage and recovery](docs/runtime/storage-and-recovery.md) |
| Health checks, alerts, diagnosis, offline replay, evidence export | [Operations](docs/runtime/operations.md) |

## Current status

Version 0.6.0.

- The production cluster has been verified locally with isolated processes, containerized PostgreSQL 17, MinIO and simulated business targets, and on an Ubuntu 24.04 arm64 VM for Linux systemd deployment and reboot recovery. x86_64 hosts, separate physical machines, real merchants or ERPs, cross-site failover and production capacity have not been verified — test them in the target environment before going live.
- The two built-in packages declare engineering extensions and run only on the development Host.
- PostgreSQL row-level isolation can be enforced by declaring [per-tenant database accounts](docs/runtime/storage-and-recovery.md#数据库账户与租户隔离); with a single shared database account, scopes are logically isolated only, and object storage and the development Host have no organization-level isolation. Use separate datasets, or separate databases, buckets and keys, for different customers.
- Development data is not converted into production data automatically. Moving an existing business over needs its own import plan.

## Repository and documentation

| Directory | Contents |
|---|---|
| `crates/` | Seven Rust crates. See [layers and dependencies](docs/design/layers.md) |
| `kernel/`, `permissions/` | Built-in configuration, engineering extension definitions and permission assets |
| `plugins/` | Built-in packages: [domain onboarding](docs/plugins/domain-onboarding.md) and [software development](docs/plugins/software-development.md) |
| `extensions/` | L1 extensions that run in their own process |
| `sdk/` | Domain SDK and the JavaScript client for domain services |
| `web/` | Web Core, Web SDK and Kit |
| `schemas/`, `sql/` | JSON Schema contracts and database structure |
| `scripts/`, `tests/` | Build, check and operations scripts, and tests |

| Goal | Start here |
|---|---|
| Understand the design | [System overview](docs/design/overview.md) |
| Develop a domain service | [Developer guide](docs/onboard/README.md) · [SDK reference](docs/sdk/README.md) |
| Deploy and operate | [Runtime manual](docs/runtime/README.md) |
| Call a service from another system | [Domain service API](docs/design/reference/domain-service-api.md) |
| Work on the kernel | [Repository guide](AGENT.md) · [Crate guide](docs/crates/README.md) · [Test index](tests/README.md) |
| Everything else | [Documentation home](docs/README.md) |

Common build and check commands:

```bash
cargo test --workspace --locked
./scripts/check/check-style.sh
./scripts/release/package.sh host web sdk
```

Release artifacts go to `dist/`. The full local check is `./scripts/check/check.sh`. The [test index](tests/README.md) lists its prerequisites.

## License

Third-party components carry their own licenses. The repository has no root-level `LICENSE` file.
