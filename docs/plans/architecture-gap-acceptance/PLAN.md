# W1–W4 验收计划

> 2026-12-19 起按 [三计划联合执行清单](../joint-execution/PLAN.md) 逐项执行，记录写回本目录。

配套文档：[遗留工作执行计划](../architecture-gap-remaining/PLAN.md)、[进度](../../architecture-gap-progress.md)、[设计](../../architecture-gap-plan.md)。

## 0. 原则：慢的不挡路

上一轮的验收方式（每次改完跑全量 `cargo test --workspace`，约 25–90 分钟，其中 `configured_workflows` 一个二进制就要 15–20 分钟）不可持续。本计划把验收分成四道门，**日常只过快速门，其余在后台跑、事后看结果，不等待**。

| 门 | 何时跑 | 目标耗时 | 是否阻塞交付 |
|---|---|---|---|
| 快速门 | 每个提交前 | 5–8 分钟（估计，首次固化时实测） | 是 |
| 中门 | 每个阶段结束、合并前 | 约 15–20 分钟（估计） | 是 |
| 全量门 | 合并前一次、发布前一次，后台跑 | 25–90 分钟（已实测） | 合并前是，其余否 |
| 实机门 | 发布前 | 取决于环境 | 仅发布 |

耗时说明：全量门的数字来自本轮实测；快速门和中门是估计值，固化脚本时会实测并回填。

## 1. 快速门

只验“这次改动碰到的部分”。每个提交前必须全绿。

**固定部分**（不管改了什么）：

```bash
cargo fmt --all --check
cargo clippy --workspace --all-targets --locked -- -D warnings
python3 scripts/check/check-architecture.py
python3 scripts/check/check-docs.py        # 只允许 3 条既有的失效链接，都指向 docs/plans
python3 tests/entrypoints/rpc_contract_inventory.py
```

**按改动选择**（只跑用到的）：

| 改了什么 | 追加的命令 |
|---|---|
| `crates/domain`、`crates/spi` | `cargo test -p devdesk-domain -p devdesk-spi --locked` |
| `crates/core` | `cargo test -p devdesk-core --locked --lib` |
| 委托、票据、线程 | `cargo test -p devdesk-core --locked --lib delegation::` 与 `cargo test -p devdesk-host --locked delegation::` |
| H1/H2 闸门、`return_target` | `cargo test -p devdesk-host --locked gates` |
| 外部扩展、内置扩展 | `cargo test -p devdesk-adapters --features test-fixtures --test builtin_extensions --test extension_spi --locked` 与 `cargo test -p devdesk-engineering-adapters --test external_tool_workflow --locked` |
| 工程扩展角色声明 | `cargo test -p devdesk-engineering --locked` |
| 领域包目录、`domain.json`、worker | `python3 plugins/domain-onboarding/build.py /tmp/onboarding-check.zip`、`./scripts/check/check-defaults.sh`、`python3 scripts/check/configuration_usage.py`、`node --test tests/entrypoints/service_lifecycle_reducer.mjs` |
| Web | `./scripts/check/check-style.sh` 与 `node scripts/check/check-web-boundaries.mjs` |
| `schemas/`、RPC 合同 | 固定部分里的 `rpc_contract_inventory.py` 已覆盖 |

**已知基线**：`service_lifecycle_reducer.mjs` 里有 1 个起点就失败的用例（见遗留计划 A1），在它被处理前，快速门对该文件的通过标准是“只有这 1 个失败”。

## 2. 中门

阶段结束或合并前跑，不含最慢的二进制。

```bash
cargo test --workspace --locked --lib --bins
cargo test -p devdesk-adapters --features test-fixtures --locked --tests
cargo test -p devdesk-engineering --locked
cargo test -p devdesk-host --locked
```

目的是覆盖“所有单元测试加主要集成测试”，把 `configured_workflows`（约 15–20 分钟）留给全量门。第一次执行时我会把确切清单固化成 `scripts/check/check-gap.sh`（带 `--fast`、`--mid`、`--full` 三个参数），之后用脚本，不再手敲。

## 3. 全量门

```bash
DEVDESK_TEST_PYTHON_RUNTIME=<python 运行时目录> cargo test --workspace --locked --no-fail-fast
```

