# L1 材料处理增强实施记录

**2026-12-15** · [计划](PLAN.md) · [修订 4 调用指南](../../sdk/material-v4.md) · [Web 类型](../../../web/src/sdk/material-processing.ts)

M1–M3 的平台实现和合成场景已通过隔离验证。现有项目尚未切换。技术结果覆盖固定表单、明确行列边界的明细和单业务日多表报表。现场准确率、正式收货试点与上线审批仍需单独验收。

## 交付范围

| 阶段 | 已完成 | 边界 |
|---|---|---|
| M0 | 基线为 DevDesk `10370967`，旧 SDK 0.6.0 和打桩 0.2.7。记录旧工具回放、文档读写、OCR、批处理与样本口径 | 未以合成样本确定上线误放上限 |
| M1 | [表单定位](../../../sdk/domain/lib/materials/layout.py)、[校准](../../../sdk/domain/lib/materials/calibration.py)、[回执核对](../../../crates/host/src/transport/material_v4.rs) 和打桩 0.2.8 工作台 | 锚点、区域、单位、阈值及人工决定由 L2 管理。需要明确模板。校准表需独立标注后由管理员配置 |
| M2 | [结构化提取](../../../sdk/domain/lib/materials/extract.py) 支持原图、原生文本、CSV、XLSX、DOCX 和混排 PDF。支持重复表头、条件续行和分页。复用原有 Word 与 Excel 写入 | 复杂合并、模糊列界、缺少识别证据或截断需复核。跨读取窗口的续行需保留页段并核对。当前回执有大小限制，超限拆分读取 |
| M3 | [计划 v2](../../../sdk/domain/lib/materials/plan-v2.schema.json)、[核算与独立复算](../../../sdk/domain/lib/materials/report_v2.py)、[SDK 编包](../../../sdk/domain/lib/report-package.mjs) 及工作台 | 同一业务日，含模板最多八份 XLSX。原有双表接入向导及其受管留验保留 v1 合同，多表从 SDK 构建 |
| M4 | 按计划保留可选项 | 未引入 Office 到 PDF 转换器 |

内核目录更新到 `core-v16`，`material.process` 从 17 项增加到 19 项，继续按七类展示。新增 `layout`、`extract`。校准为 `recognize` 可选参数，多表为 `preview` 与 `render` 的第二版规则。离线 `calibrate` 不占 RPC 操作数。旧材料工具和 v1 的 Python 运行文件保持原样。恢复重入仅对精确版本和合格的本地制表开放，新规则有独立运行文件指纹。

## 技术验收

| 路径 | 实测结果 | 复验入口 |
|---|---|---|
| A 日报 | 两类固定表式、旋转、斜框、缺边、未知与多解、人工四角。工作台实测整图识别 → 定位 → 分区识别 → 来源核对。合成日报 6 项自动通过、1 项待处理。人工纠正、明确留空、刷新、审批、下载、Excel 独立回读通过 | [离线测试](../../../tests/entrypoints/material_v4.py) 和同级 `chec-integration-test/authoring/smoke.py` |
| A 升级 | 0.2.7 等待人工确认时在临时项目强制激活 0.2.8。升级前后步骤编号、状态、输入摘要与输出完全一致。随后完成合成流程并核对下载件 | `PILE_MANUAL_GATE=1 PILE_UPGRADE_KEEP_WAITING=1 PILE_UPGRADE_FROM="$PWD/dist/pile-driving-report-0.2.7.zip"` |
| B 收货 | 原生 PDF 第一页与扫描第二页合并，Tesseract 识别渲染页，核对 BETA 16、ALPHA 284 及页码。按同组数据生成 Excel 和 Word 后分别提取，数值一致。错页、跨原件或项目、错误摘要、分歧、预算、回退及撤权均有反例 | [Host 合成场景](../../../tests/entrypoints/ocr_host.py) |
| C 三表 | 同组订单 100，送货 50 + 30，实收 40 + 37。输出未送 20、未收 3、实收 2 行、实收率 0.770。更换上传顺序输出一致。零除、单位、缺键、重复名称、公式、日期、模板和试算摘要漂移按预期拦截 | [三表浏览器测试](../../../tests/entrypoints/report_package.py) 加 `--multi` |
| 旧版与互操作 | 双表原流程和浏览器下载、脚本调度与固定流程核对通过。旧版安装、激活、建项目、等待首单及回退阶段中断恢复通过。接入包独立检查、嵌套委托、重启恢复与软件开发接单检查通过 | [发布恢复](../../../tests/entrypoints/release_restart.py)、[跨包恢复](../../../tests/entrypoints/delegation_restart.py)、[接单](../../../tests/entrypoints/software_intake.py) |

