# 软件开发领域插件（`software-development`）

`plugins/software-development`（当前版本 `0.6.43`，出厂目录版本 `software-development-11`）是 DevDesk 面向软件工程交付的内置领域插件。它基于内核 L0/L1 通用编排能力，并声明使用 L2 工程扩展组 `engineering.git/1`、`engineering.tests/1` 及工作台所需 RPC（含 `domain.entity.purge`），提供从需求分析、架构设计、任务拆解、独立 Red/Green 测试驱动开发、代码评审、项目回归到 GitHub Pull Request 合并与工作区同步的完整交付闭环。

---

## 插件清单与扩展声明

插件根清单位于 `plugins/software-development/domain.json`，核心边界如下：

- **标识与版本**：`id: "software-development"`、`version: "0.6.43"`
- **内核依赖（`requires`）**：
  - `extensions`: `["engineering.git/1", "engineering.tests/1"]` —— 插件不自带 `git.*`、`tests.*`、`workspace.*` 工具定义（这些定义位于 `kernel/engineering/`），而是通过扩展声明复用并在 Capability 与工作流中引用。
  - `rpc`: `["domain.entity.purge"]` —— 授权领域工作台在没有在途阻塞时永久清理 Feature 及其关联工作区记录。
- **扩展钩子与资源（`extensions`）**：
  - `engineering.git/1.handlers`：`worktree_branch` → `software-development.branch.plan`；`pull_request_creation` → `software-development.pull-request.create`。
  - `engineering.tests/1.handlers`：`test_discovery` → `software-development.tests.discover`。
  - `engineering.tests/1.resources`：
    - `authoring_guidance.independent_red`: `runtime/test-design-self-check.md`
    - `reporters`: `node_test` → `runtime/node-reporter.mjs`，`python_unittest` / `command` → `runtime/project-tests.py`
- **运行时入口**：`runtime.entry = "runtime/worker.mjs"`，`runtime.project_connection = "software-development.project.connect"`，共注册 6 个处理器（均配独立输入/输出 JSON Schema）。
- **Web 呈现目标**：`renderer: "web.react"`、`sdk: 1`、`kit: "0.6"`、`style_prefix: "sd-"`，样式 `ui/web/workbench.css`，打包排除 `web/` 源码目录与 `build.py`。

---

## 领域对象模型

对象类型定义于 `plugins/software-development/entity-types/engineering.json`（打包后位于 `configurations/entity-types/engineering.json`），共 4 种：

| 对象类型 | 关系（Relations） | 关键字段 | 绑定工作流 |
| --- | --- | --- | --- |
| `software-development.repository:1` | 无 | `path`（仓库路径）、`revision`（40/64 位十六进制 SHA） | `repository-preflight:1`（输入 `repository`，输出 `test_configuration`） |
| `software-development.test-configuration:1` | 无 | `revision`、`source`（`repository`/`unconfigured`）、`files`、`notes`、`configuration`（`language`、`independent_runner`、`regression` 配方及 `preparation`） | 无（作为预检产物持久化） |
| `software-development.feature:1` | `predecessor` → `feature:1`（`0..1`） | `title`（必填）、`initial_requirement`、`summary`、`target_branch`、`repository_ref` | `workflow-feature-development:17`（输入 `feature`） |
| `software-development.task:1` | `feature` → `feature:1`（`1..1`） | `key`、`title`、`instructions`、`dependencies`、`scope`、`order`、`dependency_reasons`、`acceptance` | `workflow-task-development:14`（输入 `item`） |

### 永久删除 Feature（`domain.entity.purge`）

常规项目移除仅从工作台列表隐藏而保留历史数据。对于需要彻底清理的 Feature，前端分支队列通过 `domain.entity.purge`（需在 `domain.json` 的 `requires.rpc` 中显式声明并携带 `expected_revision`）请求内核执行原子清理；若目标 Feature 或其下属 Task 仍存在活跃工作流或未决外部核对操作，内核会以 `domain_entity_busy` 拒绝并返回阻塞上下文。

---

## 岗位与 Agent

