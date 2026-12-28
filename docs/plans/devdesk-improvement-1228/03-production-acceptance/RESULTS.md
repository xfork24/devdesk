# 第三轮分支验收记录

2026-12-29，基于 `3074e8180` 的开发中快照。以下为本地独立数据集和隔离进程的观测。维护者已通知在合入后启动 main 全量验收。两批结果分开记录。

## 行业包与执行

- D02、R14。点检日报源固定在 `dbbc1739c5345ff802292174a8433e6af5847e86`。干净检出自带 SDK 拒绝 service.description，指定仓内 SDK 后重建的 1.0.1 与本地参考 ZIP 一致，SHA-256 为 `1378842b2af158d21cf1a982964a2a41ad962817d46330e82033e429acb4226b`。尚未比对正式发布清单。
- 公开合成图种子 2604，使用本机 glm-ocr:latest。原包在两端把 NORTH6 高置信读成 NORTH。裁剪框止于第 588 像素，字迹延至 592。仅在临时检出把宽度从 0.19 改为 0.23，测试版本 1.0.2，48 项通过。与原包相比仅清单和处理器改变。未改外部仓库，未分发任何示例。
- 共用一次临时签名，双端安装的 ZIP 摘要为 `b0ae3d8ee7632f35b3ffa1933e4a716941ca87a7cf9189d53bc8c0043311003c`。修正裁剪后开发通过，生产固定部署原来在第四步才拒绝 workbook。现将同一 SDK 工作簿处理、限制和预检接入生产，固定部署也检查材料。开发重启、生产 Runtime 和 Control 切换后通过。Chromium 只需确认 8 项中 3 项，修改 bearing_temp，确认重放，SDK 下载并用 openpyxl 独立复核。API 与浏览器路径报表摘要均为 `85836630027869477935324f11a9a5507b709e879f8d634fce4a4931d4060380`。
- R14。请求 `0e92b53d-5758-4e56-9417-5e8cf648805a` 有 12 条归档事件，检查点储存 33882 字节，重建 158713 字节，3 条对象元数据，桶内共 246543 字节。单样本不推算长期成本。

## 权限与可靠性

- C10、D03。会签人快照按允许字段返回，限制重复投票和自己审批，保留决定依据。生产会签浏览器用例验证 3 票。常规 Host 关闭静默授权。隔离演练改用独立开关，需在 main 复验。身份提供方、撤权旧会话与四道正式独立签署仍需独立证据。
- D04、D05、D12。租户与测试账本、缺失用量诊断、方法导出预览与摘要绑定有定向验证。未验证真实跨组织部署及归档全量恢复。D06 对委托中的公开问题和签署事实作唯一匹配，歧义交人。5 秒检查变化，最长等 300 秒。720 次修订的模拟回归未代替一小时实测。
- R05、R11、D22。Host 定向 20 项、编排 21 项、交付 25 项、生命周期 12 项、Node worker 7 项通过。Pi、Codex 等仅探测版本，未发现 DSH 可执行文件。脚本驱动不能证明所有真实驱动的长交付及恢复。
- R12。macOS、PostgreSQL 17.12、MinIO、Node 24.13.0、Python 3.12.14。30 秒租约故障演练 30.065 秒接管，32.439 秒完成，任期从 1 到 2，一次完成。U 升级用第二轮到第三轮中间版本，非最终制品。工具修订检查历史 11 对 10，统一读取内核修订后基线降到 7。CI 增加制品身份和校验，尚待远端确认。
- 运行时分组选跑首次 9/11。时钟偏移用例遇到超时和过期租约，增加时序记录，四个偏移单测与整组重跑通过，未证明偶发问题已消除。嵌套操作被拒后测试父处理器仍反复提交，改为传递子失败并核对无入账。两组重跑均通过，分别 163 秒和 105 秒。

## 复跑

