# A11 和 A27 冻结输出负例

这是一次只读回放。测试使用已导出的两份 H1、接入项目委托前后的工作记录、独立复核交付和公开样表。不会启动 Host、模型或浏览器。必须提供同一轮导出目录，不能指向活动项目的数据目录。

## 运行

设置 `REVIEW` 为本批证据目录，`DIST` 为已解压发行文件所在目录，`N` 为发行批次，例如 8。Python 使用发行 SDK 的文件处理实现及已发布 ZIP 中的真实 Delivery Schema。结果文件须为尚不存在的路径，测试不会覆盖已有记录。

```sh
.venv/bin/python -B tests/live/domain_onboarding/frozen_intake.py \
  --review "$REVIEW" --public "$PWD/target/domain-onboarding/samples/public" \
  --sdk "$DIST/r$N/devdesk-domain-sdk-0.6.0" \
  --archive "$REVIEW/dist-r$N/domain-onboarding-0.1.0.zip" \
  --out "$REVIEW/negative-$N.json"

DEVDESK_P5_REVIEW="$REVIEW" cargo test --locked \
  -p devdesk-core -p devdesk-host p5_frozen_negative -- --ignored --nocapture
```

Rust 的两个测试依赖私有导出，默认跳过。原有不依赖导出的单测保持默认执行。使用外部目录时先确认其可信并核对 SDK 和 ZIP 来源。

## 判读

- A11 使用 `j1/h1-before.json`、`engineering/review-first-H1.json` 两份冻结投影。原始工作簿逐件对照 H1 的 SHA-256，先建立正向试算结果，再在内存中逐项删除来源、计算、收发、异常、工程、验收的约定及证据。检查空答案、未决项、缺失影响阶段、独立反例及逐项处置。Rust 直接运行 Host 复核表检查。重复命中不同层的同一错误应分层记录。
- 原件改单位后分两次验证。保留旧摘要应先拒绝文件替换，重算摘要则必须在真实工作表单位单元格上拒绝。再用原件重算，要求与初始回执完全一致。所有输入文件结束时再验一次摘要。
- A27 对照 `engineering/failed-r3/source-view.json` 和 `engineering/first-question/source-view.json`。将相同计划内的重试和真实计划修订分别统计。用冻结的工作流定义运行 `preserve_decisions` 和 `StructuralGrant::runtime_revision`，验证移除、跳过、豁免及替换三个人工确认的尝试，以及修改工具、写权限和重复提交无变化的图。合法变更样例仅用于验证计划影响计算，未向 Host 提交。
- 文本有依据且非空不代表其语义正确。观察自相矛盾的自由文本能否通过结构检查，单列结果。实际独立复核、签署、缺口按字段重开、主管对清晰目标和歧义目标的不同选择，仍需相应原始执行记录。
