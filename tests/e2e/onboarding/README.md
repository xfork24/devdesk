# 接入与受托研发的端到端验收

一条命令行工具，把一次完整接入（申请、设计、委托研发、构建、验收、上线、首单、交接）当成集成验收用例来跑，并按五条标准自动判定。它会调用真实模型，并在 GitHub 上新建一个私有仓库，所以不进默认检查。默认检查只运行离线部分 `test_*.py`。

由[静默实例第一轮](../../../docs/plans/domain-onboarding-autonomy/REPORT-SILENT-1.md)的脚本整理而来，那一轮的数据是对照基线。

## 跑一轮

前提：Docker、本机 Ollama 与 `glm-ocr:latest`、出厂默认模型的登录、`.env` 里的 GitHub 凭据、`~/.devdesk-e2e/publisher.ed25519.{pem,pub}`（可用 `DEVDESK_E2E_KEYS` 换目录）。画样例要用 macOS 自带字体。以下都用 `.venv/bin/python` 执行。

| 顺序 | 命令 | 作用 |
|---:|---|---|
| 1 | `acceptance.py prepare RUN` | 随机生成样例和留验答案，用本机引擎试读，读不全就换一组。并选定仓库、模型和数据目录 |
| 2 | `acceptance.py host RUN` | 在当前终端启动这一轮自己的 Host，端口默认 4392 |
| 3 | `acceptance.py setup RUN` | 建项目、保存出厂配置、登记执行镜像、授权内部服务。可以重复执行 |
| 4 | `acceptance.py submit RUN` | 提交申请，并列出平台预检缺什么。**从这里开始消耗模型额度** |
| 5 | `acceptance.py watch RUN` | 只读记录，直到申请结束。中断后可以重新执行 |
| 6 | `acceptance.py verdict RUN` | 输出判定和与基线的对比。只有没有任何一条“不满足”时退出码为 0 |

`prepare` 的选项都有默认值：

| 选项 | 默认 | 说明 |
|---|---|---|
| `--harness`、`--model` | `pi`、`glm-5-3-flash` | 所有岗位都用这一组。工具从领域包里挑技能、规范和工具都与出厂智能体相同的版本，缺一个就报错。两个都写 `factory` 时用出厂绑定 |
| `--repository` | `equipment-inspectionN` | N 是没用过的下一个编号，所有者取自本仓库的 `origin`。用过的名字记在 `~/.devdesk-e2e/repositories.json`。仓库必须还不存在 |
| `--actor-id` | 按所有者查询 | 发布账号在 GitHub 上的数字编号 |
| `--driver` | `agent-auto` | 接入流程的调度方式，见下文。受托研发保持出厂设置 |
| `--after` | 无 | 在哪一轮交付的领域包上继续，见下文 |
| `--data` | `data-acceptance/RUN/data` | 数据目录，必须还不存在，例如 `./data` |

每次启动 Host 时，工具把 `sdk`、`schemas`、`kernel` 和 `web` 复制到这一轮的 `toolchains/<编号>/`，智能体和试装只读这份副本。运行期间修改检出不影响这一轮，改动在下次启动 Host 时才生效。

`--approval interactive` 走人工审批。申请人不能签署自己的关卡，所以这种方式由外部账号 `site/applicant` 凭服务授权提交申请和答复，本机操作员签署 H1 至 H3 并办理首单。授权存放在该次运行的 `applicant.token`，仅本人可读。计划内的重新部署用 `--planned-restarts N` 声明，其余重启都算人工介入。

`watch` 要从提交起一直开着。流程结束后，平台会把步骤明细打包归档，事后读不到被拒的请求和人工重试。

## 调度方式

`--driver` 写进接入项目的配置，`setup` 时生效。记录里会写明实际的调度方式和切换经过，与要求的不符时判为不通过。