先显式选择获授权的点检源码及其本地参考包。输出目录每次新建。临时签名不同，跨次比较 candidate.json 的 files。开发和生产必须使用同一次签名的 signed.zip。

```sh
python3 tests/entrypoints/runtime_candidate.py --source "$INSPECTION_SOURCE" \
  --revision dbbc1739c5345ff802292174a8433e6af5847e86 \
  --reference "$INSPECTION_SOURCE/dist/equipment-inspection-1.0.1.zip" \
  --sdk sdk/domain --out "$OUT/candidate" --widen-area
python3 tests/entrypoints/runtime_inspection.py --host "$HOST" --report "$OUT/candidate/signed.zip" --out "$OUT/dev"
python3 scripts/check/runtime-suites.py saga-isolation saga-orders --host "$HOST" --out "$OUT/retry"
```

分支现场保留在原工作树 target/round3 下的 clean、fixed2、dev4、cluster6、lease 和 rerun。尚未签收多机、付费、真实商户、容量和正式业务关卡。

## 2026-12-29 · 补测及修复

此前结果描述的是中间版本。以下补测在 625398940 后的原工作树运行，采用隔离数据、回环模型、临时公钥和测试账本。授权、费用、委托及交付原始读数见[责任与回执](RESPONSIBILITY.md)。制品可复跑步骤见下文，运行中产生的授权信息和第三方归档不入库。

### 行业首单、恢复与存储

- D02、R14。点检日报上游修订和本地参考归档同前。另从交付历史定位到 a4afffd，关联交付 b0e19e7a-198b-2153-64af-6d4297b208e0。上游 Releases 未返回可比对的正式清单。参考归档可重建，不能从提交说明推断签署或正式接收。
- 生产 D 的请求 `a75d7f78-06b6-4064-a84f-67e692db9d69` 在补问期间换 Runtime 和 Control，浏览器从 3 项待复核内容中改正 bearing_temp，核对 8 个字段。开发侧默认确认原值所得报表与生产只差该单元格（317K 和 317K-R）。新增 `--compare-cluster`，检查同一签名包、原图、请求与复核数量，再从开发侧提交相同修正。两份 XLSX 逐字节相同，SHA-256 为 `85836630027869477935324f11a9a5507b709e879f8d634fce4a4931d4060380`。另测错误日期拒绝、重复命令、重启后草稿与旧结果重读。
- 在无服务连接和空 PATH 环境重放归档，12 个事件、7 次决定一致，末次检查点与独立下载、原图摘要相符。PostgreSQL 17.12 在线检查点 33,894 字节，历史列 158,740 字节，归档紧凑 JSON 146,114 字节。3 个已固定对象逻辑大小共 245,243 字节，采样时尚未标记 referenced，无 reserved 记录。桶内文件共 246,505 字节，上传元数据 353 字节。字节数有不同编码和生命周期，不能相加推算长期增长。
- Q 配额通过。V 将带签名的识别策略替换后，旧测试仍信任原包的公钥，且只给 Runtime 设置连接，导致 Control 先后拒绝发布和路由。现在仅信任变体的临时公钥，Control 启动前提供授权元数据，只有随后启动的执行进程取得回环测试凭据。复跑通过，含有费用但缺正文的回执。该用例的 HTTPS 端点为合成服务。

### 故障、授权时间与交付关联

