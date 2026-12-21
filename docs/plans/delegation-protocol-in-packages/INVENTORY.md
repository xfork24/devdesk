# 委托协议责任盘点（D0）

2026-12-21。对应 [PLAN.md](PLAN.md) §5 D0。以源码为准，行号会漂移，按函数名查。

## 1. 通用委托核心（L0）

只经 `crates/host/src/domains/protocol.rs` 的 `DeliveryProtocol` 钩子接触具体协议。`scripts/check/check-architecture.py` 的 `delegation_protocol_errors` 守住这三个文件不出现入口名、服务类型名、`handoff::`、`release::`：

| 文件 | 职责 | 回归测试 |
|---|---|---|
| `domains/delegation.rs` | 入口发布（从包派生 `service_kinds`）、`query.workflow_delegation`、发单前校验 `validate_offer`、接单 `advance`、建工作 `begin`、回报、撤回、作答转发、材料转交 | `delegation/{cancel,chain,reuse,structured}_tests.rs`、`domains/tests.rs`、`report_dispatch_tests.rs` |
| `domains/delegation/service.rs` | 服务调用绑定原票、服务停止、服务作答、对外可见问题 | `delegation/service_tests.rs`、`services/*_tests.rs` |
| `domains/protocol.rs` | 钩子定义、注册表、`Trust`、`SOURCE_RECOVERY` | 经上面全部间接覆盖 |
| core `workflow/delegation/mod.rs` | 台账、`Entry`（含 `trust`、`service_kinds`）、发单、接收、更新 | core 单元测试 |

## 2. 协议钩子与原写死位置

| 钩子 | 原位置（按入口名判断） | 领域包协议实现 |
|---|---|---|
| `decorate_inspect` | `inspect` 直接调 `release::lifecycle::inspect`、`reuse::candidates` | 同左，仅服务形态 |
| `query_view` | `dispatch` 的 `view=reusable` | `reuse::candidates_for_root` |
| `answer_offer` / `resolve_offer` / `guard_plain_offer` / `offer_basis` | `domains/mod.rs::service_delegation_offer` | 复用、修复补全、接入根只能走受管入口、H1 授权与扩展重核 |
| `validate` | `handoff::validate` 在四处按名调用 | `handoff::validate`（含 `contract::validate`） |
| `admit` | `validate_package_request` 的 v2 分支 | 基线 head 核对、受托服务登记核对 |
| `preview` | 同上，`service::baseline` | `handoff/protocol.rs::baseline` |
| `shape_request` | `request_data` 的 v2 / extension 分支 | `contract::feature` 或扩展变更说明 |
| `before_start` / `preflight` | `begin` 里的 `recheck`、`validate`、`preflight` | 同左 |
| `before_receive` | `advance` 的 v2 分支 | 未绑定服务调用则等待；入口修订须一致 |
| `attach` | `advance` 的 `managed()` 分支 | 受管构建、签名、验收回执 |
| `link` | `inspect` 的 `repair_of` | 同左 |
| `public_question` | `service_question` 的 v2 分支 | 只公开 `@question` 或已签事实原文 |
| `check_service_call` / `bind_service_call` | `service.rs::validate`、`service_binding` 的 v2 分支 | 同左 |
| `keeps_reported_open` / `allows_requirement_change` | `service_stop`、`service_answer` 的 v2 判断 | 服务形态为真 |

## 3. 领域包协议（L2 规则，暂由 Host 内模块执行）

约 1.17 万行，全部在 `domains/handoff*` 与 `domains/release*`，只经 `handoff::PROTOCOLS` 注册进通用核心：

- **L2 规则**：`handoff/contract.rs`（H1 字段；服务类型改由包的 `delegation_kind` 决定）、`acceptance.rs`、`release/acceptance_criteria.rs`、`case_files.rs`、`coverage.rs`、`impact.rs`、`retests.rs`、`feedback.rs`。
- **L1 特权动作**：`handoff.rs` 的源码导出、`build_tree`、签名；`release/service_trial.rs`、`batches.rs`、`holdout.rs` 的隔离 Host 试装；`handoff/receipt.rs`、`release/receipt.rs` 的回执签发与采纳。
- **L0 通用**：`release/decisions.rs` 的签署与撤回、发布闸和排空。

## 4. 信任级别落点

- 入口 `trust` 由运营者发布时声明（工作台授权面板与 E2E 脚本声明 `internal`；通用入口表单默认 `external`）。
- 接收时 `entry_trust` 写入来源方原票（复用票随之复制）。
- `release/receipt.rs::adopt`：`internal` 入口跨平台升级仍采纳对方回执（记录回执所载工具链），`external` 要求工具链逐项一致；两者都要求验收标准、交付包、源码树绑定一致。

## 5. 尚未搬动

把 §3 搬进独立 L1 crate（`engineering.domain-package/1`）和把协议逻辑搬进包内处理器，需要跨项目的扩展 SPI（导出、构建、试装都要同时访问来源和受托两个项目）。现有 `PlatformExtension` SPI 只面向单项目，见 PLAN.md §8。
