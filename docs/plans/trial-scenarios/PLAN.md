# 试装器自动运行平台场景

问题：已签条款常要求“取消不留文件”“制表失败不占号”“他人不能取件”这类结论。试装器只跑公开用例，这些结论一直由操作员写脚本代测再贴回流程（D‑08）。

## 做法

1. 公开用例全部通过后，试装器（`sdk/domain/lib/materials/service_scenarios.py`）在同一个隔离 Host 里接着跑平台场景。每个场景用新的试装项目，从零状态开始。
2. 场景由契约和公开用例的实际结果推出，不加声明字段。用第一条公开正例作基准输入，它的已签预期同时用来判断“没有交付的请求不影响下一件”。
3. 场景只核对平台通用的事。业务取值、是否允许空号等仍由已签条款和评审判断，场景只给出状态前后值。

| 场景 | 适用 | 核对 |
|---|---|---|
| `repeat` 同一输入再次办理 | 有业务写入 | 第二件办结或由服务明确拒绝，首件的状态、答复和文件不变 |
| `cancel_before_write` 写入前取消 | 有业务写入 | 结束为已取消，无文件可取，状态不变，下一件按已签预期交付 |
| `cancel_before_delivery` 交付前取消 | 全部 | 已生效的写入保留，未交付的文件不列出、不能下载，下一件正常 |
| `cancel_while_waiting` 待确认时取消 | 公开用例走到待确认 | 同上，状态不变，过期答复被拒 |
| `file_not_stored` 文件无法保存 | 交付文件 | 不办结、不交付、可重试，取消后的下一件按已签预期交付 |
| `recognition_unavailable` 识别引擎无响应 | 使用识别 | 可重试、无写入、无交付，恢复后同一请求办结 |
| `other_subject` 他人访问 | 全部 | 他人读取、列出、取件、作答、取消均被拒，申请人可以 |
| `disguised_upload` 伪装文件 | 接收文件 | 以 `invalid_material` 拒收，不产生请求 |
| `damaged_upload` 损坏的图片 | 公开用例提交 PNG 或 JPEG | 样例截断后以 `invalid_material` 拒收，不登记材料，不产生请求，不占编号 |
| `unaccepted_type` 不接收的类型 | 契约写明 `ui.files.accept` | 识别前拒绝，无写入、无文件 |

## 精确的时点和故障

- 试装器用 `DEVDESK_ISOLATED_TRIAL` 给自己的隔离 Host 一个控制文件的路径，文件在该 Host 的临时目录里。Host 只在这个变量存在时读它（`services/runner/trial.rs`）。没有新接口，普通 Host 没有这个变量，永远走不到。
- `hold` 为 `write` 或 `delivery`：处理器给出这一步之后、执行之前停住，试装器在此刻取消，不靠抢时间。
- `fail` 为 `file` 或 `recognize`：这一步按真实故障的错误码（`storage`、`dependency_unavailable`）失败，其余路径与线上相同。

## 记录与放行

- `trial.scenarios[]` 每项写 `id`、`status`（`passed`、`failed`、`not_applicable`）、`reason`、`owner`、输入、请求编号与状态、状态前后值、文件和逐项核对。
- 随原来的回执走：研发检查点的 `acceptance_report.checks.public_tests.scenarios`、验收回执的 `result.trial.scenarios`、候选的 `trial.scenarios`。
- 凭据清单加一项 `acceptance.scenarios`。有一项不通过就不放行（研发侧 E11，委托侧 E8），责任方按场景记录：研发交付的退回修改，平台的重试。
- 试装环境本身中断仍按技术失败结束，不得出结论。
- 顺带修复：引擎无响应时，请求会一直自动重试，公开用例的试装不会结束。改为按技术失败结束。

## 步骤

先写测试：`tests/entrypoints/test_service_scenarios.py`（假 Host）、`evidence_tests.rs`、`runner/trial.rs` 单元测试，再实现，最后用 `tests/entrypoints/service_scenarios_host.py` 在真实隔离 Host 里各跑一次，并用故意写错的包核对不通过。
