# 验证记录（Task 9ff13f78-a08e-5daa-b594-cf1b66be25bc / trial-evidence-contract）

## 源码标识与测试入口

- 工作区基线：workspace.version = fbd56da663aae17da4b19de249fbaa1710871aa7（Red 报告 candidate 相同；上一版计划核验的 138cea63… 为 Feature 基线，本 Task 在其对应 Feature 分支工作区上实施）。
- 独立测试（tests/.devdesk/，归属独立测试阶段，未改动）：`contract-artifacts.test.mjs`（T1–T9，sha256 4b8924ba…）、`trial-scenarios.test.mjs`（T10–T22，sha256 c7f54f6c…）。
- 新增正式测试（本步骤产出，命中冻结回归 glob `plugins/domain-onboarding/**/tests/*.test.mjs`）：
  - `plugins/domain-onboarding/shared/trial-rules/validate.mjs`（判定器：classifyOpenItem、evaluateTrialAcceptance，纯函数）
  - `plugins/domain-onboarding/shared/trial-rules/tests/fixtures.mjs`（合成签署稿与试装记录夹具）
  - `plugins/domain-onboarding/shared/trial-rules/tests/trial-rules.test.mjs`（10 个用例）

## Red 基线（平台回执）

- 平台 Red 测试报告：operation `02c6e4f9-a88e-1660-6064-295a6d9ea7e3`，candidate fbd56da663aae17da4b19de249fbaa1710871aa7，exit_code 1，25 个用例 2 通过 / 23 业务断言失败（T1–T8 工件缺失与口径过宽；T10–T22 判定器接口未实现）。失败分类均为 `assertion`（ERR_ASSERTION），无导入、依赖或启动故障。

## 本轮本地验证（实际执行的命令与结果）

工作目录均为 /work，Node v24.13.0。

1. `node --test tests/.devdesk/9ff13f78-a08e-5daa-b594-cf1b66be25bc/contract-artifacts.test.mjs tests/.devdesk/9ff13f78-a08e-5daa-b594-cf1b66be25bc/trial-scenarios.test.mjs` → 25/25 通过（exit 0）。
2. `node --test plugins/domain-onboarding/shared/trial-rules/tests/trial-rules.test.mjs` → 10/10 通过（exit 0）。
3. 合并运行（独立 + 项目）：`node --test <上述三个文件>` → 35/35 通过（exit 0）。
4. `python3 scripts/release/skill-blocks.py --write`（随后 `--check`）→ "every acceptance rule is in the skill and the self-check of the role that answers for it"（exit 0）。
5. `node sdk/domain/cli/usage-index.mjs --write plugins/domain-onboarding/catalog` → "OK — /work/plugins/domain-onboarding/catalog，149 条"。
6. `python3 scripts/check/configuration_usage.py` → 全部 OK（exit 0）。
7. `python3 scripts/check/check-defaults.py` → 全部通过：domain-onboarding "binds the 3 workflows it starts"、"keeps every released workflow in 3 lists"、"the skills of domain-onboarding name the revisions its default workflow uses"、1712 个共享文件无验收样例措辞（exit 0）。
8. 冻结回归命令 `node --test plugins/software-development/tests/*.test.mjs plugins/domain-onboarding/**/tests/*.test.mjs`（含全部既有 47 项 + 新增 trial-rules 10 项）见下方记录。

## 原场景复现与同因成员（AC-1、AC-16）

- Red 复现：合成签署稿（B3 对应 acceptance[2]、VAL-03 与真首单依赖事项）+ 仅有登记提交、T3 兼容、重启续办凭据的候选 + B3 标 not_reviewed 的报告，在基线上取得 23 项业务断言失败（见 Red 回执），失败源于规则/检查差异，非环境故障。
- 同因成员排查：
  1. `onboarding:25` acceptance 任务说明「候选阶段看不到的事项写 not_reviewed」——同因成员，随 onboarding:26 修复（v26 任务说明已收紧，T5 断言覆盖）。
  2. `docs/design/service-package-acceptance.md` 意见正文同口径句——已同步改写为 defer 口径。
  3. E6/E13（T 项禁 not_reviewed）：非同因，E13 fix 保留「不得写 not_reviewed」，未改写（T9 断言覆盖）。
  4. E12 / first_review:4（逐 id 强制收口）：非同因，逐项收口条款复用未改（T4 断言 E12 行与登记表逐字一致；T7 断言 first_review-v4 保留）。
  5. acceptance-opinion schema（决策意见展示）：非本门禁面，未改动。
- 原问题观察、诊断、题库与独立断言均未修改。

## 性能对比实测（AC-14）

固定条件：Node v24.13.0，单容器 2 CPU，N=1000 条同规模合成数据（全部 passed 的基线类事项），预热 5 次后各计时 50 次取均值，`globalThis.fetch` 计数 0 次（纯函数，无新增取证或生产调用）：

| 口径 | 单次检查耗时 |
| --- | --- |
| 修复前（基线口径：仅 receipts 集合相等 + 逐项覆盖，不要求 defer、不核对证据一致性） | 0.145 ms |
| 修复后（本判定器：分类 + defer 门禁 + 证据一致性核对） | 45.7 ms |

