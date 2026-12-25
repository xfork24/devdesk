# 发现问题与归类

平台自己读取已提交的运行记录，认定出了什么问题，合并成事项，再判断该改哪里。观察和诊断都是只读的，不改变业务流程。

| 模块 | 职责 |
|---|---|
| [`signals.rs`](../../../crates/core/src/workflow/improvement/signals.rs) | 一条记录对应零到多个信号。纯函数，不读存储，不看时钟 |
| [`observer.rs`](../../../crates/core/src/workflow/improvement/observer.rs) | 按事件编号推进，把同一原因的信号合并成一个事项 |
| [`evidence.rs`](../../../crates/core/src/workflow/improvement/evidence.rs) | 整理诊断能看到的事实，核对诊断引用的原文 |
| [`triage.rs`](../../../crates/core/src/workflow/improvement/triage.rs) | 规则归类、发起诊断、接收结论、执行操作员的判断 |

## 信号

| 信号 | 认定依据 |
|---|---|
| `step_failed` | 步骤失败 |
| `delivery_rejected` | 步骤以 `upstream_defect` 失败，即上游交付不达标 |
| `result_unknown` | 步骤停在 `needs_reconciliation`，或核对被拒 |
| `rework` | 主管退回重做。引用了规则编号时，按编号分别成项 |
| `call_refused` | 岗位在会话里调用平台工具被拒 |
| `tool_failed` | 岗位读写文件失败。同一工具、同一错误累计三次才立项 |
| `redone` | 返工后的交付与返工前逐字节相同 |
| `stalled` | 平台判定主管不再推动流程，`run_state` 为 `needs_attention` |
| `platform_fault` | Host 后台任务遇到可重试的内部错误 |
| `operator_stepped_in` | 静默流程里出现操作员命令 |
| `resubmitted` | 原会话内重交。只计数，不立项 |

`tool_failed` 目前只认得 Pi 的工具结果格式。

信号编号由项目、信号种类和证据编号算出，同一段记录读多少遍结果都一样。合并键是“信号种类 + 位置 + 错误形态”。错误形态只保留错误码、规则编号和去掉引号内容、路径、数字的报错文字，所以申请删除后不会留下客户内容。

改进流程自己产生的运行不算业务，不会引出新的事项。

## 游标与归档

`improvement_watch:<项目>` 记录读到的事件编号。有新信号，或积累了 500 个事件才写入，所以空闲项目不会被观察器自己的提交唤醒。归档会移走会话记录，因此归档前先读到末尾。读不下去时写明漏掉的范围，归档照常进行。

## 事项状态

| 状态 | 含义 |
|---|---|
| `counting` | 次数还不够立项 |
| `observing` | 已立项，尚未归类 |
| `diagnosing` | 诊断正在进行 |
| `classified` | 已归类，需要修复 |
| `undiagnosed` | 诊断没有完成，`blocked` 写明原因 |
| `ignored` | 不处理。由判断得出时写明理由 |

判断过的事项再次出现只增加次数，不会重新诊断。

## 归类

外部服务的错误码归“外部”，平台自身的内部错误归“平台”，由规则直接决定。其余交给 `builtin-devdesk-agent-finding-diagnosis-codex-gpt-6-3-astra:1` 只读诊断。

- 同一项目一次只诊断一个事项。最近十分钟内还在出现的问题先不诊断，有会话在运行时也不诊断。
- 诊断必须引用原文，平台逐条核对。对不上就退回重来一次，再不行就留给操作员。
- 证据不足时，诊断必须答“未定”。
- GPT 未登录或不可用时，事项停在 `undiagnosed`，不改用其他模型。处理好后由操作员点“重新诊断”。

诊断收到的证据先去掉引号内的非程序名称、五位以上的数字和邮箱。调用参数只给字段名和程序用的取值，涉及账号、口令的字段不给值。操作员在 `view=finding` 的 `bundle` 里能看到诊断收到的全部内容。

诊断使用的授权来自项目偏好 `diagnose`，不是操作员委托。它只能读取，不能采用或发布任何改动。

## 验证

题库在 [`tests/rsi/bank.json`](../../../tests/rsi/bank.json)，评分用 [`scripts/check/rsi_score.py`](../../../scripts/check/rsi_score.py)。真实模型的诊断由 [`tests/live/rsi_diagnosis.py`](../../../tests/live/rsi_diagnosis.py) 运行，会消耗 GPT 额度，不在常规检查里。