- R05、R11。按请求隔离 JS 上下文，在 Node 测试中比对 A/B/A 和新进程，检查模块变量及全局变量。真实 Docker 验证池超时回收。执行器授权上限维持 120 秒、单次模型上限 90 秒，扣除 Control 接纳耗时，保留 8 秒回执时间。隔离容器按启动进程标记，核对本次所有执行器及其退出后遗留的容器，避免并发测试互相误报。executor 8 个场景整组通过，含拒绝、无回执、取消与排空。采样启动 2,385 ms，模型 31/49 ms，回执 34/165 ms。同一轮两次回环调用，无真实模型成本结论。
- R12。saga-payment、saga-manual、saga-targets、saga-settlement、replay 通过。U 从第二轮 Host 到本轮中间 Host，核对可逆迁移、缩减存储和在途退款，5 次到达对应 5 次生效，无未结预留。相邻候选的实测不承诺开发期旧库兼容。仍以首个上线版作为正式兼容基线。30 秒租约接管门槛沿用 35 秒。独立机器、真实商户、云存储、四小时以及计划内停写 30 秒、非计划恢复 120 秒、四节点 2.5 倍均不能由本机数据签收。
- D17。修订命中已降至 7，未放宽门槛。发布候选按准确 Git 提交关联 runtime 构建、部署、分组测试和夜间演练，按尝试号合并重跑证据，报告缺失及失败。配置 RUNTIME_EVIDENCE_MAX_HOURS 时显式判过期，未配置时报告年龄。回查 c6e8f450d 的 Actions 发现依赖哈希与 Linux 安装目录权限问题，补齐哈希并限定测试解包的 umask，保留部署权限检查。625398940 没有 main 同版本运行，不能借用旧结果。
- 驱动修复及实测范围见[第四轮结果](../04-developer-experience/RESULTS.md)。此前只探测本机命令的判断已由托管镜像实测更新。

### 复跑要点

在仓库根目录指定已授权的 DEVDESK_REPORT_SOURCE、HOST 和空的 OUT。预先构建 Web Core、安装测试依赖，并启动本机 OCR 和 Docker。临时签名每次重新生成，核对两端使用同一文件及去签名后的内容。

```bash
export DEVDESK_SDK="$PWD/sdk/domain"
python3 tests/entrypoints/runtime_candidate.py --revision dbbc1739c5345ff802292174a8433e6af5847e86 \
  --reference "$DEVDESK_REPORT_SOURCE/dist/equipment-inspection-1.0.1.zip" \
  --sdk "$DEVDESK_SDK" --out "$OUT/candidate" --widen-area
for suite in D Q V; do
  python3 tests/entrypoints/domain_runtime.py --suite "$suite" --topology processes --host "$HOST" \
    --report "$OUT/candidate/signed.zip" --report-trust "$OUT/candidate/candidate.json" \
    --out "$OUT/$suite" --inspection-browser || exit 1
done
python3 tests/entrypoints/runtime_inspection.py --host "$HOST" --report "$OUT/candidate/signed.zip" \
  --compare-cluster "$OUT/D" --out "$OUT/dev"
python3 scripts/check/runtime-suites.py executor saga-payment saga-manual saga-targets saga-settlement replay --host "$HOST" --out "$OUT/suites"
```

### 恢复演练的独立对账

用发布版 Host、双 PostgreSQL 同步复制、双对象存储、独立进程目录和 mTLS 代理，按以下命令验证长测入口。设置 `--ha-soak-seconds` 后，Control 固定备库身份，每秒递交一单并用原键重复提交，持续查询终态和独立 feed。第一分钟停止一个 Control，随后每十分钟交替中止 Runtime 或 Control。保留独立客户端确认清单及按分钟采集的进程 RSS、连接数、同步状态和数据库大小，最后从备库按请求号与输入内容核对唯一完成事件。未设置该参数时保留原滚动升级演练。

```bash
python3 tests/entrypoints/domain_runtime.py --suite HA --topology machines \
  --ha-soak-seconds 133 --host "$HOST" --out "$OUT/ha-smoke"
```

固定备库的第一次预演 134 笔、重试 3 次、最终失败 0。增加独立内容对照后再跑 134 笔，重试 2 次，最终失败 0，备库逐条匹配 134 笔。拒绝旧凭据、镜像读取和网络分区后换主均通过。该例用 3 秒测试租约，不能替代 30 秒租约的门槛验证。四小时须在新目录指定 14400，检查 24 次注入、时间曲线和其他不变量。单机多进程仍不属于独立多机。