出厂目录（`catalog/manifest.json`）共提供 **7 个通用岗位（Role）**、**15 个 Skill**、**17 个 Spec**、**24 个 Delivery Type**、**184 个 Capability** 与 **161 个 Agent**。

### 7 个核心岗位与出厂默认绑定

项目按「岗位（Role）→ Agent → Capability（固定 Harness + Model + Tools + Spec）」进行分层绑定。新项目默认启用 **Engineering Standard `v17`**（`software-development.standard-engineering-delivery:17`），默认绑定定义在 `catalog/defaults.json` 中（保存项目配置时会冻结所选 Agent 的精确修订）：

| 岗位（Role） | 核心职责 | 出厂默认绑定 Agent | 默认 Harness + 模型 |
| --- | --- | --- | --- |
| `role-analyst:2`（Requirements Analyst） | 需求澄清与 PRD 起草 | `agent-analyst-zcode-glm-5-3-flash:4` | ZCode · GLM 5.3 Flash |
| `role-architect:2`（Software Architect） | 架构/接口设计、任务 DAG 规划、冲突影响评估 | `agent-glm-architect:13` | DSH · GLM 5.3 |
| `role-developer:2`（Software Developer） | 按 Red 基线实现代码、维护正式回归测试 | `agent-developer-pi-glm-5-3-flash:3` | Pi · GLM 5.3 Flash |
| `role-tester:2`（Test Engineer） | 编写独立行为测试、自检有效 Red | `agent-tester-mcode-minimax-m3:3` | MCode · MiniMax M3 |
| `role-reviewer:2`（Independent Reviewer） | 需求/设计/计划/Task/Feature 独立只读评审 | `agent-reviewer-opencode-minimax-m3-1-flash:4` | OpenCode · MiniMax M3.1 Flash |
| `role-team-manager:2`（Team Manager） | 根工作流与子工作流调度者（`orchestrator_role_ref`） | `agent-gpt-6-2-sol-team-manager:11` | Codex · GPT-6.2 Sol High |
| `role-product-project-manager:1`（Project Manager） | 合并前产品验收与发布意见（`ready` / `needs_attention` / `hold`） | `agent-product-project-manager:3` | Pi · GLM 5.3 Flash |

### 23 × 7 Harness/模型矩阵与 Capability 结构

每个岗位都内置 **23 种** Harness 与模型组合，因此 7 个岗位对应 `7 × 23 = 161` 个岗位 Agent；另外还有 23 个通用工程 Capability（`capability-general-*`），合计 **184 个 Capability**：

- **Codex**（1 种）：`GPT-6.2 Sol High`
- **ZCode**（2 种）：`GLM 5.3`、`GLM 5.3 Flash`
- **MCode**（2 种）：`MiniMax M3`、`MiniMax M3.1 Flash`
- **DSH**（6 种）：`GLM 5.3`、`GLM 5.3 Flash`、`MiniMax M3`、`MiniMax M3.1 Flash`、`DeepSeek Pro`、`DeepSeek Flash`
- **OpenCode**（6 种）：上述同 6 款模型
- **Pi**（6 种）：上述同 6 款模型

各岗位的 Capability 按实际交付引用对应 Spec（例如 Software Architect 同时引用 `spec-design-document` 与 `spec-task-plan`；通用工程 Capability 引用 `spec-platform-evidence` 以核对平台 Git/测试/审核回执；Project Manager 复用对应 Harness 原生工具及 `Engineering Context`、`Deliverable Validation` 与 `Product Acceptance Opinion` 规范）。

### 权限分级与角色讨论/经验

- **最小权限隔离**：分析、设计、规划、各类评审与产品验收步骤均强制只读权限（`builtin-permission-harness-read-only:2` + `builtin-permission-sandbox-read-only:1`）；仅在独立测试编写（`tests`）与代码实现（`implementation`）步骤授予工作区写权限（`builtin-permission-harness-full-access:2` + `builtin-permission-sandbox-full-access:2`），并且所有 Agent 严禁绕过平台自行执行 Git 或代签人工确认。
- **角色讨论与经验沉淀**：工作台中的角色讨论（`RoleConversation`）按 Role 筛选并绑定对应 Agent（兼容旧 `builtin-role-*` 别名映射），并通过内核的 `query.role_experience` 检索和引用历史沉淀的岗位经验快照。

