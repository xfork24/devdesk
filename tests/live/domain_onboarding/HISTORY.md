# J3 已交接日报的更正、反馈与升级

脚本分成三组。离线组回放保留的公开材料，隔离组使用一次性签名和专用 Host，接续组只在完成 J1 交接后操作原项目。不得把前两组通过视为原项目真实岗位签收。

## 离线反例及独立预期

先准备解压后各发行版的根目录和同批导出的 `j1/h1-before.json`。使用项目环境中的 Python、Node、Playwright Chromium 和本地 Docker。所有输出目录均须事先不存在，外层目录权限仅限自己。以下变量可由当前证据目录指定。

```sh
live=tests/live/domain_onboarding
python="$PWD/.venv/bin/python"
export DEVDESK_PYTHON="$python"
export PYTHONDONTWRITEBYTECODE=1
h1="$REVIEW/j1/h1-before.json"
out="$REVIEW/upgrade"
sdk="$DIST/r9/devdesk-domain-sdk-0.6.0"
"$python" -Bu "$live/history_inputs.py" --h1 "$h1" \
  --sdk "$DIST/r8/devdesk-domain-sdk-0.6.0" \
  --reproduce "$PWD/target/domain-onboarding/samples/public" --out "$out/old"
"$python" -Bu "$live/history_inputs.py" --h1 "$h1" \
  --sdk "$sdk" --recheck "$out/old" --out "$out/rechecked"
```

旧版反例仅向工程量列的 XML 声明添加隐藏标识，逐格比较输入值，还保留首次误收时的成品。新版分别调用制表和独立复核，要求两者都拒绝相同材料并定位至工程量页的 C1。两次都用手算的六组工作簿核对正常结果。更正日将 A 区的 25 改为 26，两区合计为 42，工时仍为 19。新旧模板对照组的两份输入逐件同摘要。新模板按三位小数显示工效，标题采用合并区 B1:E1，冻结位置为 B3。

## 真实发行制品的隔离验证

```sh
"$python" -Bu "$live/upgrade.py" --dist "$DIST/r9" --out "$out/revisions" --feedback
"$python" -Bu "$live/upgrade.py" --dist "$DIST/r9" --out "$out/flight" --in-flight
"$python" -Bu "$live/history_template.py" --h1 "$h1" \
  --inputs "$out/old" --dist "$DIST/r9" --out "$out/template"
```

- `--feedback` 从网页更正实际记录后，核对原版和更正版下载，再提交缺陷与规则反馈。浏览器仅确认匹配项目、成品摘要、编号、类别和说明的单条平台授权请求。将原命令重放要求得到同一回执。没有分析师的受控 Worker 只能验证方法反馈明确失败。
- 构建必须使用草稿自己的描述性标题及原始关联记录。第一次因 H2 后新建第二个项目而阻断 H3。第二次尝试把来源改到另一项目，不得出现候选和上线任务。再按真实来源发起新修订，核实三份签署全部重做、升级项目一致、原成品历史可读。
- `--in-flight` 单独验证受影响项目产生在途批次后的过期预演、恢复、按新范围再次签署、重启和回退。此例和前例都是受控 Worker 与真实发布、浏览器和运算工具的组合，批准仅限合成场景。
- `history_template.py` 对具有旧规范的第二版包调用发行 SDK 原始受管浏览器试装。网页的更正动作须自行保留匹配原模板，试装脚本只提交两份新原表。核对原件、更正后复算、失败后留存及额外 API 异常用例。独立预期只在本地比较。

## 成品反例和生成中断

使用上一步签名的第一版日报包。各命令只启用一个临时本地 Host，使用独立数据目录，且不安装接入包和研发包。无需 Docker 或模型账号。

```sh
"$python" -Bu "$live/history_oracle.py" --dist "$DIST/r9" \
  --package "$out/template" --out "$out/oracle"
"$python" -Bu "$live/history_restart.py" --dist "$REPORT_RELEASE" \
  --package "$out/template" --out "$out/restart"
"$python" -Bu "$live/history_restart.py" --dist "$REPORT_RELEASE" \
  --package "$out/template" --check runtime-change --out "$out/version-mismatch"
```

第一条从正式工作流取回两日成品，对副本分别制造合计翻倍但比率不变、漏行、重复组、公式替换、打印范围改变和错日。每次都必须同时被独立复算和留验对照拒绝。

`REPORT_RELEASE` 指向含本地计算恢复机制的解压发行目录。仅开发排障时可用 `--debug-host` 显式替换 Host，结果会在 `versions.json` 标注。第二条通过真实网页双击提交，在受管进程运行且尚未发布时强制停止自己的 Host，凭原数据目录重启。原执行、冻结输入、计划和业务对象都须不变。同一启动命令返回同一执行，次日另生成一份，再提交相同材料须复用原成果。两天的 `rendered.xlsx` 均与独立预期比对。若只复测原单，指定 `--check recovery`。

最后一条只修改临时副本的运行依赖清单，预期必须停在核对状态且无成品。早期没有冻结计算身份的在途记录仍须显式核对。可用 `cargo test --locked -p devdesk-host material_recovery` 单独验证历史材料授权、成品回执和调用者限制。

## 从真实 J1 项目继续

在 J1 已完成首次取回、主管关单、次日出表和岗位证明后，让 `CASE` 指向同一私有运行目录。只读操作须核对本地 Host 的实际数据根、原执行、三份审批、第一份报表和次日原件。使用 `snapshot.json` 内的 `release_id` 和 `workbook.id`，每一步均独立核对。

```sh
"$python" -Bu "$live/history.py" --case "$CASE" --sdk "$sdk" --out "$out/before"
```

后继动作保留相同的 `--case` 和 `--sdk`，选择新的 `--out`。有写入的命令还须附 `--release`。不得混用隔离项目编号与已交接项目编号。

| 动作 | 额外参数和核对 |
| --- | --- |
| `--action correct` | `--samples "$out/old/samples/correction"`。更正首单的原业务日，从历史页双击生成，确认只有一个新执行，旧文件可重新取回 |
| `--action second-project` | 保留原 Standard 与工作流，新项目使用独立超时值。升级时核实影响清单中的两项选择和包版本 |
| `--action rule`、`--action defect` | `--via-web --workbook "$BOOK" --description "$TEXT"`。从精确历史记录发起真实反馈。草稿须保留原批次、执行、发布、项目、包和文件摘要 |
| `--action method` | 参数同上，将启动原分析师付费讨论。只在授权后执行一次 |
| `--action method-review` | `--discussion "$METHOD"`。只读核对讨论的原始轮次、角色、模型、来源以及答复。评估、采用和后续执行仍须分别核实 |
| `--action submit-rule` | `--draft "$RULE" --workbook "$BOOK" --samples "$out/old/samples/public"`。仅在授权启动真实 Agent 后运行。网页核对草稿及全部公开样例摘要，保留原事项标题，提交关联修订。仅记录执行回执，之后另走业务补问和三次人审 |

修订时仅把公开样例送给接入团队。留验工作簿在 H1 后单独绑定。缺陷修复需要真实研发委托与复验，规则变更要再次签署并交接新版。任何一项仅有草稿、试装或历史链接时均需标明剩余工作。
