# 同一 Host 的两级委托和两次事实补问

这是隔离专项，合成校样采用三个项目、三个领域，分别处理原单、中转、核对。前两段由固定流程发出委托，最下游使用真实 DSH 和 GLM。固定流程遇到等待情形仍可能调起 Codex 计划主管。测试员只通过服务入口补件、暂停、恢复和核对真实回报。留意真实调用产生的模型用量。

## 无模型反例

先准备同批发行 Host、配套 SDK，以及独立且尚不存在的 `OUT` 目录。准备图例时使用已有公开测试材料 `target/domain-onboarding/samples/public/口径示例.png`。未配置生产凭据，不连接外部项目。

```sh
live=tests/live/domain_onboarding
.venv/bin/python -Bu "$live/delegation_limits.py" --host "$HOST" --sdk "$SDK" --out "$OUT"
```

等待环例为原始项目经中转再回原项目。预算例为第一单允许两次委托，第二次用尽额度后最下游再尝试发件。两例都须返回相应错误，原单未签收，失败端没有新票。

撤权例要求旧手动接单在撤销入口和再授权后均失效，撤销票据后两端均取消，未启动下游，迟到接单仍拒绝。再按新入口授权创建同来源、同接收项目的新工作。核对岗读取中转项目授权的随机文本，脚本核对实物摘要和原文后，作为测试代理人签收内层回报。用新回报尝试签收已取消的旧票据、借内层回报摘要签收外层票据均须失败，原票据不变。准确签收后新根应完成。只覆盖错误回报关联和已取消后的迟到命令，未模拟有外部写入的下游回报在网络中延迟。

## 两项原件分批答复

`RUN` 是 `target/domain-onboarding` 下新建试验目录的路径。设置 `HOST`、`WEB`、`SDK` 和 `ARCHIVE` 指向本次发行文件，`ARCHIVE` 作为专用 Host 启动时的接入包。三个校样包随后通过同一 SDK 独立编译。以下准备命令持续托管临时登录，停机时清理凭据。使用中只重启其子进程一次，让在途会话保持原登录版本。

```sh
export TESSDATA_PREFIX="$PWD/target/domain-onboarding/tessdata"
.venv/bin/python -Bu "$live/rsi_host.py" --output "$RUN" --host "$HOST" \
  --sdk "$SDK" --web "$WEB" --archive "$ARCHIVE" --credentials .env \
  --release-credentials --allow-bound-restart --seconds 2100 \
  --harness builtin-harness-dsh-multi-provider:3 --harness builtin-harness-codex-managed:2
```

从另一终端设置同名变量，待 `ready.json` 出现后执行。检查 `first.json` 中两个问题都已提出，两层委托均为 `waiting_input`，核对岗和主管活动已停止，记录顶层问题编号 `Q1`。

```sh
proof_action() {
  .venv/bin/python -Bu "$live/questions_p5.py" --host "$RUN" --sdk "$SDK" "$@"
}
proof_action start
proof_action inspect
touch "$RUN/restart"
```

重启后的 `ready.json` 包含 `prior_pid`。核对原问题后暂停，部分补交标题 TXT，再恢复。暂停期间收件，不能产生新的核对岗轮次。重复原命令只接纳一次，改写原命令、陈旧问题和跨项目附件须被拒绝。检查第二问仅要求 PNG，记下新的顶层问题编号 `Q2`。

```sh
proof_action pause --question "$Q1"
proof_action partial --question "$Q1"
proof_action inspect
proof_action resume --question "$Q1"
proof_action inspect
proof_action image --question "$Q2"
proof_action inspect
```

最内层回报进入 `reported` 后应能看到标题与数值、两份原件各自的工具调用及摘要。测试代理人核对真实业务结果后按内层、外层顺序分别执行 `proof_action review`，每次只签收一票。第二次前先检查外层已收到回报。签收出自测试代理人，不计入无人值守验收。最后再次执行 `proof_action inspect`，仅三个原根全部完成，且两票均签收时才生成 `proof/verified.json`。保留原始 API 回执。执行 `touch "$RUN/stop"` 并等待托管程序报告凭据清退。不得复用本次测试的凭据引用作为下次授权。