---

## 三条核心工作流

Engineering Standard `v17` 将 `workflow-feature-development:17` 与 `workflow-task-development:14` 注册为根工作流（默认启动 Feature `v17`），另有一条挂接在仓库对象上的 `repository-preflight:1`。

### 1. Feature Development `v17`（5 阶段 / 20 步骤）

调度者为 `role-team-manager:2`，默认并行上限 `max_concurrency: 4`：

| 阶段 | 步骤（Key） | 执行方式 / 角色 | 关键门禁与产物 |
| --- | --- | --- | --- |
| **1. 需求 (`requirements`)** | `requirements` | Agent (`analyst`) | 产出 `delivery-prd:7`（信息缺失时可 `needs_input`） |
| | `requirements_review` | Agent (`reviewer`) | `approve == true` + `independent(requirements, requirements_review)` + **人工确认 (`human`)** |
| **2. 设计 (`design`)** | `source_workspace` | Tool (`workspace-current:2`) | 采集源分支只读基线 `workspace-snapshot:3` |
| | `design` | Agent (`architect`) | 结合 PRD、基线与 `test_configuration` 产出 `design-document:4` |
| | `design_review` | Agent (`reviewer`) | 核查测试环境可行性、`approve == true` + `independent(design, design_review)` + **人工确认** |
| **3. 任务规划 (`planning`)** | `planning` | Agent (`architect`) | 产出无环任务 DAG `task-plan:4` |
| | `plan_review` | Agent (`reviewer`) | `approve == true` + `independent(planning, plan_review)` + **人工确认** |
| | `tasks` | Tool (`builtin-tool-entities-create:1`) | 将已批准任务注册为正式 `software-development.task:1` 实体（绑定 `feature: [$owner]`） |
| **4. 实施 (`implementation`)** | `implementation` | 子工作流 (`workflow-task-development:14`) | 按任务 DAG 并行 `foreach` 调度（`max_concurrency: 4`），产出 `task-merge-receipts:2` |
| **5. Feature 交付 (`delivery`)** | `workspace_current` | Tool (`workspace-current:2`) | 读取汇合全部 Task 后的 Feature 工作区 |
| | `workspace` | Tool (`checkpoint:2`) | 封存代码检查点 `code-checkpoint:2` 与相对于基线的 `diff`/`scope_diff` |
| | `review` | Agent (`reviewer`) | Feature 级整体只读代码评审，`approve == true` + `independent(design, review)` |
| | `regression` | Tool (`project-tests:3`) | Feature 源分支项目回归测试 |
| | `source_publish` | Tool (`source-publish:2`) | 提交并推送 Feature 源分支 |
| | `target` | Tool (`target:2`) | 解析目标主干（如 `main`）最新基线 |
| | `publication` | Tool (`delivery-open:3`) | 剔除 `validation_paths: ["tests/.devdesk", "evidence/.devdesk"]` 生成纯代码交付投影并开 PR |
| | `merge_regression` | Tool (`project-tests:3`) | 对 PR 合并候选版本运行项目回归测试 |
| | `product_acceptance` | Agent (`product-project-manager`) | 对照 PRD、评审与双份回归回执提交产品验收意见（`ready`/`needs_attention`/`hold`） |
| | `approval` | Tool (`materials-capture:2`) | 汇总 PR、评审、源/候选回归与产品验收意见为审批包，**必须人工确认 (`human`)** |
| | `merge` | Tool (`delivery-merge:2`) | 合并 PR 至主干并同步本地工作区，工作流完成条件要求 `synchronized == true` 且 `pull_request.merged == true` |

### 2. Task Development `v14`（5 阶段 / 14 步骤）

每个 Task 实体在独立 worktree 中运行 14 步（4 + 3 + 2 + 3 + 2）：