结论：1000 条规模下远低于既有 5000ms 门槛（独立测试 T21 断言）；未重复执行试装、未重复取件、无新增生产调用。耗时增长来自逐条证据一致性核对，为线性 O(N)，已消除基线文件 ID 集合的重复构建。

## 兼容与交付边界（AC-13、AC-15）

- 旧修订全部保留可读：trial_acceptance-v4（无 defer）、spec.trial_acceptance-v4、skill.tester-v9（逐项收口保留）、onboarding-v25（acceptance 仍交付 :4 并绑定 tester:9）、standard-v31（仍指 :25）、manifest 旧条目全部保留（T7 断言）。
- `scripts/check/released-workflows.json` 只追加 onboarding:26；entity type `domain-onboarding.onboarding:11` 的绑定只追加 :26；defaults.json 的 role_agent_bindings 沿用旧默认启动组合与旧默认 tester（agent.role.tester.zcode-glm-5-3-flash:11），确保 onboarding:25 仍可启动。
- lifecycle 服务公开输入输出与状态语义不变；`start.launch.fixed` 的 workflow_ref/standard_ref 指向新修订（与既往「登记新事项使用流程 onboarding:25」条目同口径），CHANGELOG 已登记。
- 未合并、未发布、未重启；生成文件（usage-index.json、级联的 64 个 tester 与 64 个 coordinator 记录、standard-v32）由维护工具产生，提交前以 check-defaults 与冻结回归核对一致。

## 级联登记核验（manifest、能力与智能体）

以维护工具 `catalog-cascade.py` 级联生成，`usage-index.mjs --write` 重算索引（149 条，configuration_usage.py OK），逐条脚本核对结果：

- tester 岗：32 个能力的最新修订全部携带 `skill.tester:10`、`spec.trial_acceptance:5`（并保留 `spec.first_review:4`）；32 个智能体的最新修订全部指向上述新能力（`capability_ref` 逐条解析一致，0 缺失、0 错配）；manifest 已登记全部 64 个新记录（32 capability + 32 agent）及 standard-v32。
- plan.coordinator 岗（因 coordinator 技能骨架引用 trial_acceptance 而被动级联）：32 个能力的最新修订全部携带 `skill.coordinator:30`（其骨架 acceptance 节点 delivery_ref 已为 trial_acceptance:5）；32 个智能体的 capability_ref 逐条解析到携带 coordinator:30 的能力文件；manifest 已登记全部 64 个新记录及 skill.coordinator-v30。
- `standard:32` 根与默认工作流均指向 `onboarding:26`；`defaults.json` 的 workflow_ref/standard_ref 指向 :26/:32，role_agent_bindings 沿用旧默认（zcode-glm-5-3-flash:11、pi-glm-5-3-flash:26）——该沿用状态已在 `scripts/check/catalog-audit-exceptions.json` 登记理由（默认切换与主管登记由第二任务承接）。
- `scripts/check/released-workflows.json` 与 entity type `domain-onboarding.onboarding:11` 绑定均只追加 onboarding:26，未删改旧条目。

## 尚未覆盖的验证范围

- Rust 侧 `cargo test`（含 rules.rs 表文一致性测试）：本容器无 cargo 工具链可执行外壳，未运行；等值检查已在 node 侧由 T9/项目测试复刻（登记表六列 == docs 表行）。
- `tests/entrypoints/*` 实机 E2E 与浏览器核对：需要 Docker host，未运行。
- spec.lint 对 trial_acceptance:5 的 defer 条件约束拒收路径：由平台在验收流程出具回执，本步骤不代跑、不伪造。
- AC-17 原实例真实改码前记录的查找与缺口登记：由有权岗位执行，以真实回执核验，不在本交付内。

---

# 验证记录追加（Task a2474306-f4e0-5037-bbd6-17ee7a3b271b / repair-trial-evidence-validation）

以上旧记录原样保留；本节追加本次修复（判定规则收紧与责任岗分派修正）的证据。

## Red 基线（平台回执）

- 平台 Red 测试报告：operation `e8ddc087-de1d-668a-2a17-cd31e2a55b44`，candidate `923f9a213693000ea0f5316bf87f65bafe8df7dc`，exit_code 1，14 个用例 5 通过 / 9 业务断言失败（R1/R2/R3/R0/R2a/R4/R5/R6a/R6b，均为 ERR_ASSERTION 判定结论或责任岗路由不符）。失败源于判定规则差异，非环境/装载故障。

## 本轮本地验证（实际执行的命令与结果）

工作目录均为 /work。

1. `node --test tests/.devdesk/a2474306-f4e0-5037-bbd6-17ee7a3b271b/trial-evidence-scenarios.test.mjs` → 14/14 通过（exit 0；4 锚点 + 9 反例 + 五要素契约全部转绿）。
2. `node --test plugins/domain-onboarding/shared/trial-rules/tests/trial-rules.test.mjs` → 10/10 通过（exit 0）。
3. 冻结回归命令 `node --test plugins/software-development/tests/*.test.mjs plugins/domain-onboarding/**/tests/*.test.mjs` → 69/69 通过（exit 0），两个合入套件（plugins/software-development/tests、plugins/domain-onboarding/**/tests）均被发现，含本目录 trial-rules 10 项。