`questions.py` 原单附件场景保留。需要专门复查未启动的旧主管时，`questions_p5.py check-stop` 只读对照先前记录的 `proof/unresolved.json`，检查同一操作、会话、镜像、未消费轮次和已释放状态。它没有重发、跳过或接管权限。

## 分项证据和边界

2026-12-14 的验收目录为 `review/p5-20261214-1841/questions/`。原 R3 案例在准备主管时重启，原 worker 的撤销标记缺失。R5 在原始数据上按已有停止意图复核并释放，原轮次仍未消费，续答达到执行时限。见 `interrupted/` 和 `recovery-r5.log`，此案例保留失败结论。R5 使用保留绑定的全新案例在三项目两层委托中通过正式 API 完成两次补问和两次核对、签收。证据在 `bound-r5/`。截图目标数值正确，旁边算式的 OCR 误读被保留，未据此认定整图识别准确。

R6 Host 与 R5 SDK 运行固定流程负例，证据在 `limits-r6/`。等待环、超预算、撤权及再授权后沿用旧接单、双端取消后的迟到接单、对已取消旧票签收新回报和跨层摘要签收均被拒。新授权下的新单完成。未注入并行多支实际写入后的未知结果。

## 操作员更换和关闭浏览器

这项使用单一 TXT 事实。平台仅允许真实 Agent 触发这类追问。换经办人需要新操作员会话，项目成员凭据无法直接执行 `workflow.delegation.answer`。用 R6 发行 Web、Host、SDK 和接入包重复上文的准备命令，增加 `--rotate-test-operator`，使用新隔离目录 `RUN=$PWD/target/domain-onboarding/p5-questions-swap-r6`。该测试允许本次进程临时配置两个合成操作员，重启时保留模型账号和业务数据，替换操作员身份及本地登录。不得将已有生产数据目录交给脚本。

1. 执行 `proof_action start-handoff` 并用 `proof_action inspect` 核对原问题已抵达来源项目，记录为 `proof/first.json`。等待最深层岗位及主管停止活动。
2. 在另一终端运行 `node "$live/questions_handoff.mjs" "$RUN"`。浏览器进入「工作与待办」的「跨项目委托与待办」，原经办人填写未提交的草稿后关闭整个浏览器，脚本生成 `proof/closed.json`。保持测试程序运行，旧登录信息只在其内存中，用于换人后的拒绝验证。
3. 核对原问题未变化，执行 `touch "$RUN/restart"`。脚本核对原登录及旧浏览器会话均不能再操作，打开新浏览器登录另一合成身份，要求同一问题继续可见、无原经办人未提交的草稿。新经办人通过网页上传 TXT 并提交，核对收件和身份。
4. 依次执行 `proof_action inspect`、两次分层回报核对与 `proof_action review`，最后再执行 `proof_action inspect`。保留 `proof/closed.json`、`lost-access.json`、`partial.json`、`actual-reads.json` 和 `verified.json`。仍按上文停止托管并清退临时凭据。

R6 分项记录在 `review/p5-20261214-1841/questions/swap-r6/`。原操作员 `proof-origin` 关闭 Chromium，随后保持数据、材料及模型绑定重启，轮换本机操作员身份和登录。旧凭据申请登录及旧会话请求补交原问题均为 HTTP 401。新浏览器以 `proof-replacement` 打开原待办，未见原草稿，提交一份 TXT。两层委托各仅一次答复入队，答复主体均为第二位操作员。可对比 `before.png` 和 `after.png`，身份和版本以实际 API 回执为准。

核对岗从新 TXT 读回随机原文「交接校样 cad5ae0d」。`actual-reads.json` 记录两端材料和岗位工具实际读取的摘要，`last.json` 和 `verified.json` 记录三个原根全部完成及两张委托签收。签收为测试代理人操作，按内外顺序分别核对同一命令的幂等结果。5 轮调用的实际价格均未知。Host 和本次临时模型凭据已清退。

该验证覆盖已授权的本地工作台操作员交接。不能由此推断在线切换多个项目成员也有答复权。未覆盖待答超过七天时限后补件和生产账号的轮换。暂时授权和测试数据均限定在隔离环境。