- 通过标准：所有 `test result` 行为 0 failed。上次基线：76 个测试二进制、1406 个通过、0 失败（在链式测试加入之前）。
- 已知的负载敏感用例：`configured_workflows` 里偶发失败，单独或整二进制重跑可过，不算失败，但要记录。
- 在后台跑，不占用交付节奏；结果出来前，后续工作可以继续，只是**合并要等它**。
- 需要真实 Host 二进制的 Python 脚本（`scripts/check/check-domain-onboarding.sh`，约 40 个脚本）单独跑，需要 Docker、Chromium 或真实二进制，**这一轮从未跑过**，列在实机门。

## 4. 实机门（发布前）

| 项 | 命令或做法 | 谁能做 |
|---|---|---|
| 真实 `package.sh host` 的构建、签名与内置扩展打包 | 设置 `DEVDESK_BUILTIN_EXTENSION_KEY_FILE`、`DEVDESK_BUILTIN_EXTENSION_KEY_ID`、`DEVDESK_PYTHON_RUNTIME` 后运行 `./scripts/release/package.sh host` | 我可以做；密钥由你提供 |
| 带编译密钥的真实 Host 启动并服务 `material.process` | 起 Host，调用一次 `inspect`，确认走的是扩展而不是 SDK | 我可以做 |
| 文档扩展在 Linux bubblewrap 沙箱下运行 | 在 Linux 机器上复跑 `material_package_tests` | 需要 Linux 环境 |
| 域接入 Python 整链脚本 | `./scripts/check/check-domain-onboarding.sh` | 需要 Docker、真实 Host 二进制和 Chromium |
| 真实模型版 | `./scripts/check/check-live.sh` | 需要模型凭据，**不进门禁** |

## 5. 各工作包的验收标准

“门”一列表示该条在哪道门验证。

### W1 L0/L1

| 条目 | 通过标准 | 门 |
|---|---|---|
| 架构检查 | `check-architecture.py` 输出 OK；宽 ratchet 不增加（当前 48 文件 / 170 处），深 ratchet 不增加（2 / 3）；只许收紧，不许放宽 | 快速 |
| 组合根 | 只有 `crates/host/src/composition.rs` 点名 `devdesk_engineering*`；`cargo build --locked --no-default-features -p devdesk-host` 通过 | 中 |
| 证据角色用途（W1-4 小版本） | core 内不再有按字面量取证据名的调用；工程扩展声明的角色名都在随包的 feature-development v22 里（`cargo test -p devdesk-engineering`） | 快速 |
| `satisfies` 版本协商 | spi 4 个单测、`builtin_extensions` 的 `an_upgraded_extension_answers_for_the_version_it_replaces` 与 `a_manifest_may_only_claim_lower_distinct_versions` 通过 | 快速 |
| 开放交付格式 | `file` 与 `x.<ext>/<name>` 的 domain 单测通过；`rpc.schema.json` 的格式枚举与正则存在 | 快速 |
| 外部扩展桥 | `external_tool_workflow` 全部通过，含并发、超时、多文件、`host.material.read/put` | 快速 |
| 材料处理迁移 | host 的 `material_seam`、`material_chain`、`material_recovery` 通过；`material_package` 在设置 `DEVDESK_TEST_PYTHON_RUNTIME` 时通过 | 中 |
| 内置扩展自动启用 | `builtin_extensions` 的 6 个测试通过；`cargo test -p devdesk-adapters --lib builtin` 通过（带与不带 `DEVDESK_BUILTIN_EXTENSION_KEYS`） | 快速 |
| 真实发布构建 | 见实机门 | 实机 |
| 验收 1、2 专项用例（遗留计划 D12） | 未做。通过标准：同一扩展 `/1` 与 `/2` 并存，两个包各自解析到需要的版本；进程外示例 L1 经领域包声明后被工作流调用成功，且不改 core 和 host | 中 |

### W2 协作

