# 架构改进进度（worktree `devdesk-arch`，分支 `feat/arch-l0-l1-collab`）

计划见 [architecture-gap-plan.md](architecture-gap-plan.md)。基于 `restore/cleanup-regressions` 的 `445dd51c`，没有提交。主工作区未改动。

## 已完成

| 步骤 | 内容 | 验证 |
|---|---|---|
| W1-0 | `check-architecture.py` 新增宽口径工程词汇 ratchet，基线 `engineering-wide-ratchet.json`，`--tighten-ratchet` 同时处理两个基线 | `check-architecture.py` 通过；`test_architecture_checker.py` 14 个通过 |
| W1-1 | SPI 改名：`ToolSemantics` 四个标志（`emits_verification_report`、`reports_external_verification_failure`、`supports_independent_check_authoring`、`preserves_workspace_continuation`）；`ReconciliationKind::{StatePublication, DeliveryFinalize}`，线上取值保持 `source_publication`、`delivery_merge`。宽 ratchet 251 → 232 | `cargo check --workspace --all-targets` 通过 |
| W2(f) | 新增 `DomainPackages::delegation_provider(entry)`；`release/lifecycle.rs` 不再写死 `software-development`；Web 面板不再写死包名，使用 Host 返回的 `provider_domain`；删除 `KNOWN_DOMAIN_REFERENCES` 的例外 | `cargo check -p devdesk-host` 通过；架构检查通过 |
| W3-2 | `services/store.rs` 新增 `EVENT_TYPES`，`save` 里 `debug_assert!` 校验 | `cargo test -p devdesk-host` 通过 |
| W3-1（部分） | 决定记录增加 `assurance`（`host_session` 或 `bearer_grant`），出现在快照 `decisions` 里 | 同上 |
| W3-3 | 新增 `schemas/service-api.schema.json`（回执、快照、事件、错误、HTTP 状态表）；打进 SDK 包的拷贝清单；Host 单测核对事件类型清单与错误状态表和 schema 一致 | `services::` 31 个测试通过 |
| W3-4 | `/service/chunk`、`/service/file`、`/service/events` 在请求头 `X-DevDesk-Error-Version: 2` 时按错误码返回 400/401/404/409/410/429/503（503 带 `Retry-After`），不带头保持 403 | `http.rs` 3 个新单测；`rpc_contract_inventory.py` 通过（登记 `request.progress`） |
| W4-3 | `ImprovementPolicy.require_human_decision`（默认 false，false 时不出现在冻结的策略 JSON 里，旧策略字节不变）。`requires_human_decision()` 统一了 `driving.rs`（2 处）和 `adoption.rs` 的采用闸门：个人方法未开 `auto_adopt` 或策略要求人工决定时，采用都等待 `workflow.improvement.decide`。平台发布不适用（它没有操作员决定状态）。`rpc.schema.json` 加了同名可选字段 | `improvement/tests.rs` 新增 1 个单测；全量测试见下 |
| 文档 | `docs/design/reference/domain-service-api.md` 增加结果、事件、错误契约和 `assurance` 说明；`docs/crates/*/files.md` 用 `check-docs.py --write` 重新生成 | `check-docs.py` 只剩 3 条既有的失效链接 |

## 决定与偏差

- **没有禁止 bearer 签发签署角色。** `domain_services.py`、`service_signatures.py`、`service_composition.py`、`service_handoff.py`、`service_races.py` 以及 `composition_tests.rs` 都依赖"站点为每个经理签发 approver token"这一已支持的模式。直接禁止会让这些端到端用例失效，并改变产品行为。本轮先记录 `assurance`，是否禁止、用什么替代路径（跳转到 Host 会话、签名断言）需要维护者决定。
- 主 checkout 里有未提交的修改（`auto_planning.rs`、`core/lib.rs`、`domain/workflow/auto_plan.rs`、软件开发包目录），不在本 worktree 里。

## 待做

W1 其余步骤、W2 (a)–(e)(b)、W3 的 schema、错误码、feed、SDK、webhook、W4、整链脚本化回归。
