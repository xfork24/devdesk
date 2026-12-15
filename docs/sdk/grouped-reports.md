# 两份明细表生成日报

新版请参阅[材料处理修订 4](material-v4.md)，包括表单定位、校准分、结构化明细和命名多表报表。原版本调用仍有效。

本例供业务分析师和领域包作者练习从样本到首单的流程。用合成数据演示，行业口径及正式验收由需求方另行确认。

## 业务人员怎么说明

可以从这段话开始。

> 每天下午我会拿到工程量和人工两份表。请按项目和工区做一张日报。两个班组有时在同一工区各记一行。先把工程量和工时分别加起来，再算每小时完成多少立方米。报表要保留两位小数。当天有工时为零、单位不对或哪边缺记录的情况，请指出原表位置，等我更正。

在「领域接入」里新建事项，填写示例业务日。把工程量表和人工表分别放入「第一份输入」「第二份输入」。有固定空模板时选「空白模板」，历史成品、截图、补充说明放在「成品样例、图片和说明」。点击「检查材料」核对识别结果。表内文字仅作证据，图片和公式的识别结果需要复核。

分析师应追问分组键、日期归属、重复明细、小计、隐藏行、冲销、缺失记录、舍入方式、模板保留区、交接人和补正规则。比如示例的两行工程量是 12 和 18，两行工时是 3 和 9。正确总量为 30 和 12。若先连接四行而得到 60 和 24，虽然工效同为 2.50，报表仍然错误。

完整需求、实际验收结果、上线影响范围各确认一次。后续发现条件不完整时，在对应的待补充事项中答复或补件。业务口径变化要重新核对受影响的确认。安装完成后到目标项目选择业务日、上传两张表并点击「生成报表」。同日修改原件要增加修订号。下载后核对实际工作簿。浏览器接收回执记录收齐的数据，无法证明用户已本地保存或阅读。首单交接还须核对执行来源及独立复算结果。

## 生成合成样例

从仓库根目录运行，Python 环境需装有下文列出的依赖。

```sh
python3 -B scripts/dev/report_samples.py
```

脚本只写 `target/domain-onboarding/samples/`，可用 `--out DIR` 改用独立目录。同名不同内容会停止。每个用例有 `expected.json`，记录业务日、输入摘要、人工预先列出的期望值、精度或应拦截的问题。脚本不会调用报表引擎来生成答案。

| 目录 | 使用方式 |
|---|---|
| `public/` | 2026-12-14 公开讲解。输入为 `工程量.xlsx` 和 `人工.xlsx`，附 `预期日报.xlsx`、`说明.txt`、`口径示例.png` 和可选 `空模板.xlsx` |
| `holdout/` | 2026-12-15 练习验收，包含跨项目同名工区、不同明细基数和五入。不要随研发材料发送 |
| `pilot/` | 2026-12-16 练习首单。业务页面只上传两份输入 |
| `exceptions/zero`、`exceptions/formula`、`exceptions/combined` | 分母为零、未复算公式、组合错误，均应拦截 |

这些样本和生成器可供开发者读取。正式留验需要由独立验收者在研发环境外单独保管未公开的业务数据、预期和核算人记录。合成数据没有真实业务签署。

### 在验收环节单独提交另一业务日

签署完整需求后，在「业务说明与样例」的「独立留验」选择 2026-12-15。按公开样例的相同顺序上传 `holdout/工程量.xlsx`、`holdout/人工.xlsx` 和独立制作的 `holdout/预期日报.xlsx`。模板沿用签署时的版本，不要把预期成品当作模板。早期冻结且尚未签署验收的受管事项可以在封存时明确勾选参加。已签验收不会追加约束。

封存绑定本次接入事项和完整需求签署。三个文件须与公开试算原件区分，不能换件、随会话转交或由分析工具读取。Host 会把同一候选 ZIP 装入第二个隔离环境，用留验明细实际运行。试装结束后，独立校验器核对预期，包括工作表、布局、单元格类型、数值和数字格式。可下载实际成品，查看核对数量及凭据。发现差异时仅展示问题类别和位置，阻止验收。修复包后重新构建的候选沿用同一留验组。留验材料本身有误时须重新核对完整需求，取得新的签署。