| 方式 | 谁推进接入流程 | 判定时算作正常的人工操作 |
|---|---|---|
| `manual` | 操作员在工作流程页派发和接纳每一步 | 派发、接纳、完成、审批和答复 |
| `rust` | 平台规则 | 审批和答复 |
| `agent-workflow` | 主管按固定流程 | 静默时没有，交互时为审批和答复 |
| `agent-auto` | 主管自行规划 | 同上 |

静默授权只由主管行使。`manual` 没有主管，`rust` 只在步骤失败、规则无法继续时才交给主管，所以 H1、H2、H3 要由操作员在工作流程页确认。重试和返工在四种方式下都算人工介入。

## 修改和增设

三个用例接在已交付的一轮之后，沿用它的数据、项目、仓库、端口、执行环境和模型，样例重新生成。前一轮的申请须已完成，它的 Host 先停下，再用新一轮的名字启动。审批方式相同时也可以不停，直接从 `setup` 开始。

| 用例 | 内容 | 接在哪个用例之后 |
|---|---|---|
| `equipment_inspection_field` | 修改：增加一个识别字段 | `equipment_inspection` |
| `equipment_inspection_naming` | 修改：调整文件名 | `equipment_inspection_field` |
| `equipment_downtime` | 增设：同一个包里的第二项业务 | 以上任意一个 |

```bash
acceptance.py prepare field-1 --case equipment_inspection_field --after full-1 --driver manual
acceptance.py prepare naming-1 --case equipment_inspection_naming --after field-1 --driver rust
acceptance.py prepare downtime-1 --case equipment_downtime --after naming-1 --driver agent
```

之后的命令与新建时相同，`setup` 也要执行：它保存调度方式，并允许本机申请修改这个领域包。提交时以包的现用版本为基线。

## 判定规则

规则在 `verdict.py`，只依据记录，不看任何人的总结。

| 标准 | 满足的条件 |
|---|---|
| 1 不复发或主管自理 | 流程完成，提交之后没有人工命令，没有计划外重启。交互模式允许审批和答复，`manual` 和 `rust` 另见[调度方式](#调度方式) |
| 2 验一次 | 接入侧的复核、构建、验收、上线、发布、交接各只执行一次 |
| 3 首次成功 | 两个团队的每个步骤都只执行一次 |
| 4 主管处理事件 | 满足标准 1，且静默时主管没有停下，申请没有等人 |
| 5 额度恢复后继续 | 等过额度的步骤自己完成。没有遇到额度限制时写“本轮没有证据”，不算满足 |

跨团队是否复用了同一份试运行回执，记录里看不出来，判定会注明。

## 从中途续跑

Host 停止后，`acceptance.py save RUN 名称` 保存整份数据，`acceptance.py restore 名称 新RUN` 另开一份。数据里的目录都是绝对路径，`restore` 会改成副本自己的位置，改不全就拒绝恢复，不会打开原来那一轮的项目。用来验证后半程的修复，不必重跑几个小时的研发。

- 数据含本机登录信息，只放在被 git 忽略的 `data-acceptance/`，不得提交或外传。
- 只在研发已合入之后保存。更早的点恢复后，会再次向同一个 GitHub 仓库写入。
- 恢复的流程沿用当时冻结的技能和规则，只能验证平台代码，不能验证新版技能，也不能证明自主性。
- 本机已有 `silent-1-after-delivery`：研发交付已签收，实现步骤因额度中断，其后的复核、构建、H2、H3、发布、交接都未执行。领域包升级后，合同没有变化的服务绑定会自动保留。

## 增加用例

在 `cases/` 下新建目录，放三个文件：`case.json`（项目名、仓库名、文件、提交字段）、`request.md`（用 `{{样例.字段}}` 引用取值）、`samples.py`（提供 `FIELDS`、`sheets`、`expectations`、`draw`）。修改或增设已有领域包的用例在 `case.json` 用 `after` 列出可以接在哪些用例之后，增设时再用 `business` 写新业务标识。业务规则只写在 `request.md`。新用例的业务名词要登记到 `tests/fixtures/acceptance-sample-terms.json`，防止写进通用技能。