1. **独立测试 (`tests`)**：`workspace`（拉取 Task 基线）→ `tests`（Tester 编写独立用例到 `tests/.devdesk/<Task UUID>/`）→ `tests_snapshot`（`checkpoint:2` 封存测试与接口声明）→ `red`（`tests-run:3`，要求 `status == "succeeded"` 且 `expected_failure == true`）。
2. **实施 (`implementation`)**：`implementation`（Developer 基于 Red 报告实现代码，临时验收证据仅可写 `evidence/.devdesk/<Task UUID>/`）→ `implementation_snapshot`（`checkpoint:2`，强制 `protected_paths: ["tests/.devdesk"]` 禁止篡改独立测试）→ `green`（`tests-run:3`，使用同一份封存 `recipe` 验证 `status == "succeeded"` 且 `expected_failure == false`）。
3. **验收 (`acceptance`)**：`review`（Reviewer 独立评审 diff 与 Red/Green 回执，`independent(implementation, review)`）→ `regression`（`project-tests:3` 源分支项目回归）。
4. **提交 (`submission`)**：`source_publish`（提交并推送 Task 分支）→ `target`（解析所属 Feature 分支基线）→ `publication`（`delivery-open:3` 创建试合并候选与 Task PR）。
5. **合入 (`integration`)**：`merge_regression`（对合并候选运行项目回归）→ `merge`（`delivery-merge:2` 合入 Feature 分支并同步）。

Task 完成条件（`completion`）由内核强制校验 5 条规则：
- `before("red", "implementation")`：有效 Red 必须严格先于代码实现发生；
- `independent("tests", "implementation")`：独立测试作者与实现者不可同一角色/上下文混同；
- `independent("implementation", "review")`：实现者与代码评审者必须独立；
- `merge.synchronized == true` 且 `merge.pull_request.merged == true`。

### 3. Repository Preflight `v1`（1 阶段 / 1 步骤）

绑定在 `software-development.repository:1` 上，执行单步 `discover`（调用领域工具 `software-development.detect-test-entry:1` → Worker 处理器 `software-development.tests.discover`），在指定提交 SHA 的只读 Git 快照上生成并持久化 `software-development.test-configuration:1`。

---

## 独立测试与项目回归

软件开发插件通过「**封存独立 Red/Green 测试**」与「**项目回归测试**」两套互补机制保证质量，由 `engineering.tests/1` 扩展执行并由插件随包发布的自检指南与可信报告器提供支撑。

### 独立测试设计自检与封存 Red/Green

1. **自检指南（`runtime/test-design-self-check.md`）**：
   - 通过 `extensions["engineering.tests/1"].resources.authoring_guidance.independent_red` 注入给 `tests` 步骤。
   - 要求用例全部置于 `tests/.devdesk/<Task UUID>/` 下，仅针对本 Task 新增或变更的可观察行为编写；缺失的新模块接口通过 `interfaces` 字段声明供平台在 `tests_snapshot` 预置。
   - 强调「先验证测试设施，再验证业务行为」：隔离本地被测服务请求与外部替身（如拦截 `fetch` 时必须放行本地地址并在 `finally` 中恢复）。
   - 要求逐条核对完整输出与退出码，**禁止用 `tail`/`grep` 或仅看失败计数替代检查**；语法错误、导入报错、环境/超时异常均不算有效 Red。
2. **封存执行（`engineering-tool-tests-run:3`）**：
   - 平台先用 `checkpoint:2` 封存测试文件与 `recipe`，在撤销写权限（`writer_revoked: true`）的隔离容器内分别执行 `red`（`expect_assertion_failure: true`）与 `green`（`expect_assertion_failure: false`）。
   - 实现阶段由 `implementation_snapshot` 的 `protected_paths: ["tests/.devdesk"]` 保护独立测试目录不被篡改，确保 Green 跑的与 Red 是同一套封存用例。
   - 最终向主干开 Feature PR 时，`publication` 步传入 `validation_paths: ["tests/.devdesk", "evidence/.devdesk"]`，自动剔除流程临时验证目录，保持主干代码 PR 洁净，而原 Feature/Task 分支继续保留完整材料。