离线计数为新增 9 组、既有报表及文档 26 组、SDK 和批处理 8 组、打桩包 34 组。Host 材料恢复 2 组，另跑了原有报表调度集成测试。SDK 和 Web 在隔离目录用仓库发布脚本打包并验证校验和。浏览器用解包后的制品安装并执行三表包，输出摘要与直接运行结果一致。

### 150 张固定收货单

同一台 macOS 主机，Apple Vision 本机引擎。150 张不同的合成印刷单，单张 800 × 180，每张 1 个数字字段。每 8 张一批串行执行，最后一批 6 张。图片生成和能力查询在计时前完成，从上传开始，计入 Host、识别、定位和字段提取，不含人工等待和 Excel 输出。

- 首个可用字段 12.90 秒，整批 280.22 秒。按每张从所在批次开始上传到可用字段计，P95 为 16.56 秒。
- 300 次识别尝试，包括整图和字段各一次，额外重试 0，定位失败 0，缺分 0，外发 0，模型预留费用 0。
- 原始阈值 0.90。自动通过 150 / 150，复核 0，错误自动通过 0 / 150。只测清晰印刷数字。实际手写、模糊、不同引擎及两种日报的独立盲测仍未完成。
- 离线校准测试另含满分错识、缺分、模型变更和训练集泄漏。仅验证机制，不将合成训练表设为项目默认。

## 制品与重跑

| 制品 | SHA-256 |
|---|---|
| 基线 Host debug | `a422427389b212d8e030fd5449641ed0319e35cc11cdab82a8fcc5992d92e13a` |
| 基线 SDK | `0f523839fe584f807f7741fb7228c316f08cec6d27ef39af8a68eb0d2e9a4f99` |
| 保留的打桩包 0.2.7 | `7820f967a5bcfc2ace566c9c08472c12409bbc45c13bb36a78cf5e880ee8d813` |
| 新 Host debug | `72551cfcb521c816f3b9896c28bbfb14749b13d624bc805d57b69d55c2270c89` |
| 新 SDK 0.6.0 | `563198f3f3a371330b39e3f19b3aa639428916bd233d1e2c41a2e1ab104e18b9` |
| Web Core 0.6.0 | `0b9e7e7219c32066bab1fa18501f682d8e82cb20340b09b766599e68c7a617b1` |
| 打桩 0.2.8 | `3c7a1da4873a816d652b168ea99f4d94f90d2221772942013cff7ccca0c19b9c` |
| 浏览器下载的三表 Excel | `cc6d3103373cf5f5762a1bbdd66195e7692c253c1515e1cf5364cfcd77f29e76` |

本地制品与三表示例位于忽略目录 `target/l1-release/`，不属于正式发布。复验使用新建临时数据、回环 Host 和合成材料。运行前准备 Python、Node、Web Core 和浏览器依赖。完整扫描页测试需要 Poppler 和本机 Tesseract。

```bash
cargo build --locked -p devdesk-host
export DEVDESK_PYTHON="$PWD/.venv/bin/python"
host=target/debug/devdesk-host
"$DEVDESK_PYTHON" -B tests/entrypoints/material_v4.py
"$DEVDESK_PYTHON" -B tests/entrypoints/ocr_host.py --host "$host"
"$DEVDESK_PYTHON" -B tests/entrypoints/ocr_host.py --host "$host" --batch 150
"$DEVDESK_PYTHON" -B tests/entrypoints/report_package.py --host "$host" --web web/dist/core --multi
"$DEVDESK_PYTHON" -B tests/entrypoints/report_package.py --host "$host" --web web/dist/core
"$DEVDESK_PYTHON" -B tests/entrypoints/release_restart.py --host "$host"
cargo test --locked -p devdesk-host material_recovery
node --test tests/entrypoints/report_sdk.mjs tests/entrypoints/material_batch.mjs
```

## 上线前的剩余工作

1. 以同源隔离的真实留样分层盲测，冻结可接受误放率、覆盖率、延迟和成本。未配置校准时保持旧评分方式。
2. 真实收货项目需业务负责人确认需求和共享范围。按同一收货版本串联接入、试装、首单、出库委托及差异签收。现有跨包测试验证的是通用机制。
3. 切换时保留旧 ZIP、待审批状态、历史制品和既有人工决定。旧批次继续使用冻结配置。尚未安装到使用中的项目，未代签真实业务。