| 条目 | 通过标准 | 门 |
|---|---|---|
| (f) 去硬编码 | 架构检查里 `KNOWN_DOMAIN_REFERENCES` 不含 `lifecycle.rs`；`DomainPackages::delegation_provider` 的使用点编译通过 | 快速 |
| (c) 票据绑定发起步骤 | core 的 `a_ticket_outlives_a_plan_change_that_keeps_the_step_that_issued_it` 通过；旧票据（无 `node`）仍按严格相等 | 快速 |
| (a) 线程与结构化提问 | core `thread` 6 个单测；host `structured_tests` 5 个、`chain_tests` 3 个；`rpc.schema.json` 的 `answer` 参数含 `choice`、`refs` | 快速 |
| (e) 验收退回建模 | host `gates` 的 `a_return_may_go_to_the_model_only_where_the_package_routes_it`；Node 的两个新用例；`domain-onboarding` 包可构建；`check-defaults.sh` 与 `configuration_usage.py` 通过 | 快速 |
| (d)(b) | 未做，不验收 | — |
| 整链场景（计划 4.4 的 7 步） | **目前无法自动验收**：缺“两项目加真实领域包加注入 Harness”夹具。在夹具建好前，验收口径是“上面各条单项通过”，**不得对外宣称整链已验证** | 夹具建好后进中门 |

### W3 L3 契约

| 条目 | 通过标准 | 门 |
|---|---|---|
| 事件类型常量 | host `services::` 单测通过（`save` 在 debug 构建里校验事件类型） | 快速 |
| `service-api.schema.json` | host 单测核对事件类型清单与错误状态表和 schema 一致；SDK 拷贝清单包含该文件 | 快速 |
| 错误码协商 | `http.rs` 的 3 个单测；不带 `X-DevDesk-Error-Version` 时行为不变（仍 403） | 快速 |
| `assurance` | 快照 `decisions` 含 `assurance`；`domain_services.py` 等脚本仍通过 | 实机（脚本） |
| 签署角色仅限 Host（B1） | host `composition_tests` 的 `no_service_token_can_carry_a_signing_role`、`a_token_issued_before_signing_roles_were_withdrawn_still_cannot_sign` 通过；旧令牌调 `respond` 返回 `permission_denied` 且请求状态不变 | 快速 |
| Host 深链（B6） | `the_signing_link_names_the_request_and_nothing_secret` 通过；`rpc_contract_inventory.py` 通过（含 `service.interaction_link`）；`service-api.schema.json` 有 `ServiceInteractionLinkResult` | 快速 |
| B1/B6 脚本 | `domain_services.py`、`service_composition.py`、`service_handoff.py`、`service_signatures.py`、`service_races.py` 通过。**尚未运行**，其中 `service_signatures.py` 缺会签三段，由遗留计划 A5 的 Rust 测试补 | 实机 |
| 待做项（feed、轮换、SDK、webhook、IdP 断言） | 每项交付时按遗留计划第 3 节的验收写进本表 | — |

### W4 经验与 RSI

| 条目 | 通过标准 | 门 |
|---|---|---|
| `require_human_decision` | `improvement/tests.rs` 新增用例通过；字段默认 false 时冻结的策略 JSON 与旧版字节一致 | 快速 |
| 待做项（C1–C13） | 每项交付时补：C1 的黄金 JSON 往返测试必须**先于重构提交**；C6 的 SQLite 基线升级必须有“旧库被拒绝”的测试；C7 必须有“lesson 排序漂移不触发 `experience_revoked`”的测试 | — |

## 6. 验收记录

每次验收在 `architecture-gap-progress.md` 对应行的“验证”列写三样：**跑了哪道门、结果、没跑什么**。例如：“快速门通过；中门、全量门未跑”。规则：

1. 没跑的必须写出来，不写“已验证”。
2. 全量门的结果在出来后回填，不阻塞提交。
3. 失败要写清是新引入还是基线已有。

## 7. 现在的验证状态（诚实版）

| 内容 | 状态 |
|---|---|
| `b00ea068`（内置扩展、`satisfies`、开放格式） | 全量门通过（1406 通过，0 失败），再加合并后的定向测试 |
| W1-4 小版本、W2 (c)(a)(e)、链式测试 | 编译、clippy、架构检查、领域包构建通过；定向测试通过（host 的 `delegation::` 10 个、`gates` 9 个，core 的 `delegation::` 23 个，Node 新用例 2 个）；全量门在这批改动**大部分**完成后跑过一次，0 失败，但**不含**后加的链式测试和 `issuer_in_plan` 测试，这些只跑过定向测试 |
| B1/B6 | 编译、host clippy、架构检查、`rpc_contract_inventory.py`、`composition_tests` 10 个通过。5 个 Python 脚本只做了 `py_compile`，**没有运行** |
| 最后一次 fmt / clippy 复查 | 提交前补跑快速门的固定部分，结果见提交说明；全量 `cargo test` 在 B1/B6 与链式测试之后**没有重跑** |
| 中门、实机门 | 没跑 |
