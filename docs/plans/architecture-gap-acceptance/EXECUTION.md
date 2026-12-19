# 架构缺口验收执行记录

执行分支：`restore/cleanup-regressions`。对应联合清单 `docs/plans/joint-execution/PLAN.md` 的 P5。

## 1. 跑了哪些门

| 门 | 命令 | 结果 |
|---|---|---|
| 快门 | `scripts/check/check-gap.sh --fast` | 通过（约 24 s） |
| 中门 | `scripts/check/check-gap.sh --mid` | 通过。第一次暴露两处：`source_dependencies` 测试要求 lesson 索引排在 `-- Source dependency index.` 之前（已调整 `sql/project/schema.sql`）；`v65_entity_recovery.rs`、`workflows.rs` 仍断言基线 65（已改为 66） |
| 全量门 | `cargo test --workspace --locked --no-fail-fast` | 1513 通过、1 失败。失败项 `retry_reconciles_a_timed_out_feature_candidate_push_when_the_branch_is_absent` 是旧模拟与较新的“同父提交”租约逻辑不一致，已修模拟（`configured_workflows.rs`），`retry_` 系列 20/20 通过 |

`material_package` 测试因缺 `DEVDESK_TEST_PYTHON_RUNTIME` 被跳过，未验。

## 2. 构建与摘要

- Host：`target/debug/devdesk-host`，已签名（macOS）。
- Web Core 已重建。
- `target/web/software-development.zip` sha256 `635886b5849c9fa774a342a31a0d2946a311ef5e7017c8a4dbb49fab4446fc30`
- `target/web/domain-onboarding.zip` sha256 `0f1b4a57f95591e286034b7f7030ce94c9895dbd6ddc0b0c75c0317f663eca9f`
- 包内容未改，不升版本。

## 3. A4 实机脚本（真实 Host、Docker 已启动）

| 脚本 | 结果 |
|---|---|
| `service_signatures.py` | PASS |
| `service_composition.py` | OK |
| `domain_services.py` | 全 PASS |
| `service_handoff.py` | 全 PASS（内部评审、网站评审、内部审批、取消） |
| `service_races.py` | 全 PASS |
| `service_platform.py`（新增，B2/B3/B5） | 全 PASS：feed 游标页、令牌轮换与重叠、失败令牌限流（429）、webhook 登记规则 |

为适配“签署角色只由 Host 完成”（站点界面不再直接调 `respond`），修改了脚本而非产品：重启后重新绑定 `HostSigner.admin`、approver 动作走 operator 会话 `respond`、事件重放断言按夹具站点只保留最新 100 条。`service_platform.py` 首次限流断言失败，原因是脚本令牌前缀写成 `dd_`，Host 只把 `ds_` 视为 Bearer 令牌，属脚本假设错误。

## 4. 未验 / 部分

- P5-6：带编译密钥的 `package.sh host` 与 `material.process` 实机：需要 `DEVDESK_BUILTIN_EXTENSION_KEY_FILE`，未提供，**未验**。
- Linux bubblewrap：本机为 macOS，**未验**。
- webhook 真实 HTTPS 投递、真实网络 TLS：回环地址无法验证，只验了登记规则。
- B4 客户端：单测用假服务器；实机仅通过 feed 与限流间接覆盖，重试/分块续传/SSE 续传未在真实网络下验。
- 代码侧未完成项见 `docs/plans/architecture-gap-remaining/EXECUTION.md`（C11、lesson 提取驱动、lesson 注入与金丝雀回滚未在真实 Host 端到端跑过、P3 整体推迟）。