3. **随包可信报告器（Reporters）**：
   - **`runtime/node-reporter.mjs`**（用于 `node_test`）：实现 `devdesk_test_report: 1` JSONL 协议，安全序列化不可枚举的 `Error` 属性且不触发 getter；根据错误链（最多 8 层 `cause`）将失败精确归类为 `assertion`（含 `ERR_ASSERTION` / `AssertionError`）、`aggregate`（`subtestsFailed`）或 `environment`，所有子进程标准输出仅作为 `diagnostic` 数据，无法伪造分类。
   - **`runtime/project-tests.py`**（用于 `python_unittest` 与 `command`）：校验 `cwd` 与测试文件路径不得逃逸 `/work` 冻结根目录；依次执行 `preparation` 前置命令；对于 `python_unittest`，将 `failures` 标为 `assertion`、将 `errors` 标为 `environment`，且任何 `skipped` / `expectedFailures` / `unexpectedSuccesses` 都会触发 `environment` 失败（防止通过跳过用例伪装通过）。

### 项目回归与测试入口发现

项目回归由 `engineering-tool-project-tests:3` 在「源分支（`regression`）」与「合入候选（`merge_regression`）」两个阶段分别执行，测试配方来源于仓库预检生成的 `test_configuration`：

- **显式配置优先（`.devdesk/tests.json`）**：若仓库根目录存在 `.devdesk/tests.json`，`software-development.tests.discover` 直接解析并作为 `source: "repository"` 生效；若包含 `regression.image` 会校验 `sha256:<64位hex>` 格式并在返回前剥离（实际执行镜像由冻结的 Sandbox 决定）；格式非法则分别以 `tests_json_invalid` / `tests_image_invalid` 拒绝。
- **自动探测降级顺序**（不执行仓库任何脚本，完全在内核提供的 `engineering.git.snapshot` 上纯函数判断）：
  1. `package.json`（存在非空且非 `"no test specified"` 的 `scripts.test`）→ `npm test`
  2. `Cargo.toml`（命中 `rust_tests` 搜索或含 `[[test]]` 或 `tests/*.rs`）→ `cargo test --workspace`
  3. `go.mod`（存在 `*_test.go`）→ `go test ./...`
  4. Python 仓库（`pytest.ini` / `pyproject.toml` 含 `[tool.pytest.ini_options]` / `setup.cfg` 含 `[tool:pytest]` → `python3 -m pytest`；否则扫描根目录及 `tests/` 下最多 100 个 `test*.py` → `python_unittest`）
  5. 若均未命中，返回 `source: "unconfigured"`、`regression: null`（默认 `independent_runner: "node_test"`）；此时若确无项目回归配方，平台会出具带 `skipped: true` 与 `reason: "no_regression_configured"` 的回执，证据验证器仅在此配置下放行跳过。

---

## 交付证据链与受保护分支合并

Feature `v17` 与 Task `v14` 均在工作流中声明 `operation_evidence["git.delivery"]`，将关键 Git/交付操作的放行权交由领域验证器 **`software-development.delivery.authorize`**（纯函数，读取内核封存的 `context` 与 `facts`）：

| 受控操作 | Feature `v17` 必需证据 | Task `v14` 必需证据 | 验证器校验要点 |
| --- | --- | --- | --- |
| `workspace.target` | `review` | `review` | 独立评审结果存在且 `facts.review.workspace_revision === source_revision` |
| `git.source.publish` | `review`、`source_regression` | `review`、`source_regression` | 源版本具有真实、已停止（`writer_revoked: true`）且 `candidate === source_revision` 的 `tests.project` 通过回执 |
| `git.delivery.open` | `review`、`source_publication`、`source_regression`、`children` | `review`、`source_publication`、`source_regression` | 源分支与提交精确匹配 `git.source.publish` 回执；主干交付（`destination: "mainline"`）还要求所有子 Task 汇合回执 `children` |
| `git.delivery.merge` | 上述全部 + `candidate_regression` + `approval` | 上述全部 + `candidate_regression` + `green` | 候选版本具备 `tests.project` 回归通过回执；主干合入必须有针对确切候选的真实人工确认（`facts.approval.human_confirmation`）；Task 自动合入则要求同一源版本的独立 `green`（`tests.run`）回执 |
| `$completion` | `delivery_receipt` | `delivery_receipt` | 内核已见证真实的 `git.delivery.merge` 合并同步回执 |

