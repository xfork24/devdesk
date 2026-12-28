# 领域服务运行时：合入 main 后的待办

2026-12-28，[加固计划](HARDENING.md)的开发项全部完成并合入 `main`。每一项只做过自己的功能验收。本页列出全量测试和[端到端验收](E2E-ACCEPTANCE.md)开始时要做的事，由维护者通知后执行，在 `main` 上进行。

## 两端行为的差异

维护者 2026-12-28 同意统一以下三处，已在 `main` 修改，用 [runtime_parity.py](../../../tests/entrypoints/runtime_parity.py) 在两端核对：

- 单独发起的必要子请求失败时，生产也告知父处理器，由它决定。处理器直接采纳失败的子请求时，父请求以子请求的错误结束。升级前已经发起的子请求按原来的规则结束。
- 因错误停住的请求由人取消后，开发 Host 也以 `cancelled` 结束，原因保留在 `error`。
- 处理器拒绝时，开发 Host 只为还没有结束的子请求重试。子请求都已结束的，请求立即失败。启动过工作流或承接委托的请求不变。

还有四处不同，没有改动，理由登记在[期望表](../../../tests/fixtures/parity/expected.json)的 `differences` 中，由维护者决定：

| 情形 | 开发 Host | 生产集群 | 建议 |
|---|---|---|---|
| 识别费用还没有核清时取消 | 进入 `cancelling`，核清后结束 | 拒绝，返回 `ocr_needs_reconciliation` | 统一为 `cancelling`，不必让人再取消一次 |
| 取消途中出现入账争议 | 没有对应场景 | 回到 `blocked`，等人处理 | 保留，写入手册 |
| 步骤失败时附带的 `progress` | 停在这一步 | 停在上一步 | 以生产为准 |
| 处理器使用契约没有声明的业务操作 | 以 `permission_denied` 失败 | 以 `invalid_type_ref` 停住 | 由内核判断，给出同一错误码 |

前两处没有实际运行过，依据是代码。

## 已知的失败

- `check-tool-definitions.py` 在合入前的 `main` 和本分支上都失败：硬编码的修订号有 11 处，基线是 10。
- `saga-isolation` 的 `skewed_clocks` 曾失败一次，重跑通过，原因没有查明。

## 全量检查

```bash
export DEVDESK_SDK="$PWD/sdk/domain"
./scripts/check/check-style.sh
cargo test --workspace --locked
node --test sdk/domain/tests/*.test.mjs
python3 scripts/check/runtime-suites.py --list      # 然后按组运行
./scripts/check/check.sh                            # 需要 Docker 与 Chromium
```

M0.3 在两侧测试都重跑之后勾选。

## 功能验收没有覆盖的部分

| 范围 | 待做 |
|---|---|
| 高可用 | `runtime_failover.py` 的 7 个用例，`crash --rounds 30`（AH-07），`standby --gone 300`（AH-09）；`runtime_takeover.py`；`runtime_saga_promotion.py --layout 2`；`runtime_objects.py outage --outage 300`（AH-10）；四小时运行（AH-18） |
| Agent 执行端 | `runtime_executor.py asks survives drains sealed misses refuses stops`。用真实模型测一单需要多次工具调用时每轮能完成几次调用。繁忙机器上容器启动用了 19 到 25 秒，默认授权 120 秒、单次调用 90 秒，第二次调用可能放不进同一轮 |
| 租户隔离 | 分离账号下的委托、受管发布和五阶段事务；分离账号的吞吐代价；核对任期时账号没有声明（`account_not_declared`） |
| 内核裁定 | 单节点上的入账争议与缺少程序包；开发 Host 的期限、暂停和工作流工单锚点。目前都只有单元测试 |
| 子请求 | `runtime_children.py builtin`，`upgraded`（需要旧版 Host）；`service_composition.py --decisions` 与 `--silent` |
| 配置检查 | `catalog` 与 `runtime_pool` 的多成员配置；Linux 上以 systemd 单元和 `/etc/devdesk/*.json` 运行 |
| 两端对照 | `runtime_parity.py tool order`；`planted`，需要以 `--features planted-rules` 构建的调试版 Host |
| 发布包 | `package.sh host sdk` 之后的 `runtime_package.py` |
| 环境 | Linux 与 x86_64、真实云对象存储、托管 PostgreSQL、GitHub CI、多节点扩容曲线 |