## 改动摘要（对应本次修复）

- `plugins/domain-onboarding/shared/trial-rules/validate.mjs`：判定规则修正——证据记录须绑定本候选（candidate=build_id）；改码前基线须 timing=before_change、source=original；版本往返须序号连续且轨迹与条款箭头链逐位一致、项目一致；回读须 source_id 为基线锁定原文件 ID、match 必填、对照维度逐项覆盖条款点名项、同一原文件不得重复取件、意见声称的回读覆盖范围须由候选内记录支持；passed 意见须能追溯到候选内回执/试装记录（自述性文字不构成证据）；混合条款携带 defer 时仍逐项核对其中试装义务；多类缺证按缺证类别分派责任岗并合并各岗退回与复验要求。均为通用取证/分类/退回职责，不含业务字面量。
- `plugins/domain-onboarding/shared/trial-rules/tests/fixtures.mjs`：正式夹具 `fullRecords` 升级为完整绑定契约（candidate/timing/source/version/compared），与独立测试的新判据一致。
- `plugins/domain-onboarding/shared/trial-rules/tests/trial-rules.test.mjs`：性能对照夹具的记录同步补齐绑定字段（判定行为不变，仅满足新契约）。
- 独立测试目录 `tests/.devdesk/a2474306-…/` 未做任何改动。

## 尚未覆盖的验证范围（追加）

- 正式 Green、项目回归及合并候选测试由平台基于代码快照独立执行，本轮为开发者本地验证。

## 启用修正后的验收契约（Task cee6bba1-2873-5030-8e36-1c87ad11d377）

本地验证（开发者自测，2026-12-31，工作目录 /work）：

1. 冻结独立测试 `node --test tests/.devdesk/cee6bba1-2873-5030-8e36-1c87ad11d377/*.test.mjs` → 19/19 通过（exit 0；激活契约 T1–T10、判定语义 S1–S7、兼容保留 C1–C2 全部转绿；Red 基线为同用例 9/19）。
2. 冻结回归命令 `node --test plugins/software-development/tests/*.test.mjs plugins/domain-onboarding/**/tests/*.test.mjs` → 69/69 通过（exit 0），其中 `trial-rules/tests/catalog-bindings.test.mjs` 已同步到启用后的 ：27/:33/:6/:31 链（B1–B12）。
3. `python3 scripts/check/check-defaults.py` → exit 0：默认链与全 33 组主管覆盖、31 组测试岗覆盖均满足新契约（测试岗能力全矩阵升级携带 spec.trial_acceptance:6）。
4. `python3 scripts/check/catalog-audit.py` → exit 0，既有 3 项例外无一失效。

改动摘要（本次启用）：

- 新增目录修订：`spec/spec.trial_acceptance-v6.json`（checks 收紧延期口径并写明 failed 五要素）、`delivery_type/trial_acceptance-v6.json`（defer 机器门禁随新契约）、`workflow/onboarding-v27.json`（仅 acceptance 步绑定 spec:6/delivery:6，其余步骤原样）、`standard/standard-v33.json`、`skill/skill.coordinator-v31.json`（骨架 acceptance 交付 :6）。
- 主管级联：`cap.plan.coordinator`（通用 :24 与全部 Harness/Model 家族新修订）及对应 agent 修订登记 manifest，全部恰好携带 coordinator:31；新增 codex-gpt-6-2-sol-high 家族。
- 测试岗级联：默认绑定家族 `cap/agent.role.tester.zcode-glm-5-3-flash:13` 携带 spec:6；按 check-defaults 的全矩阵准入契约，其余 30 组 Harness/Model 测试岗能力/智能体同步升级新修订携带 spec:6（技能保持 tester:10）。
- 启用切换：`defaults.json`（standard:33 / onboarding:27 / tester→:13、coordinator→pi-glm-5-3-flash:28）、`services/lifecycle/service.json` launch.fixed、`configurations/entity-types/model.json` 追加 ：27 启动键、`scripts/check/released-workflows.json` 追加 ：27、`scripts/check/role-coverage.json`、`web.mjs` unifiedFlow、`manifest.json`（只追加）、`usage-index.json` 再生成、`services/lifecycle/CHANGELOG.md`。
- 项目回归测试 `trial-rules/tests/catalog-bindings.test.mjs`：同步为启用后链路的成对启动、实体键、页面入口、默认岗位与覆盖断言（实现岗维护的正式回归测试，非独立断言）。

尚未覆盖的验证范围：

- `bash scripts/check/check-domain-onboarding.sh` 中「CLI imports a separately pinned snapshot」用例失败：SDK 材料运行端缺 `openpyxl`（离线环境无法安装 `sdk/domain/lib/materials/requirements.txt` 依赖），与本任务改动无关，按材料依赖由受管 e2e 环境预置后另行留证。
- 正式 Green、项目回归及合并候选测试由平台基于代码快照独立执行，本轮为开发者本地验证。