当目标仓库主干开启 GitHub 分支保护规则（如要求线性历史或 PR Rebase Merge）时，平台通过 `engineering-tool-delivery-open:3` 与 `engineering-tool-delivery-merge:2` 驱动真实的 PR 创建、候选试合并与远端合并，并在合并后同步本地工作区，确保既有仓库保护规则与 DevDesk 证据链同时生效。

---

## 返工与验证范围

### 评审拒绝与返工策略（`rework_policies` & `review_policies`）

两条核心工作流均为每个评审门禁配置了受控返工策略，统一上限 **`max_reworks: 5`**，并允许在确需人工裁决时启用 `allow_human_approval: true`：

- **Feature `v17`**：
  - `feature_requirements`（入口 `requirements`）、`feature_design`（入口 `design`）、`feature_planning`（入口 `planning`）：允许回退至 `producer_step` 或 `after_confirmed_checkpoint`；
  - `feature_delivery`（入口 `workspace`）：额外允许定位到 `child_workflow`（将缺陷下发至具体 Task 子工作流返工）。
- **Task `v14`**：
  - `task_implementation`（入口 `implementation`）：允许回退至 `producer_step`、`after_confirmed_checkpoint` 或 `child_workflow`。
- **增量修订约束**：返工轮次的 Agent 必须先通过 `workflow.outputs.read` 完整读取上一轮被拒输出与评审报告，在保留已通过部分的基础上做增量修复，严禁重写丢弃已有共识。

### `delivery_conflict`：架构师诊断与隔离 Git Rebase

当 `publication`（试合并候选）或 `merge`（最终合入）阶段遭遇 Git 证实的源分支与目标分支代码冲突时，Host 会持久化 `delivery_conflict` 冲突回执：

1. **禁止盲目重试**：控制循环严格禁止对未修改的冲突直接重试，也不允许绕过冲突回执强行覆盖。
2. **原冻结架构师只读诊断**：Team Manager 对失败的 PR 步骤调用 `workflow.step.rework`（不带 `rework` 对象），触发原冻结的 **Software Architect** 开启独立会话进行只读影响评估（`delivery_conflict_assessment`）。评估上下文自动挂载冲突证据（`delivery_conflict_evidence`：源/目标分支与冻结 SHA、共同祖先、冲突文件路径与双方 diff，以及 PRD、设计、测试设计与已有测试回执的只读入口）。
3. **按诊断方案受控返工**：评估完成后，`workflow.inspect` 返回 `architect_assessment.verdict.plan`（策略、负责岗位、入口步骤与必跑测试范围）及授权的返工操作。执行返工并在隔离 worktree 中完成 Git rebase / 冲突消解后，仍须重新走完对应的代码评审、源/候选回归测试与批准门禁，绝不复用冲突前的旧审批或旧测试回执。

### 目标分支推进（`delivery_target_refresh`）

若在开 PR 后、合并前目标分支（如 `main` 或父 Feature 分支）发生无冲突的新提交推进：

1. Host 识别为 `delivery_target_refresh`（而非代码冲突）；
2. Team Manager 通过 `workflow.step.retry` 重新读取目标分支最新基线（`target`），**复用已归属当前工作流的同一个 Pull Request** 更新试合并候选版本；
3. 对新的合并候选重新执行完整的 `merge_regression` 项目回归测试，并在 Feature 主干合入场景下重新获取针对新候选 SHA 的人工 `approval` 确认，绝不沿用旧候选的测试回执或旧人工批准。

---

## Worker 运行时处理器一览

`plugins/software-development/runtime/worker.mjs` 是零外部依赖的纯函数 ES 模块（不做任何文件系统或网络 I/O，拒绝时抛出带 `code` 属性的 `Error`），共导出 6 个处理器：

