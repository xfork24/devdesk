# A23 签署并发与候选换版

2026-12-14 分项故障演练。路径相对本机 `review/domain-onboarding-20261214/domain-onboarding/a23-check/`。每次在临时目录启动独立 Host，测试包只处理合成数据，使用一次性签名密钥，退出清理私钥。脚本仅对自己创建的测试项目调用正式人工签署入口，固定 Worker 返回可复核的已知字段，不调用模型。

## 演练过程

1. 对同一根执行的待签 H1，先上传修订后的工程量表，再从同一屏障并发提交签署与变更请求。变更使用已预演的 `workflow.change.apply` 原子替换流程输入。签署与变更的请求时间重叠，变更先提交，旧 H1 得 `revision_conflict`。即使用当前流程版本重发旧签署也被拒，未派发旧版构建。这里覆盖已上传的原件成为业务依据的时刻，未模拟字节上传中断或分析师会话答复。
2. 新 H1 通过正式签署返回后立即向本次测试的 Host 发出 SIGKILL。重启后已有签署、没有候选。重放同一命令得到原回执，恢复后仅一条构建记录，试装汇总为工程量 36、工时 12，使用了补交表。首轮独立证据见 `initial.log` 和 `race-8ommql0a/` 的 `pending.json`、`race.json`、`changed.json`、`interrupted.json`、`restart.json`、`accepted.json`。
3. 首次构建后，变更实现依据，沿用原 H1。只有构建、验收、上线确认和执行发布受到影响。原 H2 签署请求即使携带最新流程版本也被拒绝。用正式接口重新下载两次构建的封存包，先核对各自 SHA-256，再逐项比较内容和签名字段。签署时间随实际时钟变化。

**16:31 复测通过。** `refreshed.log` 和 `race-jfeyw35c/` 为同一根执行 `dfe580fb-f203-0673-f74b-0ebeed2b119b`。隔离试点已生效并等待首单。Host 已停止，未接收真实业务或向外部发布。

| 文件 | 核对结论 |
|---|---|
| `race.json`、`changed.json` | 变更抢先提交，旧签署冲突，使用当前版本重发旧 H1 仍找不到原执行 |
| `interrupted.json`、`restart.json`、`replayed.json`、`accepted.json` | 强制停机时签署已落库，重启首读没有构建。重放后 H1 仍是 `00d896c9-50ba-a621-db3b-14b226572500`，唯一试装执行 `384527cf-187a-80d1-be61-12e2de0cdb25` |
| `rebuild.json`、`second-trial.json`、`contents.json` | 第二次独立试装执行 `81e161c4-f2b4-0e68-73d6-732b9ab8439a`。两个工作簿 SHA-256 一致，签名 ZIP 仅签署时间不同。旧 H2 重投被拒，历史构建仍可查 |
| `pilot.json` | 三份独立签署与第二个构建 `cb632f95-3529-3869-624b-9cfd8f1b01e5` 对应，试点达到 `awaiting_first` |

## 修正与边界

- 原先 H2、H3 依照需求凭证、归档和样本等字段寻找匹配候选，委托版本在实际发布时才复核。现从本次审批的冻结输入追到实际完成的构建输出、不可变交付和受管构建记录。H3 再核对 H2 所收候选，发布时复核两次。既有页面优先看到绑定的构建，历史记录仍可查。
- 签署事务在验证委托版本前读取本根委托索引及相关回报版本。独立临时项目测试见 `candidate.log`。修复请求沿用原委托键，引用上版回报摘要和具体缺陷。分别替换根、来源、目标、请求键、摘要或清空缺陷均拒绝。验证与落库之间插入新修订，使用旧版本的提交发生冲突，没有生成旧凭证。这里使用构造的委托事实和正式项目存储，未执行软件开发。
- `rebuild.log` 中测试在变更仍为 `prepared` 时过早读取上一版 H2，已显式等待活动计划切换。`barrier.log` 在隔离 Host 重启后遇到 Docker Worker 握手超时。随后用平台支持的 WASM Worker 处理同样的测试输入。`wasm.log` 首轮发现签名包整体摘要随签署时间变化，解包确认差异仅在 `domain.sig.json` 的 `signed_at`。保留真实签名时间及每一份原包摘要。
- 尚未演练真实委托在合并后或封存后丢回报、真实独立发现缺陷再开新 Feature 并重验、旧受托成品迟到重投。本次不能证明没有重复合并，也不能据此判定整个 A23 通过。

## 复现

需要仓库 Python 报表依赖、Node、Rust `wasm32-unknown-unknown` 目标和本地可离线编译的 serde_json 依赖。脚本不接受既有 Host 地址或业务数据。

```sh
cargo build --locked -p devdesk-host
.venv/bin/python -Bu tests/entrypoints/release_races.py --host target/debug/devdesk-host
cargo test --locked -p devdesk-host --bin devdesk-host candidate_repair_during_signature_invalidates_the_commit
```
