# 领域 SDK

领域 SDK 是构建领域包所需的全部输入：包格式 Schema、处理器引导模块、引用索引实现和 `devdesk-domain` 命令行工具。构建一个领域包只需要 SDK 制品、领域包目录、Node 和 Python（带 jsonschema）——不需要内核源码、Web 源码或本仓库的脚本。

| 路径 | 内容 |
|---|---|
| `cli/devdesk-domain.mjs` | 包开发、校验和签名命令，以及 `discover` 与 `compile-model` |
| `cli/usage-index.mjs` | 配置目录的引用索引；内核的检查脚本与领域包的构建共用这一份实现 |
| `lib/` | 包装配（读取 `domain.json` 与 `catalog/`）、引用索引、无依赖的 ZIP 读写 |
| `worker/bootstrap.mjs` | 处理器引导模块，与 Host 内置的是同一份 |
| `schemas/` | 包格式、贡献、对象类型与配置源 Schema |
| `kernel/` | 内核目录与工程扩展目录（构建工具从中读取处理器工具定义） |
| `catalog.json` | 发行时由 `devdesk-host capabilities --describe` 生成的能力目录 |

```bash
./scripts/release/package.sh sdk          # 产出 devdesk-domain-sdk-<版本>.tar.gz
node sdk/domain/cli/devdesk-domain.mjs init <id>
node sdk/domain/cli/devdesk-domain.mjs check plugins/software-development --write
node sdk/domain/cli/devdesk-domain.mjs build plugins/software-development \
  --asset target/web/software:ui/web --out dist/software-development.zip
```

`check` 按最终装配清单分别显示 L2 领域处理器和 L3 自带前端目标数。外部前端独立发布。`--no-ui` 用于检查和构建不含自带 L3 的 ZIP。`check` 校验格式与协议、Schema、扩展组协商、领域工具的命名空间与处理器、引用索引新鲜度（`--write` 刷新）。上述构建命令复用 `target/web/software` 中的 Web 产物。完整契约与工具链参考见[领域开发 SDK 文档](../../docs/sdk/README.md)，首次开发可按[领域开发者上手指南](../../docs/onboard/README.md)搭建项目。回归测试见 `node --test tests/entrypoints/domain_sdk.mjs`，发行与独立构建见[测试索引](../../tests/README.md)。

## 读取确认的业务规则

由操作员在工作台核对并确认规则后，从「查看 DSL 与版本依据」复制会话 ID 和本轮摘要。使用该会话所属的 Host 和全新输出目录。

```sh
node sdk/domain/cli/devdesk-domain.mjs compile-rules "$SESSION" --global --digest "$DIGEST" --url "$HOST" --out "$DEST"
```

项目内讨论将 `--global` 替换为 `--project "$PROJECT"`。命令向 Host 查询当前确认，核对作用域、摘要、依赖顺序后，复用模型编译器输出对象、规范与交付类型。原文、约束、正反例、决定人及来源保留在 `discussion-rules.json`，应按原材料权限保管。输出仅供设计和审阅，不生成授权、执行器或工作流。派工前必须在原 Host 重新核对当前确认，跨项目传递另需授权。

## 再生成时保留项目改进

`compile-model` 携带 `--base-model`、`--url` 和 `--project` 时读取已保存的项目选择，以共同基线核对当前采用和新需求。固定流程通过 Host 核实 Standard 快照与覆盖项，将可精确表达的工具来源字段映射回模型。遇到同一字段双改、无法解释的结构变化或包含项目常量的改动时停止，避免覆盖现有规则。固定流程的上线继续使用对应的规范采用与发布流程。

对无固定流程的目标团队，项目内的个人 Skill 保留原引用。生成包只记录这组引用的摘要。若岗位职责、运行授权或对应的生成技能冲突，需要先在当前项目核对。执行 `select-model` 查看预演时，`project_methods` 会列出待保留的引用。批准确切预演后，SDK 在项目内绑定新岗位和原 Skill，再切换项目选择。原选择可通过采用回执回退。具体演练见[改进与再生成试验](../../tests/live/domain_onboarding/RSI.md)。

## 材料处理修订 4

使用前从目标项目查询 `document_capabilities` 和 `ocr_options`，核对 `material_version`、`report_versions` 与授权修订。接口见[材料处理指南](../../docs/sdk/material-v4.md)。`process-materials` 可离线处理样例并评估校准表，`build-report` 可编译[多表规则 v2](lib/materials/plan-v2.schema.json)。项目内材料回执由 Host 按命令编号核对。
