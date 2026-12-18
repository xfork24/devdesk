# 出版校样分发与文字核验

本例只使用隔离的本机 Host、专用项目和随机生成的 UTF-8 校样。测试驱动不会登录外部出版社或联系实际收件人。真实 Codex 主管读取启动目标后制定计划，校样分析师使用材料工具读取附件，并按首行标记决定是否发起委托。另一项目以独立的文字核验包接单，按固定工作流回读正文。模型只负责接入判断和调度，目标工作由平台材料工具执行。

测试源由 [print_auto.py](print_auto.py) 通过独立 SDK 编译生成，发布入口使用 [delegation_smoke.py](../../entrypoints/delegation_smoke.py) 的检查工作流。普通材料只允许原项目直接交付给核验项目。本例与 [三层追问](questions.py) 使用独立的包、项目和证据目录。

## 单次复现

从仓库根目录执行。默认使用已构建的调试 Host。验收发行版本时设置 `P5_HOST`、`P5_WEB`、`P5_SDK` 指向解压的程序、网页和 SDK。需要已配置的本地 Codex 账号和 Docker。使用全新的私有目录，避免覆盖此前证据。

```sh
live=tests/live/domain_onboarding
run="target/domain-onboarding/print-auto-$(uuidgen)"
mkdir -p target/domain-onboarding
.venv/bin/python -Bu "$live/print_auto.py" "$run" build
.venv/bin/python -Bu "$live/rsi_host.py" --host "${P5_HOST:-target/debug/devdesk-host}" \
  --web "${P5_WEB:-web/dist/core}" --sdk "${P5_SDK:-sdk/domain}" \
  --credentials .env --output "$run/host" --archive "$run/build/press.zip" \
  --harness builtin-harness-codex-managed:2 --seconds 1800 &
host=$!
while test ! -s "$run/host/ready.json"
do
  kill -0 "$host" || exit 1
  sleep 1
done
.venv/bin/python -Bu "$live/print_auto.py" "$run" inspect
.venv/bin/python -Bu "$live/print_auto.py" "$run" observe
.venv/bin/python -Bu "$live/print_auto.py" "$run" archive
.venv/bin/python -Bu "$live/print_auto.py" "$run" observe --branch archive
touch "$run/host/stop"
wait "$host"
```

`inspect` 建单并重放相同的启动请求，要求同一执行编号。只读的 `status` 查询现场。`observe` 仅对本测试新建的同一委托核对项目、输入字节、实际执行、原始输出、完整正文和摘要。回报后由当前主管查询原票并通过 `workflow.delegation.adopt` 签收。只读驱动核对主管签收主体及调用次数。存档分支必须零委托、零签收。人工签收和错误摘要拒绝在 [独立回归](../../entrypoints/delegation_smoke.py) 中验证。

如遇 Host 重启，在同一目录重新运行以上 Host 命令并增加 `--resume`，无需重新建单。主管轮次进入 `needs_reconciliation` 时，先查原会话，确认没有实际操作，再对同一目录执行 `print_auto.py "$run" recover`。此命令复用接入联调的恢复检查，要求原轮次未消费输入、全部写入进程已释放、事件仅有输入和停机状态。恢复后继续 `observe`，保留前后两次主管会话。已经有操作或无法确认时应继续核对，不能重放原指令。

## 核对项目

- `host/inspect-case.json` 与 `host/inspect-workflow.json` 对应起单时选择的配置、实际冻结版本、计划、执行和步骤。两名角色均核对实际 Codex Harness、模型及推理级别。
- `host/inspection.json` 保留接收实体与按输出编号读取的正文。中间数据的项目引用发生变化，SHA-256 与源文件保持一致。
- `host/inspect-delegations.json` 和 `host/mirror.json` 对照同一委托号、回报摘要和目标执行。
- `host/inspect-verified.json` 仅在实际源流程完成、主管起单与派工各一次、分析师发单一次、目标回报已签收、源业务实体包含准确原文标题和正式委托编号后写入。凭证包括真实工具事件、轮次以及保存和冻结的配置编号。

