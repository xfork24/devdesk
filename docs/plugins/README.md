# 内置领域插件总览

DevDesk 内核自身保持领域无关，具体业务模型、目录模板、确定性处理器与工作台界面通过独立的**领域包（Domain Package）**交付。仓库的 `plugins/` 目录下维护两个随仓演进的正式领域插件：

- **[软件开发领域（`software-development`）](software-development.md)**：面向 Git 仓库、独立 Red/Green 测试、项目回归与 Pull Request 交付的工程开发插件，同时演练内核的 L2 工程扩展组（`engineering.git/1`、`engineering.tests/1`）与受控删除 RPC（`domain.entity.purge`）。
- **[电商出库领域（`ecommerce-outbound`）](ecommerce-outbound.md)**：面向订单审核、库房拣配质检与物流配送签收的业务履约插件，**零工程扩展依赖**，作为纯 L0/L1 领域包验证内核的领域无关性与 Web SDK/Kit 契约。

---

## 核心指标对比

| 维度 | `software-development` | `ecommerce-outbound` |
| --- | --- | --- |
| 包版本（`domain.json`） | `0.6.43` | `0.1.17` |
| 出厂目录版本（`bundle_version`） | `software-development-11` | `ecommerce-outbound-2` |
| 平台层级定位 | **L2 工程扩展参考实现** | **纯 L0/L1 领域无关参考实现** |
| 依赖扩展组（`requires.extensions`） | `engineering.git/1`、`engineering.tests/1` | 无（不声明任何工程扩展） |
| 依赖可选 RPC（`requires.rpc`） | `["domain.entity.purge"]` | 无 |
| 标准（Standard） | `Engineering Standard` (`v17`) | `电商出库履约规范` (`v3`) |
| 工作流（Workflow） | 3 个：Feature `v17`、Task `v14`、Repository Preflight `v1` | 3 个：下单 `v2`、库房操作 `v3`、物流配送 `v3` |
| 对象类型（Entity Types） | 4 种：`repository:1`、`test-configuration:1`、`feature:1`、`task:1` | 7 种：`order:1`、`sales-order:1`、`shipment:1`、`delivery-receipt:1`、`warehouse:1`、`carrier:1`、`stock-item:1` |
| 角色 / 能力 / Agent | 7 角色、184 Capability、161 Agent（7 × 23 组合） | 6 角色、6 Capability、6 Agent |
| 技能 / 规范 / 交付类型 | 15 Skill、17 Spec、24 Delivery Type | 7 Skill、19 Spec、19 Delivery Type |
| 领域工具 / 自定义权限配置 | 1 个领域 Tool、使用内核内置权限配置 | 10 个领域 Tool、3 个自定义 Permission Profile |
| Worker 处理器（`runtime/worker.mjs`） | 6 个（连接、探测、分支、PR、列表、交付验签） | 13 个（10 个领域工具 + 3 个证据验证器） |
| Web UI 贡献（`ui/contributions.json`） | 3 个（`branches` 首页、`delivery`、`engineering-settings`） | 4 个（`fulfillment` 首页、`orders`、`settings`、`workbench`） |
| 呈现目标与样式前缀 | `web.react`（`sdk: 1`, `kit: "0.6"`），`style_prefix: "sd-"` | `web.react`（`sdk: 1`, `kit: "0.6"`），`style_prefix: "eo-"` |

---

## 参考实现角色：L0/L1 vs L2

两套内置插件在架构上形成互补，为外部团队开发自定义领域包提供对照模板：

1. **纯业务领域包（L0/L1 范式 —— 参考 `ecommerce-outbound`）**
   - 仅依赖内核 L0（通用持久化、事件流、工作流编排、角色对话与经验、人工确认与核对）与 L1（领域包清单、对象类型 Schema、关系基数、领域 Worker 纯函数、`implementation: "domain"` 工具、通用 `operation_evidence` 验签门禁与 `@devdesk/web-sdk` / `@devdesk/web-kit`）。
   - 适合绝大多数非代码交付类业务（审批、履约、工单、运营、合规审查等），不引入 Git、代码工作区或沙箱测试扩展。
   - 所有状态转换通过对象关系链（如 `order → sales-order → shipment → delivery-receipt`）和纯函数证据验证器形成闭环。

