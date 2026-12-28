# 第三轮分支验收记录

2026-12-29，基于 `3074e8180` 的开发中快照。以下为本地独立数据集和隔离进程的观测。维护者已通知在合入后启动 main 全量验收。两批结果分开记录。

## 行业包与执行

- D02、R14。点检日报源固定在 `dbbc1739c5345ff802292174a8433e6af5847e86`。干净检出自带 SDK 拒绝 service.description，指定仓内 SDK 后重建的 1.0.1 与本地参考 ZIP 一致，SHA-256 为 `1378842b2af158d21cf1a982964a2a41ad962817d46330e82033e429acb4226b`。尚未比对正式发布清单。
- 公开合成图种子 2604，使用本机 glm-ocr:latest。原包在两端把 NORTH6 高置信读成 NORTH。裁剪框止于第 588 像素，字迹延至 592。仅在临时检出把宽度从 0.19 改为 0.23，测试版本 1.0.2，48 项通过。与原包相比仅清单和处理器改变。未改外部仓库，未分发任何示例。
- 共用一次临时签名，双端安装的 ZIP 摘要为 `b0ae3d8ee7632f35b3ffa1933e4a716941ca87a7cf9189d53bc8c0043311003c`。修正裁剪后开发通过，生产固定部署原来在第四步才拒绝 workbook。现将同一 SDK 工作簿处理、限制和预检接入生产，固定部署也检查材料。开发重启、生产 Runtime 和 Control 切换后通过。Chromium 只需确认 8 项中 3 项，修改 bearing_temp，确认重放，SDK 下载并用 openpyxl 独立复核。API 与浏览器路径报表摘要均为 `85836630027869477935324f11a9a5507b709e879f8d634fce4a4931d4060380`。
- D17。请求 `0e92b53d-5758-4e56-9417-5e8cf648805a` 有 12 条归档事件，检查点储存 33882 字节，重建 158713 字节，3 条对象元数据，桶内共 246543 字节。单样本不推算长期成本。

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