| 处理器名称 | 声明的核心快照（`core`） | 职责与拒绝码 |
| --- | --- | --- |
| `software-development.tests.discover` | `engineering.git.snapshot` | 读取 `.devdesk/tests.json` 与主流语言清单（含 `*.rs` 测试标记搜索），返回测试配置；拒绝码 `tests_json_invalid`、`tests_image_invalid` |
| `software-development.branch.plan` | 无 | 将 `kind`（`primary`/`feature` → `features`，`child`/`task` → `tasks`，`candidate` → `candidates`）与 `owner` 映射为 `devdesk/<dir>/<owner>`；拒绝码 `worktree_kind_unknown` |
| `software-development.project.connect` | 无 | 规范化 GitHub 仓库地址（支持 `https://github.com/owner/repo[.git]` 或 `owner/repo`）与默认主干分支（默认 `main`）；拒绝码 `repository_invalid`、`branch_invalid` |
| `software-development.pull-request.create` | 无 | 生成绑定 `marker`、源 SHA、交付 SHA、已验证目标 SHA 的 PR 标题与正文；区分 Feature 纯代码投影（标注剔除的 `validation_paths`）与 Task 源分支直提 |
| `software-development.delivery.authorize` | 无 | `operation_evidence["git.delivery"]` 验签函数，校验评审、源/候选回归、源分支发布、子 Task 汇合、独立 Green 与人工审批 |
| `software-development.branches.list` | `domain.entities`（最多 200 条） | 查询指定 `feature_id` 的分支及所属 Task 分支列表（分页大小 50，返回 `next_task_offset`）；拒绝码 `not_found` |

---

## Web UI 架构与核心组件

`plugins/software-development/ui/contributions.json` 声明 3 个项目级（`context: "project"`）页面贡献，均由 `web/entry.tsx` 导出并共享 `AppRoot`（复用 `@devdesk/web-sdk` 与 `@devdesk/web-kit`，领域样式前缀 `sd-`）：

| Contribution ID | 标题 | 默认投影查询 | 导出组件 | 是否首页 |
| --- | --- | --- | --- | --- |
| `software-development.branches` | 分支队列 | `query.domain.entities` | `BranchQueue`（`initialTab="overview"`） | 是（`home: true`） |
| `software-development.delivery` | Pull Requests 与 Diff | `query.workflow_materials` | `DeliveryWorkbench`（`initialTab="execution"`） | 否 |
| `software-development.engineering-settings` | 工程设置 | `query.repository` | `EngineeringSettings`（`initialTab="settings"`） | 否 |

`plugins/software-development/web/src/` 下的主要领域组件：

- **队列与范围**：`FeatureBranchQueue.tsx`（Feature 队列、前置依赖、永久删除）、`WorkflowScope.tsx`
- **仓库与连接**：`GitHubConnection.tsx`、`RepositorySettings.tsx`、`ProjectSettings.tsx`、`ProjectIntegrationBindings.tsx`、`WorkStandard.tsx`
- **执行监控与阅读**：`WorkflowExecutionDirectory.tsx`、`WorkflowExecutionRecords.tsx`、`WorkflowMaterials.tsx`、`WorkflowReadingPane.tsx`、`WorkflowContexts.tsx`、`useRetainedReading.ts`
- **团队主管与人工审批**：`WorkflowTeamManager.tsx`、`WorkflowController.tsx`、`WorkflowControllerRecords.tsx`、`ManagerInteraction.tsx`、`ManagerDecisionHistory.tsx`、`ManagerDisclosure.tsx`、`RuntimeApproval.tsx`

---

## 构建、校验与测试命令

```bash
# 1. 前端代码规范与类型检查
npm --prefix plugins/software-development/web run lint
npm --prefix plugins/software-development/web run typecheck

# 2. 构建开发/测试用 ZIP（写入 target/web/software-development.zip）
python3 plugins/software-development/build.py target/web/software-development.zip

# 3. 正式发布打包（写入 dist/software-development-0.6.43.zip 及 .sha256）
./scripts/release/package.sh software-development

# 4. 运行交付证据与领域包入口测试
node --test tests/entrypoints/domain_delivery_evidence.mjs
node --test tests/entrypoints/domain_packages.mjs

# 5. 运行软件开发工作台浏览器 E2E 回归（需先构建 devdesk-host、web/dist/core 与 ZIP）
DEVDESK_E2E_PORT=4329 npm --prefix web run test:e2e -- tests/browser/software-development/
```

相关文档：[工程扩展目录](../kernel/engineering-catalog.md) · [领域平台架构](../design/domain-platform.md) · [工作流引擎设计](../design/workflow.md) · [Web Kit 组件参考](../web/kit.md)