2. **工程扩展领域包（L2 范式 —— 参考 `software-development`）**
   - 在 L0/L1 之上声明 `requires.extensions: ["engineering.git/1", "engineering.tests/1"]`，复用 `kernel/engineering/` 与 `devdesk-engineering` 提供的隔离工作区、Git 检出/发布/试合并/PR、独立测试运行器及项目回归能力。
   - 通过 `extensions` 节把领域专属策略（分支命名、PR 文案、测试入口探测、测试自检指南、Node/Python 报告器）挂接到内核扩展钩子，同时不将内核工具定义重复打入领域包目录。
   - 当业务需要突破通用软删除/移除、彻底清理实体及其关联工作区数据时，显式通过 `requires.rpc: ["domain.entity.purge"]` 向内核声明权限。

---

## 独立构建与打包

两个插件均自带声明式构建入口 `build.py`，内部调用领域 SDK CLI（`sdk/domain/cli/devdesk-domain.mjs`）与插件独立的 `web/vite.config.ts`，**编译期不依赖 Rust 内核源码**（设置 `DEVDESK_SDK` 指向已发布的 SDK 制品目录即可脱离主仓库构建）。

### 发布脚本一键打包

仓库根目录的 `scripts/release/package.sh` 支持按插件目录名独立打包，并将带版本号的 `.zip` 与 `.sha256` 校验文件输出到 `dist/`（可通过 `DEVDESK_RELEASE_OUT` 指定目录）：

```bash
# 打包软件开发领域插件 -> dist/software-development-0.6.43.zip
./scripts/release/package.sh software-development

# 打包电商出库领域插件 -> dist/ecommerce-outbound-0.1.17.zip
./scripts/release/package.sh ecommerce-outbound
```

### 直接调用 `build.py`（开发与测试）

本地联调或生成浏览器 E2E 测试所需的 `target/web/*.zip` 时，可直接运行插件根目录的 `build.py`：

```bash
# 构建完整 ZIP（自动使用插件自身的 Vite 配置打包 ui/web）
python3 plugins/software-development/build.py target/web/software-development.zip
python3 plugins/ecommerce-outbound/build.py target/web/ecommerce-outbound.zip

# 常用参数
#   --web-dir <dir>    复用已构建好的前端产物目录
#   --rebuild-web      强制重新编译前端产物
#   --runtime-only     跳过 UI（等价于传递 --no-ui），用于构建纯运行时/测试夹具 ZIP
#   --version          打印当前插件版本号
```

生成 ZIP 后，可在运行中的 Web Core「领域管理」页面导入并激活，或通过 CLI / RPC（`domain.install` → `domain.activate`）安装。配置目录、Worker 处理器与 Web 静态资源均随该包摘要（digest）冻结。

---

## 延伸阅读

- [软件开发领域插件详述](software-development.md) — 岗位矩阵、独立 Red/Green 测试、交付证据链与返工机制
- [电商出库领域插件详述](ecommerce-outbound.md) — 零工程扩展的 7 对象模型、3 条业务工作流与 13 个处理器
- [领域平台与扩展分层架构](../design/domain-platform.md) — L0/L1/L2 职责划分与插件运行边界
- [领域 SDK 文档索引](../sdk/README.md) — 编写自定义领域包、`devdesk-domain` CLI、Worker 运行时与前端构建工具链
- [Web 前端架构总览](../web/README.md) — Web Core、`@devdesk/web-sdk` 与 `@devdesk/web-kit` 协作方式
- [新开发者上手指南](../onboard/README.md) — 仓库结构与本地启动路径