## 2026-12-14 分项联调

本机证据置于 `target/domain-onboarding/print-auto-tqyauqo/`，时间为新加坡时间。这次仅执行一份“送校”校样，未启动“存档”对照。未修改三层追问样例。校样包来自 SDK 生成的专用测试模型，未执行新一轮完整需求访谈、签署和外部发布。

| 时间 | 核对结果 |
| --- | --- |
| 15:14–15:18 | 项目采用 `press-intake.standard:1` 和 `agent_auto`，执行 `33269c1c-7c97-c49f-a4f1-16547982a326`。真实 Codex 主管启动工作、派发分析师各一次。两名角色实际模型均为 `builtin-model-gpt-6-2-sol-high:1`，推理级别 high。 |
| 15:21–15:22 | 分析师通过 `material.process` 核对 TXT，按附件标识发出一笔委托 `91f28f69cbcd4fe2c068532c9677200ad2e8938dc0bb2e92427f55ee5fa0ab64`。另一项目以 `text-inspection.serve:1` 完成执行 `a0aa7a84-0349-9f00-3e31-c1a75223990a`。转交后校样上下文归属接收项目，字节和全文相符。测试驱动核对错误摘要被拒绝后签收正确摘要，重复提交返回同一回执。 |
| 15:24–15:26 | 原主管两次查询委托均收到 `blocked`，原因是 Controller 入口未放行已经绑定的只读工具。另有一次主管冷启动超时，保留 `needs_reconciliation`。确认输入未消费、无执行事件、进程写权已释放后重启隔离 Host，通过 `orchestration.takeover` 与 `orchestration.resume` 在原执行建立第 3 代主管。见 `host/before-maintenance.json` 和 `host/recovery-a7f10e24-ac6b-2f25-f2b4-b4eb5d6aeb70.json`。 |
| 15:29–15:32 | 后继主管首次只读取事件并继续等待。测试人员经 `orchestration.input` 通知一次工具已恢复，没有提供签收状态、业务结果或代作审批。主管随后凭原委托号查询到 `accepted`，摘要与双端回报相同，自行接纳步骤、完成原流程。业务回执实体 `9a723931-e335-f77b-d59b-c60466e83e6e` 含标题“双月刊春季校样 ab0455bf3f”和原委托号，`host/result-message.json` 的最终答复与其一致。主管已关闭，进程全部释放，15:32:39 停用本次隔离 Host。 |

读权限修正已在原执行中复测。只有绑定该工具并有读取权限的流程主管可以查询原工作委托。测试 `controller_and_step_share_only_their_root_projection` 验证不可读取另一根流程的明细，投影不含原始委托输入。额外补充的调度提示要求在等待前、接管后和收到变更后查询最新委托及签收状态，以免签收早于等待时丢失通知。测试 `only_declared_delegation_readers_get_receipt_lookup_guidance` 验证提示按冻结工具集投放。该提示在当前轮次开始后才加入，尚未独立证明无需技术提醒即可自动收口。


## P5 同批复验

R3c 的两个项目均由真实主管自动调度。送校根 `1a369dc0` 经唯一委托 `d29400ba` 读回标题及原文摘要，主管用 `workflow.delegation.adopt` 签收并关单。存档根 `4ad8cf62` 首轮交付因摘要为空被拒，主管沿原步骤重试并接纳有效交付，始终为零委托。重试核对必须同时包含原交付拒绝、主管重试和下一轮与原轮的关联，不可仅取最后一次派工。两个项目均未人工签收、催办或中途重启。

`review/p5-20261214-1841/print/` 保留本轮对照，`logs/j3c-verify.log` 为原根独立复核。送校与存档分别记录 33 次、49 次模型调用及 1,327,286、2,242,940 个已知 token，两侧各三轮缺少费用。更早的额度中断保留在独立批次，不计入成功项目。
