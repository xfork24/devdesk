# 日常测试、排查与发布上线

本篇整理领域插件从日常迭代、自动化验证、按症状排错到版本发布与回滚的完整操作手册。

---

## 1. 日常开发循环与自动化检查

推荐的日常迭代节奏：

**修改源码 → 更新索引/静态检查 → Lint & Typecheck & 前端构建 → 本地 `bootstrap.mjs` 处理器单测 → 打包 ZIP → `verify` 核对目标 Host → 导入并激活 → 独立测试项目回归**

### 标准检查命令清单

```bash
# 1. 若修改了 catalog/ 引用关系且声明了 usage_index，先刷新索引
node "$DEVDESK_SDK/cli/devdesk-domain.mjs" check "$PLUGIN_DIR" --write

# 2. 前端边界 Lint、TypeScript 类型检查与 Vite 生产构建
npm --prefix "$PLUGIN_DIR/web" run lint
npm --prefix "$PLUGIN_DIR/web" run typecheck
npm --prefix "$PLUGIN_DIR/web" run build

# 3. 完整包校验（含 CSS style_prefix、Schema、工具闭包与合并的 Web 产物）
node "$DEVDESK_SDK/cli/devdesk-domain.mjs" check "$PLUGIN_DIR" \
  --asset "$PLUGIN_DIR/web/dist:ui/web"

# 4. 核对目标 Host 能力（有认证密钥时设置 DEVDESK_VERIFY_ACCESS_TOKEN）
node "$DEVDESK_SDK/cli/devdesk-domain.mjs" verify "$PLUGIN_DIR" \
  --url "$DEMO_HOST_URL"

# 5. 生成发布 ZIP（仅测后端/生成无 UI 夹具时可传 --no-ui）
node "$DEVDESK_SDK/cli/devdesk-domain.mjs" build "$PLUGIN_DIR" \
  --asset "$PLUGIN_DIR/web/dist:ui/web" \
  --out "$PWD/my-domain-0.2.0.zip"
```

### 从源码构建

新建的独立领域工程自带 `build.sh`。准备好 SDK 和网页资源后运行 `./build.sh`，在仓库的 `dist/` 中取回 ZIP。脚本使用 SDK 的校验与打包命令。测试、签名和上线仍按发布流程执行。

### 自定义 `build.py` 模式

随着迭代频繁，建议仿照两个内置插件在领域包根目录放置一个 `build.py`（记得加入 `domain.json` 的 `exclude`），统一串联 Vite 构建、外部输出目录与 `devdesk-domain build --asset <web_dir>:ui/web`：

- 支持 `--runtime-only`（透传 `--no-ui`），方便快速产出纯运行端夹具用于自动化测试；
- 支持 `--web-dir <dir>` 复用已构建的前端产物，加速 CI 分阶段构建；
- 透传 `DEVDESK_PYTHON=sys.executable` 与 `DEVDESK_SDK`，确保完全不依赖内核源码即可独立构建。