## 运行条件

发行 SDK 需要 Node.js 24 或更高版本。推荐用 Python 3.13 建立专用环境，以下命令适用于 macOS 或 Linux。将 `DEVDESK_SDK` 指向解压出的 SDK 根目录。开发仓库中则指向 `$PWD/sdk/domain`，并将安装命令中的清单改为 `scripts/check/requirements.txt`。

```sh
python3.13 -m venv .report-venv
export DEVDESK_PYTHON="$PWD/.report-venv/bin/python"
"$DEVDESK_PYTHON" -m pip install --require-hashes -r "$DEVDESK_SDK/requirements.txt"
```

离线环境先在同平台准备 wheel 目录，安装时增加 `--no-index --find-links WHEEL_DIR`。目标 Host 启动前也要设置上述两个环境变量。受管签名构建由运维设置独立的 `DEVDESK_DOMAIN_SIGN_KEY`，使用可信 Ed25519 私钥的绝对路径，并将对应公钥登记到目标 Host。临时试装允许按审阅摘要安装自签包，正式发布另行检查目标信任。私钥和连接凭据不进入模型、领域包或样例。

XLSX 制表使用锁定的 Python 包。分析 PDF 还需要 Poppler 的 `pdfinfo`、`pdftotext` 和 `pdftoppm`。分析图片和扫描页需要 Tesseract，中文 OCR 还需 `chi_sim` 语言数据。缺少语言数据会标记部分结果，缺少解析器会返回错误。纯表格流程无需这些可选工具。运行含 ESM Worker 的额外领域包时，还需准备[隔离 Worker 环境](worker-runtime.md)。

## 规则与执行边界

[示范模型](../../tests/fixtures/domain-models/report-plan.json)符合 [v1 报表规则](../../sdk/domain/lib/materials/plan.schema.json)。业务界面接受自然语言。分析师和架构师将已确认的部分落成结构化规则，未覆盖的决定须保留为待处理项。现有能力不能表达的操作应转入研发委托，不能假设可执行。

- `sources` 恰好两项。按指定表名和表头行，校验分组键、业务日、单位与计量值。两表键名可不同，按相同次序对应。分别汇总再一对一核对键集合。默认拒绝隐藏行和负数，按声明跳过小计标签。
- `compute.op` 支持 `divide`、`multiply`、`add`、`subtract`。加减须同单位，除数不得为零。`scale` 为 0 至 8，舍入模式支持 `half_up`、`half_even`、`down`。
- `output.columns` 依次为分组列、左表合计、右表合计和计算值。示例在 `A1` 写业务日，在第二行写表头。可选 `template_sha256` 绑定外部模板，`capacity` 指定可清空的数据区行数。首次制表需提供该版本模板，后续可复用项目内已登记的同版本材料。
- 文件按批次最多 32 件、合计 64 MiB。每本工作簿最多 32 个工作表，读取上限为每表 256 列和 50,512 行，另限制单元格数量、合并范围和压缩包展开量。预览只展示有限行列、页码或识别词。核算不会只用预览行。
- 当前生产规则要求输入计量及输出结果为数值。禁止宏、外链、加密、未复算的输入公式及带公式的输出模板。多页复杂模板、跨日累计、动态行分配等另行建模和验收。没有外部收件或发件服务。

## 开发人员定向验证

以下命令供本地排查和构建测试，正常上线由受管流程调用。输出必须是新路径。

```sh
cli="$DEVDESK_SDK/cli/devdesk-domain.mjs"
node "$cli" discover > target-capabilities.json
node "$cli" build-report tests/fixtures/domain-models/report-plan.json \
  --out daily.zip --manifest daily.json --source-dir daily-source
```

