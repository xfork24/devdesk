# 权限与凭据

DevDesk 的安全模型围绕两个核心问题构建：**谁有权请求某项操作（应用层授权）**，以及**执行该操作的真实进程实际能接触哪些文件、命令、网络与凭据（运行时强制落地）**。任何模型输出、原生工具日志或外部服务返回值一律视为不可信输入，绝不直接赋予权限或签核业务终态。

## 客户与运营方的授权边界

以下六条边界描述当前保护机制。[组织隔离目标](organization-boundaries.md#存储与信息安全)还要求在每一次发现、受理、委托、事件重放、审批、下载及恢复前检查业务归属。项目授权、工作台操作员身份和服务执行身份都不能单独推导出另一企业的数据访问权。执行时还需核实实际挂载、凭据、模型和工具的允许去向。无法限制接触范围时拒绝该次操作。

## 六条信任边界

| 信任边界 | 强制校验与隔离措施 |
|---|---|
| **1. 客户端 → Host** | 会话 Cookie（`HttpOnly`、`SameSite=Strict`）、远程 `DEVDESK_ACCESS_TOKEN`、Host/Origin 校验、显式 `project_id` 与活动 `domain_epoch` |
| **2. Agent → 平台/领域工具** | 已发布工具清单、Capability 授权、会话与轮次绑定、冻结工具锁（轮次结算/取消即撤销）及操作前置条件 |
| **3. Harness 进程 → 工作区与命令** | Harness 权限后端与原生工具策略、受保护路径拦截、租约化工作树挂载 |
| **4. 容器 → 宿主机与网络** | Docker Sandbox 挂载、网络策略、资源配额、无 Docker daemon socket、Linux AppArmor 专用嵌套策略 |
| **5. Host → 系统凭据库** | 操作系统受控凭据接口（macOS 签名 Host 直连 Keychain；Linux `secret-tool` + Secret Service），严禁在配置中明文存储密钥 |
| **6. 自动流程 → 人工决定** | 强制 `Human` 决策来源校验，编排 Agent 与规则驱动无法伪造或代签人工确认门禁 |

## 静默审批：主管的受托决定

提交人可以在受理时选择静默。这是人在整个申请里给出的唯一授权，存在根流程记录的 `approval_grant`，没有有效期，只有操作员本人能给出或撤销（`workflow.approval.revoke`）。

- **范围**：本流程、它的子流程和由它委托出去的研发流程。受托流程不保存副本，每次都回到委托方项目读取，所以一次撤销在各处同时生效。撤销前已作出的决定保留，之后流程按交互方式继续。
- **谁能决定**：只有该根流程当前持有租约的主管，通过 `workflow.decision.accept`。工作岗位、平台驱动、委托片段和其他流程的主管都不能。
- **依据**：平台当场重算验收意见。它必须绑定当前执行、产物和版本，结论为接纳，没有阻断项，每条判据有依据，可递延事项都有后续步骤负责。主管读到意见之后意见有变化、有未读消息、出现新证据或授权被撤销，这次决定都不会写入。
- **职责分离**：产出岗、独立评审岗和主管必须是三个不同的 Agent。交互流程里“三份不同的真人签署”的规则不变。
- **记录**：确认记录的 `actor.kind` 为 `delegate`，带主管、会话、`on_behalf_of`、授权来源和意见全文，`operator` 为空。它不是人的签署，任何页面都不得显示为人签。
- **只能由人决定的步骤**：步骤带 `decision-authority:human` 标签（冒号后可写依据，如 `decision-authority:human:章程第四条`），或指定了审批岗位、会签人时，静默授权不覆盖。主管停下并写明原因，人仍可直接决定。
- **停因**：意见为“需要决定”或平台无法形成意见时，主管处理完其他事项后以该问题停下（`run_state` 为 `needs_attention`），不向人发待办。

## 双层权限模型与 8 个执行后端

权限通过 **Profile（规则集）**与 **Binding（将 Profile 绑定到特定 Harness 或 Sandbox）**声明。内置默认绑定是全权限 Profile（Harness 为 `builtin-permission-harness-full-access:2`，Sandbox 为 `builtin-permission-sandbox-full-access:2`，见 [`defaults.json`](../../kernel/core/defaults.json)），需要收窄时在项目或步骤上选择受限 Profile。工作、步骤及调度器可以缩小权限。选择不同的运行时后，系统也会分别核对 Harness 和 Sandbox 的上限，拒绝扩大目录、网络、工具或平台操作授权的覆盖。历史回放使用原先冻结的权限选择。

- **严格落地（Fail-Closed）**：`core` 在执行启动时冻结所选权限，`adapters` 将其编译为具体后端策略与启动参数。任何无法由当前后端实际落实的规则都会直接阻止启动，绝不采用“降级告警但继续运行”的假隔离。
- **权限变更隔离**：修改数据库中的 Profile 或 Binding 不会“就地改变”仍在运行的容器；新权限必须通过后继会话或受控切换流程落实到新进程。

内置权限资产位于 [`permissions/backends/`](../../permissions/backends/manifest.json)，当前注册 **8 个执行后端**：

| 层级 | 后端标识 | 目标运行时 |
|---|---|---|
| **Sandbox 层（2 个）** | `docker-default-v1`、`docker-nested-v1` | 标准 Docker 容器隔离与受限嵌套权限（Linux 下配合内置 AppArmor 策略） |
| **Harness 层（6 个）** | `codex-native-v1`、`dsh-native-v1`、`pi-extension-v1`、`opencode-plugin-v1`、`mcode-hooks-v1`、`zcode-hooks-v1` | 对应 6 种受管 Harness 的原生权限机制、私有扩展或钩子拦截 |

### 受保护路径与全权限容器信任范围

软件开发包的规划与评审步骤只读，独立测试编写和实现步骤才可写入授权工作区。内置的只读和全权限 Profile 都不关闭工具网络。需要工具禁网时另设 Harness Profile，目前 Codex 与 DSH 支持。模型访问使用 Host 固定的目的地址，依赖由 Host 准备，发布通过显式授权的宿主操作执行。不能执行工具禁网的后端在启动前拒绝本次配置。

- **受保护工作区路径**：Host 按实际 Harness 与项目启用的扩展组登记受保护路径（例如启用 `engineering.git/1` 时的 `.git` 目录），防止步骤 Agent 越权篡改版本库元数据。
- **全权限配置信任范围说明**：Docker 隔离并不等同于默认只读或默认禁网（模型推理通常需要外网访问）。在使用默认的全权限（full-access）配置时，**整个 Harness 容器构成同一信任边界**——容器内的工具进程可能读取到该次运行的模型凭据与会话状态目录。宿主系统凭据库、未挂载目录以及其他项目数据始终位于容器之外，应用层权限选择绝不会授予容器访问宿主 Keychain 或 Secret Service 的能力。

详细权限资产与后端编译规则见[权限与后端手册](../kernel/permissions-and-backends.md)与 [`permissions/README.md`](../../permissions/README.md)。

## 凭据管理与跨平台存储

API Key 与访问令牌保存在系统凭据库中，数据库配置只记录不透明凭据引用（模型凭据按数据集、Harness 与服务商隔离为 `credentials.{harness}.{provider}`）。更新密钥会产生全新引用；既有运行与技术重试严格绑定原引用，若原凭据不可读则显式失败，绝不静默切换为最新密钥。

| 平台 / 认证类型 | 存储与访问机制 |
|---|---|
| **macOS** | 由证书签名的 **`devdesk-host` 直接访问 macOS Keychain**（无独立助手二进制）。Host 校验自身代码签名并限定服务名与账户范围；后台读写禁用交互弹窗，显式授权期间互斥暂停其他钥匙串调用。详见[Host 签名与钥匙串](../crates/devdesk-adapters/signing-and-keychain.md) |
| **Linux** | 通过 `secret-tool` 访问已解锁的 **Secret Service / D-Bus** 会话（如 `libsecret-tools` 与 GNOME Keyring），绝不降级为明文 API key 文件 |
| **Codex OAuth** | 使用数据集私有的受控认证文件，与系统凭据库中的 API key 隔离 |
| **开发态 `.env`（仅调试构建）** | 发行构建不含 `.env` 加载能力。仅开发态（如 `scripts/dev/dev.sh` 或调试构建通过 `DEVDESK_ENV_FILE`）读取权限为 `600` 的 `.env`：GitHub 识别 `GH_TOKEN`、`GITHUB_TOKEN`、`GITHUB_ACCESS_TOKEN`；模型密钥支持各 Harness 声明的键名及共用键 `MINIMAX_API_KEY`、`DEEPSEEK_API_KEY`、`GLM_API_KEY`（连字符可替代下划线） |

## 外部工具出站安全与 OAuth

- **OAuth 2.0 授权流**：外部接入支持公共客户端 **Authorization Code + PKCE S256** 授权（回调路径 `GET /oauth/integrations/callback`）、令牌刷新与撤销。账户或 scope 变化必须重新授权，绝不盲目重放可能已消费的授权码。
- **HTTP / MCP 出站控制**：外部工具在独立受管 Docker Worker 中执行，受项目绑定策略约束。Host 校验目标 URL、DNS 解析后的私网地址拦截与 HTTP 重定向限制（访问本机/内网服务必须显式放行）。认证头由绑定在受控边界注入，禁止模型通过调用参数覆盖认证头或扩大访问范围。发现某个外部工具目录不等于自动授权给所有项目使用。

## 远程监听与接入认证

Host 默认仅监听 loopback（`127.0.0.1`）。向非 loopback 地址暴露服务时实施强制安全门槛：

- **连接密钥（`DEVDESK_ACCESS_TOKEN`）**：远程监听前必须设置环境变量 `DEVDESK_ACCESS_TOKEN`，要求 **32–512 个非空白 ASCII 字符**（graphic ASCII）。客户端通过 `POST /session` 提交密钥换取 `HttpOnly`、`SameSite=Strict` 会话 Cookie，密钥绝不出现在 URL 或查询参数中。
- **公开地址（`--public-url`）**：经反向代理提供 HTTPS 时必须配置 `--public-url`（如 `https://desk.example`）并转发匹配的 `Host` / `Origin`；监听通配地址 `0.0.0.0` 或 `::` 时强制要求指定 `--public-url`。明文 HTTP 仅限可信内网或加密隧道。

实现细节：[凭据与权限适配器](../crates/devdesk-adapters/credentials-and-permissions.md) · [Host HTTP 与安全](../crates/devdesk-host/http-and-security.md)。