参见 [CLI 与打包](../sdk/cli-and-packaging.md) 与 [领域制品验收](../../tests/README.md#领域制品验收)。

---

## 2. 高频故障按症状排查

更多 Host 运维级排查见 [运行指南：按症状排查](../design/run-binary.md#按症状排查)。

| 可见症状 | 常见根因 | 优先检查与修复方法 |
|---|---|---|
| **`devdesk-domain check` 报错：路径不匹配 / 未收录文件 / 索引过期** | ① `entity_types` 未映射到 `configurations/entity-types/*.json`；② `catalog/` 残留未登记文件；③ 引用变更后未刷新 `usage_index`；④ CSS 选择器漏加 `ui.style_prefix` | ① 配置 `"assets": [{"directory": "entity-types", "prefix": "configurations/entity-types"}]`；② 清理 `catalog/` 多余文件；③ 执行 `devdesk-domain check <dir> --write`；④ 核对每条 CSS 规则是否含 `.${style_prefix}...` |
| **`docker pull` 报 `invalid reference format`** | 直接对 `GET /capabilities` 返回的裸摘要执行了 `docker pull "$worker_image"` | 必须带仓库名前缀执行 `docker pull "node@$worker_image"` |
| **ZIP 构建通过，但激活失败（`domain_worker_failed` / `domain_worker_unavailable` / 握手不符）** | ① 目标 Host 缺少所需能力或扩展组；② 本地未拉取固定 Worker 镜像或 Docker 未启动；③ `runtime/worker.mjs` 导出的 `handlers` 键与清单不一致、或含外部 `import`/语法错误；④ 证据验证器声明了 `core` | ① 先跑 `devdesk-domain verify <dir> --url <host>`；② 用 `docker image inspect "$worker_image"` 确认镜像存在；③ 用 `bootstrap.mjs` 跑 `describe` 核对导出列表；④ 移除 `operation_evidence` 验证器的 `core` 声明 |
| **导入时报版本/摘要冲突或容量超限** | ① 同一 `id` + `version` 存在内容不同的已安装包；② ZIP 超过体积或条目数上限 | ① 递增 `domain.json` 的 `version`；② 若确需替换本地同版本测试包，先停用并删除旧测试包再导入；③ 排查 `exclude` 是否漏排 `web` / `node_modules` |
| **激活成功，页面加载失败或提示不兼容** | SDK/Kit 版本不匹配、模块导出名错误、ZIP 缺页面入口或样式 | 核对 `sdk`、`kit` 和 `bindings[].export`，再检查实际 ZIP。默认隔离模式查看 `/domain-sandbox/` 与 `/sandbox-assets/` 响应 |
| **隔离页面的 RPC 返回 `permission_denied`** | 方法缺少声明、超出页面能力，或项目归属与领域不符 | 核对 `requires.rpc`、目标领域和项目 ID。全局管理操作从核心工作台发起 |
| **页面使用 `@devdesk/web-kit` 报错或无数据** | 直接传了 `useDomain().project` 给 Kit 组件，或未包裹 `ConfigurationScope.Provider` | 通过 `query.ui_bootstrap` 取出 `data?.active_project` 与 `data?.runtime_installations`，并包在 `<ConfigurationScope.Provider value={{ request, projectId, storageNamespace }}>` 内 |
| **调用带 `core: "domain.entities"` 的处理器报缺项目** | 在前端用了 `invoke(handler, input)` 而不是带 `project_id` 的 `request("query.domain.invoke", ...)` | 改用 `request("query.domain.invoke", { epoch, project_id: project.id, handler, input })` |
| **请求返回 `domain_epoch_conflict`** | 管理员切换、卸载或重新激活了领域包，客户端仍持旧 `epoch` | 监听 `/domain-events` 重调 `query.domain.active`，用新 `epoch` 重新读取项目与对象版本后再操作 |
| **流程停住、卡在某步骤或未生成交付对象** | ① Agent 步骤处于 `waiting_input`；② 步骤设了 `confirmation: "human"` 尚未确认；③ `operation_evidence` 验证器返回 `{ allowed: false, reason }`；④ `owner_relations` 或输出 Schema 校验失败 | 按 `project_id` + `execution_id` 查 `query.domain.workflow` 与 `query.history`，区分等待输入、人工确认、门禁原因和产物校验错误；确认原因后再补充输入、重试或返工 |
| **Agent 无法启动或找不到领域工具** | ① `defaults.json` 缺少 `role_agent_bindings` 或模型凭据/Harness/Sandbox 未就绪；② 领域工具未加入 Capability 的 `tools`；③ 提示词或测试里写错了 Agent 工具名 | ① 在「设置」检查运行准备状态与凭据；② 确认 `capability` 采用了该 `tool` 修订；③ 核对 Agent 侧工具调用名格式为 `devdesk_<点转下划线>` |

---

## 3. ZIP 包格式上限与版本生命周期

### 硬性包体限制

Host 在 `domain.install` 阶段强制执行以下上限（详见 [包格式与限制](../sdk/kernel-sdk.md#包格式与限制)）：

| 限制项 | 上限 | 建议做法 |
|---|---|---|
| **压缩包总大小** | `2 MiB` | 将 `web/`、`build.py`、测试夹具写入 `exclude`；前端依赖全部保持 React/SDK/Kit external，不重复打入包内 |
| **解压后总大小** | `8 MiB` | 控制内联文档与静态资源体积，不在包内塞入大二进制文件 |
| **ZIP 条目数** | `1024`（含 `manifest.json`，其余文件最多 `1023`） | 合并小片段，避免在 `catalog/` 或 `ui/web/` 产生海量碎片文件 |

### 激活、热更新、卸载、删除与「强制」操作

在「领域管理」与对应 RPC（`domain.activate` / `domain.deactivate` / `domain.uninstall`）中，请清楚区分以下操作边界（详见 [安装、激活和版本](../design/domain-platform.md#安装激活和版本)）：

1. **常规版本升级与回滚**：
   - 同一领域 `id` 的多个版本可同时安装在 Host 中，点击目标版本行的「激活」即可切换或回切；所有兼容版本共享 `data/<domain-id>/projects/` 下的项目与历史。
   - **同领域在线热更新**。未依赖 L1 扩展的领域包若保留原运行入口、处理器签名、对象类型结构和已有源修订，可以在流程运行期间启用兼容的新版本，例如仅更新 Web 界面或追加源修订。
2. **「卸载」（`domain.deactivate`）vs「删除」（`domain.uninstall`）**：
   - **卸载**：停用当前活动领域（回到空领域），**保留安装记录、ZIP 包和全部项目数据**，随时可再次激活。
   - **删除**：移除 Host 中的安装包记录和 ZIP 数据，**仍然保留已保存的项目数据**。默认仅允许删除未激活的版本；已有在途工作流或待核对仓库操作时，卸载/切换/删除会返回包含项目名的 `domain_busy`。
3. **每行独立的「强制」复选框（`force: true`）**：
   - 在「领域管理」已安装包列表中，每一行的「删除」按钮旁都有一个独立的**「强制」**复选框。
   - 勾选后，该行的「激活」「卸载」「删除」操作将传入 `force: true`，**跳过项目活动检查**（允许在有在途工作流或待核对操作时切换、停用，或在确认后直接删除当前活动包）。
   - 强制操作**仍会校验活动代次 `epoch` 和包完整性**，并且**保留全部项目数据、冻结的工作流修订与仓库操作记录**；重新导入并激活同一领域包后可继续打开原项目。
4. **并行调试隔离**：需要同时调试两个不兼容版本或两个测试场景时，为不同 `devdesk-host` 进程指定各自独立的 `--data` 目录与 `--port`。

---

## 4. 发布上线前验收清单

正式向外分发领域 ZIP 前，请使用**独立解压的发行版 SDK**（不依赖 DevDesk 内核源码目录）按以下清单逐项验明并留存记录：

- [ ] **独立干净构建**：在无内核源码的独立目录中完成 `npm run lint`、`npm run typecheck`、`npm run build`、`devdesk-domain check` 与 `devdesk-domain build`，零警告零错误。
- [ ] **体量与摘要核对**：确认 ZIP ≤ 2 MiB、解压 ≤ 8 MiB、条目 ≤ 1024，记录产出 ZIP 的 SHA-256 摘要，并检查压缩包内不含 `web/` 源码、测试凭据或多余临时文件。
- [ ] **目标环境能力校验**：对目标版本的 `devdesk-host` 执行 `devdesk-domain verify <dir> --url <host>` 通过，确认目标机已预拉取 `node@$worker_image`。
- [ ] **安装、激活与冷启回归**：在干净数据目录的 Host + Web Core 上通过「领域管理」导入并激活 ZIP，核对首页自动打开、样式前缀生效、浏览器 Console 与 Network 无 4xx/5xx 错误。
- [ ] **核心业务主路径验证**：
  - 本地 `bootstrap.mjs` 覆盖处理器正常输出、业务拒绝（`domain_handler_rejected`）与门禁拦截；
  - 真实 Docker Worker + 独立测试项目走通建项目 → 创建对象 → 启动工作流 → 人工输入/确认 → 证据门禁校验 → 交付对象提交与关系回链 → 历史读取。
- [ ] **共享工作台与跨端核对**：核对「角色讨论」「流程与规范」「角色与代理」「基础组件」「历史记录」「设置」（含 `DomainStorageSection`）均可正常加载；若声明了 `projection: true`，用非浏览器客户端验通 `query.domain.active` 与 `query.domain.contribution`。
- [ ] **版本升级与回滚验证**：实测从上一版本升级到新版本（及兼容回切），确认已有项目、冻结历史与在途工作流状态均可正常读取与恢复。
- [ ] **安全与凭据审查**：确认包内不包含任何硬编码密钥、真实客户数据或跳过人工审批的后门，遵守 [安全与凭据](../design/security.md) 规范。

如需深入查阅内核实现或平台测试套件，参见 [Crates 代码导览](../crates/README.md) 与 [领域制品验收](../../tests/README.md#领域制品验收)。
