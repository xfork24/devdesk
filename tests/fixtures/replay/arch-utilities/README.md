# 回放语料：2026-12-22 试点

取自一次真实接入与研发试点的本机记录，用来先复现再修复历史失败。计划行号指[整改计划](../../../../docs/plans/domain-onboarding-autonomy/PLAN.md)第四节。

**脱敏。** 仓库名、账号、提交号、材料编号与摘要、样本取值都换成了等长的虚构值，文字中的字节偏移仍然有效。图片、凭据、主机路径和真实留验内容没有收录。业务名称和取值只许留在本目录，不得写进技能、角色、规范、SDK 或 Host。执行编号保留原值，便于按计划里的短编号查找。

**用法。** 交付类 JSON 只保留 `delivery_ref`、`execution_id` 和 `value`，`value` 就是被校验的正文。`.mjs.txt` 是候选源码，加后缀是为了不被当成本仓库的模块。

## 直接失败（4.1）

`failures.json` 按时间列出 13 次失败的 `code`、`effect`、`kind`、`message`。`message_cut_by_recorder` 为 `true` 的正文在采集时被截到约 500 字符。`attempts.json` 是全部执行的状态变化。

| 文件 | 复现 | 期望处理 |
|---|---|---|
| `replies/onboarding-review-r2.txt` | 接入 review R2 `de5ec`，说明文字里的空示例被当成第二份结果 | 解析出唯一的完整封套。整份回复重复两次仍须拒绝 |
| `replies/software-review-r1.txt`、`.schema.json` | 研发 review R1 `d5b85`，端口必填的 `summary` 放高了一层 | 归位后结论与检查项不变。归位只修格式，这份“通过”本身是误放行 |
| `software/publication-r1-failure.json`、`software/candidate-r1/` 的 `service.json` 与 `configurations/entity-types/`、`onboarding/outline-r2.json` | 研发 publication R1 `0a7b1`，契约签了实体短名，发布时才被拒 | 设计自检和签署前就拒绝短名，并给出完整写法 |
| `software/implementation-r3.json`、`software/publication-r1-guidance.txt` | 研发 implementation R3 `d6871`，新规则与旧断言冲突 | 判据变更附规范化前后对照，不需要主管协调 |
| `software/implementation-r5.json`、`software/review-r5-*.txt` | 研发 implementation R5 `9f4bb`，把恢复误解为新增查询 | 澄清作为判据附录下发，实施与评审读同一版本 |
| `failures.json` 中 `regression` | 研发 regression R2 `3c753`，固定镜像缺失 | 报出缺哪个镜像和怎样恢复，状态为未执行，恢复后重试成功 |
| `acceptance/candidate-r1.json`、`acceptance/holdout-mismatch.json` | 接入 acceptance R1 `2ba85` 两次，留验未过仍派给测试岗 | 派发前拦下。留验按已签质量政策判定，未达标走修改委托 |
| `acceptance/candidate-r2.json`、`acceptance/supplement-r2.txt`、`acceptance/acceptance-r2.json` | 接入 acceptance R2 `a6aea` 两次，缺绑定同一归档的执行凭据 | 缺项一次列全并向持有方索取。证据没有变化不重派。补齐后通过 |
| `handover/release-*.json`、`handover/handover-r1.json` | 接入 handover R1 `96a54` 三次，依次缺取件、目录发现、H2 文件摘要 | 到 `handed_over` 才派发，首次就带齐凭据 |

## 被后续环节发现的问题（4.2）

| 文件 | 复现 | 期望处理 |
|---|---|---|
| `onboarding/outline-r1.json` | 四类缺陷：持久化只有读没有写，正例与首单把应识别的值写进答复，留验没有文件 | 设计自检逐项拦下 |
| `onboarding/review-r1.json`、`onboarding/h1-return.txt` | 评审漏掉上述缺陷，H1 由人退回 | 评审对每条判据给出结论 |
| `onboarding/outline-r2.json` | 修正后的对照稿，上述四类不再报错，仍留有实体短名 | 只报短名 |
| `onboarding/review-r2.json`、`onboarding/review-r3.json`、`onboarding/review-rework-request.json` | 主题重复与缺失，主管又伪造了 `decision_ref` | 交付时拦下，只退回评审表。R3 为合格对照 |
| `software/requirements-r1.json`、`software/design-r1.json`、`software/design-review-r1.json` | 设计写了单次 32 张，评审放行 | 设计期按平台能力边界拒绝 |
| `software/candidate-r1/`、`software/review-r1.json`、`software/review-r1-findings.txt` | 区域数按图片数相乘，空页丢行，冲突回执没有请求 | 首轮评审列为不通过 |
| `software/review-r2.json` 至 `review-r6.json`、`software/implementation-r*.json` | R2 误放行，R3 到 R5 逐轮才报出早已存在的缺陷 | 首轮对全部判据给出结论，后续轮次不出现早已存在的新发现 |

## 工具错误与额度

| 文件 | 复现 | 期望处理 |
|---|---|---|
| `tool-errors.json` | 4.3 各类工具错误，含漏填决定字段、无效预演、越界读取、恢复输入超过 2048 字符 | 见 4.3 的预防列 |
| `provider/quota-exhausted.json` | 供应商返回 429/1308 并写明恢复时刻 | 等到所写时刻后续跑，不消耗重试次数 |
| `software/ci-repeats.json` | 同一提交触发四次 CI | 同一棵树只要求一次成功 |