可按[能力快照导入规则](cli-and-packaging.md#能力发现与领域模型)指定实际目标。固定日报默认使用 `rust` 单阶段工作流，Tool 完成读取、核算、制表和逐格回读。生成的 Standard、工作对象和结果关系随包安装。清单记录源码来源、工作流、模板和运行文件摘要，业务原件留在项目材料库。

### 已运行领域包的兼容升级

改变口径时先重签需求，增加模型修订号和包版本。以当前活动 ZIP 为输入，增量构建保留旧的 Standard、工作流、交付物、规范及实体契约。受管流程由 Host 取回原包，开发机可用同一条命令核查差异。

```sh
node "$cli" build-report revised-plan.json --previous-archive daily.zip \
  --out daily-next.zip --manifest daily-next.json --source-dir daily-next-source
```

已运行领域包升级时，将试点名称填写为唯一同名的现有项目。确认上线前，查看受影响项目列表、所选规范、配置摘要、在途状态和试点 ID。重名、配置变化、审核期间出现新项目、在途工作尚未排空或原引用无法解析都会阻止发布。选中的调度权限须允许自动派发、接收和完成工作。缺少权限会在预演时提示，升级不会擅自扩大权限。其他项目继续使用各自保存的旧版规范。此路径适用于同域固定制表包的增量版本，涉及自定义运行端、非兼容迁移或新增扩展需要另行验证。

激活前 Host 锁定该域的接单入口，直到新选择通过检查且试点可接单。首单完成、浏览器实际收件并独立复算后，其他项目再开放接单。重启沿用原发布记录和屏障。回退要求核对当前与旧包的精确摘要、当前配置及在途工作，恢复原规范和活动包。原执行及已交付材料仍留在项目中。首次安装没有旧版时，回退会停用入口并保留项目。

本机 `node "$cli" process-materials REQUEST.json` 接受 `operation` 为 `inspect`、`compile`、`preview` 或 `render`。分析和制表请求的 `materials` 各项需含 `name`、`sha256` 和 `path` 或 `content_base64`。试算和制表还需 `plan` 与 `day`。本机 `render` 可指定只创建新文件的 `output` 路径。受管请求只用 Host 封存的 MaterialRef，客户端无法指定服务器路径。

`lib/materials/trial.py` 在随机本地端口、临时目录和新凭据下安装同一 ZIP，走完整项目配置、工作流、结果来源及下载检查。`verify.py` 另读输入和成品，以有理数重新分组和舍入，并核对逐格数值、工作表和打印区域等。这两者与首次业务验收和上线批准分开记录。

```sh
python3 -B tests/entrypoints/report_materials.py
python3 -B tests/entrypoints/report_samples.py
node --test tests/entrypoints/report_sdk.mjs
python3 -B tests/entrypoints/report_trial.py --host target/debug/devdesk-host
python3 -B tests/entrypoints/report_package.py --host target/debug/devdesk-host --web web/dist/core
python3 -B tests/entrypoints/release_smoke.py --host target/debug/devdesk-host --web web/dist/core --holdout pass
python3 -B tests/entrypoints/release_smoke.py --host target/debug/devdesk-host --holdout mismatch
python3 -B tests/entrypoints/release_smoke.py --host target/debug/devdesk-host --web web/dist/core --holdout opt_in
python3 -B tests/entrypoints/upgrade_smoke.py --host target/debug/devdesk-host --web web/dist/core --drift
python3 -B tests/entrypoints/upgrade_smoke.py --host target/debug/devdesk-host --web web/dist/core --permission-probe
```

传入 `--web` 时，报表浏览器测试还要检查错误日期被拒绝、补正后可以下载、浏览器提交接收回执，以及相同业务日和修订重复提交后仍只有一份成品。

另有 `delegation_smoke.py` 检查跨项目投递、幂等和签收，可传 `--nested` 验证嵌套来源。`release_smoke.py` 使用专门的测试 Worker、一次性密钥和临时 Host 检查三次输出确认、受管发布和首单交接。两者只接受本地 Host 可执行文件。发布夹具以独立测试操作员身份对合成结果做确认，无法替代业务人员在正式环境签署。
