# 权限与凭据

DevDesk 分两层控制权限：应用层决定谁有权请求某项操作，运行时限制执行进程能接触的文件、命令、网络与凭据。模型输出、原生工具日志和外部服务返回值都是不可信输入，不能授予权限，也不能签核业务终态。

本页大部分内容说明开发 Host。生产运行时没有工作台会话、系统凭据库和 Harness 容器，它的授权方式见[集群运行时的信任边界](#集群运行时的信任边界)。

## 客户与运营方的授权边界

以下六条边界描述当前保护机制。[组织隔离目标](organization-boundaries.md#存储与信息安全)还要求在每一次发现、受理、委托、事件重放、审批、下载及恢复前检查业务归属。项目授权、工作台操作员身份和服务执行身份都不能单独推导出另一企业的数据访问权。执行时还需核实实际挂载、凭据、模型和工具的允许去向。无法限制接触范围时拒绝该次操作。

## 六条信任边界

下表适用于开发 Host。

| 信任边界 | 强制校验与隔离措施 |
|---|---|
| 1. 客户端 → Host | 会话 Cookie（`HttpOnly`、`SameSite=Strict`）、远程 `DEVDESK_ACCESS_TOKEN`、Host/Origin 校验、显式 `project_id` 与活动 `domain_epoch` |
| 2. Agent → 平台/领域工具 | 已发布工具清单、Capability 授权、会话与轮次绑定、冻结工具锁（轮次结算/取消即撤销）及操作前置条件 |
| 3. Harness 进程 → 工作区与命令 | Harness 权限后端与原生工具策略、受保护路径拦截、租约化工作树挂载 |
| 4. 容器 → 宿主机与网络 | Docker Sandbox 挂载、网络策略、资源配额、无 Docker daemon socket、Linux AppArmor 专用嵌套策略 |
| 5. Host → 系统凭据库 | 操作系统受控凭据接口（macOS 签名 Host 直连 Keychain；Linux `secret-tool` + Secret Service），配置中不保存明文密钥 |
| 6. 自动流程 → 人工决定 | 校验 `Human` 决定的来源，编排 Agent 与规则驱动不能代签人工确认 |

## 静默审批：主管的受托决定

仅限隔离演练。专用演练 Host 启动前显式设置 `DEVDESK_APPROVAL_REHEARSAL=1`，本机操作员才可以在受理时选择静默。常规 Host 拒绝新静默申请，也不启用历史静默授权。正式需求、验收、上线和首单签收由独立授权人完成。研发授权与合入仍须有明确的授权范围。演练的静默授权保存在根流程记录的 `approval_grant` 中，没有有效期，只有操作员本人能给出或撤销（`workflow.approval.revoke`）。

- 范围：本流程、它的子流程和由它委托出去的研发流程。受托流程不保存副本，每次都回到委托方项目读取，所以一次撤销在各处同时生效。撤销前已作出的决定保留，之后流程按交互方式继续。
- 谁能决定：只有该根流程当前持有租约的主管，通过 `workflow.decision.accept`。工作岗位、平台驱动、委托片段和其他流程的主管都不能。
- 依据：平台当场重算验收意见。它必须绑定当前执行、产物和版本，结论为接纳，没有阻断项，每条判据有依据，可递延事项都有后续步骤负责。主管读到意见之后意见有变化、有未读消息、出现新证据或授权被撤销，这次决定都不会写入。
- 职责分离：产出岗、独立评审岗和主管必须是三个不同的 Agent。正式流程每个关卡都要核实授权人身份。申请人不得自签，独立复核人不得兼任该申请的签署人。不同关卡能否由同一位授权人签署取决于各关卡的人员策略。
- 记录：确认记录的 `actor.kind` 为 `delegate`，带主管、会话、`on_behalf_of`、授权来源和意见全文，`operator` 为空。它不是人的签署，任何页面都不得显示为人签。
- 只能由人决定的步骤：步骤带 `decision-authority:human` 标签（冒号后可写依据，如 `decision-authority:human:章程第四条`），或指定了审批岗位、会签人时，静默授权不覆盖。主管停下并写明原因，人仍可直接决定。
- 停因：意见为“需要决定”或平台无法形成意见时，主管处理完其他事项后以该问题停下（`run_state` 为 `needs_attention`），不向人发待办。

## 集群运行时的信任边界

`--role control|runtime|adapter|agent` 的授权全部来自部署方的私有配置和数据库中的授权记录。

| 边界 | 校验方式 |
|---|---|
| 配置文件 | Unix 下必须是普通文件，权限不对组和其他用户开放，否则以 `private_config_required` 拒绝启动 |
| 客户端 → Control | 默认只监听 `127.0.0.1`，可用 `listen` 指定其他地址。TLS 与限流由外层网关提供。请求携带 `Authorization: Bearer`，令牌映射到主体与角色，长度至少 32 字符。映射先来自配置的 `tokens`，在线增减过令牌后由数据库保存，只存令牌的 SHA-256 |
| 角色 | 每个方法检查角色。提交人不能审批自己的请求，`evidence_reader` 只能读取证据，不能调用 RPC |
| 业务会签 | `approver` 只读待签问题、服务明确交给审批人的内容和必要状态。快照和决定回执将 `input` 置空、`files` 置为数组 `[]`。事件省略原始输入、文件和内部执行明细。会签授权不能下载原件，服务作者须核对 `interaction.data` 不含未获准的材料 |
| 撤权 | 管理员用 `service.access.revoke` 把主体在该角色下的授权代次加一。每条命令都在数据库事务内核对代次与到期时间，旧令牌在全部副本上同时失效。审批人被撤权后，尚未执行的出站操作以 `approval_revoked` 拒绝 |
| 在线变更 | 管理员用 `service.policy.update` 修改令牌、发布公钥、审批人和数值，每次变更有修订和审计。任何人都不能独自给出新的权限：新主体、新角色、新审批人和新公钥由另一名管理员确认，只有一名管理员时由表所有者离线接受。撤销过的令牌和公钥不能恢复 |
| 配置一致 | 每个进程持续核对自己的配置文件与现行规则，矛盾时停止写入和领取，只报告字段名，不报告值 |
| 租户 | 每个数据库账户只能读写声明给它的作用域，Control、Runtime 与 Adapter 的权限不同，见[数据库账户与租户隔离](../runtime/storage-and-recovery.md#数据库账户与租户隔离)。使用单一账户的部署没有这层隔离，`service.health` 会指出 |
| 写入权 | 每次事务核对作用域的写入世代与启停开关，不符时返回 `authority_closed` |
| 领域包 | 按部署方登记的公钥验签，或按配置中的授权摘要核对。撤销清单在受理和执行时重新读取，只能收紧授权 |
| 业务事务出站 | 只有 `--role adapter` 使用目标凭据 `adapter_keys`，它的配置不能包含 `tokens`。目标须有已登记公钥验证的签名证书且未过期，地址须为 HTTPS，请求不重试、不跟随重定向，回执须由目标签名 |
| Agent 执行端 | `agent` 令牌只能领取自己岗位的轮次。每轮发放一次性短期授权，数据库只存它的哈希，执行端拿不到业务凭据 |

以下几项由部署方负责：

- 数据库连接支持 TLS，启用后始终校验证书与主机名。新部署不能以明文连接其他机器上的数据库，除非在地址中明确写出，见[连接数据库](../runtime/deployment.md#连接数据库)。
- `adapter_keys` 只写进 Adapter 的配置。Control 和 Runtime 不使用该字段，也不会因为配置里有它而拒绝启动。
- Runtime 持有外部识别服务的凭据，变量名须以 `DEVDESK_OCR_KEY_` 开头。Control 持有 Webhook 签名密钥。
- 多个 Control 副本用 `control_policy` 固定配置摘要，更换摘要要走[换代交接](../runtime/storage-and-recovery.md#五阶段交接)。未设置时，系统不检查副本之间的令牌和目标配置是否一致。

字段与角色清单见[部署](../runtime/deployment.md)，包信任方式见[发布与升级](../runtime/releases.md)，审批与出站过程见[业务事务](../runtime/transactions.md)，令牌轮换见[日常运维](../runtime/operations.md)。

## 双层权限模型与 8 个执行后端

权限由 Profile（规则集）和 Binding（把 Profile 绑定到特定 Harness 或 Sandbox）声明。内置默认绑定是全权限 Profile（Harness 为 `builtin-permission-harness-full-access:2`，Sandbox 为 `builtin-permission-sandbox-full-access:2`，见 [`defaults.json`](../../kernel/core/defaults.json)），需要收窄时在项目或步骤上选择受限 Profile。工作、步骤及调度器可以缩小权限。选择不同的运行时后，系统也会分别核对 Harness 和 Sandbox 的上限，拒绝扩大目录、网络、工具或平台操作授权的覆盖。历史回放使用原先冻结的权限选择。

- `core` 在执行启动时冻结所选权限，`adapters` 将其编译为具体后端策略与启动参数。当前后端不能落实的规则会阻止启动。
- 修改 Profile 或 Binding 不影响仍在运行的容器。新权限通过后继会话或受控切换流程用于新进程。

内置权限资产位于 [`permissions/backends/`](../../permissions/backends/manifest.json)，当前注册 9 个执行后端：

| 层级 | 后端标识 | 目标运行时 |
|---|---|---|
| Sandbox 层（2 个） | `docker-default-v1`、`docker-nested-v2` | 标准 Docker 容器隔离与受限嵌套权限（Linux 下配合内置 AppArmor 策略） |
| Harness 层（7 个） | `codex-native-v1`、`dsh-native-v1`、`pi-extension-v1`、`opencode-plugin-v1`、`mcode-hooks-v1`、`zcode-hooks-v1`、`claude-code-hooks-v1` | 对应 7 种受管 Harness 的原生权限机制、私有扩展或钩子拦截 |

### 受保护路径与全权限容器信任范围

软件开发包的规划与评审步骤只读，独立测试编写和实现步骤才可写入授权工作区。内置的只读和全权限 Profile 都不关闭工具网络。需要工具禁网时另设 Harness Profile，目前 Codex 与 DSH 支持。模型访问使用 Host 固定的目的地址，依赖由 Host 准备，发布通过显式授权的宿主操作执行。不能执行工具禁网的后端在启动前拒绝本次配置。

- 受保护工作区路径：Host 按实际 Harness 与项目启用的扩展组登记受保护路径（例如启用 `engineering.git/1` 时的 `.git` 目录），步骤 Agent 不能改写版本库元数据。
- 全权限配置的信任范围：Docker 隔离不包含默认只读或默认禁网，模型推理通常需要访问外网。使用默认的全权限配置时，整个 Harness 容器属于同一信任边界，容器内的工具进程可能读到该次运行的模型凭据与会话状态目录。宿主系统凭据库、未挂载目录以及其他项目数据在容器之外，任何权限选择都不会让容器访问宿主 Keychain 或 Secret Service。

详细权限资产与后端编译规则见[权限与后端手册](../kernel/permissions-and-backends.md)与 [`permissions/README.md`](../../permissions/README.md)。

## 凭据管理与跨平台存储

API Key 与访问令牌保存在系统凭据库中，数据库配置只记录不透明凭据引用（模型凭据按数据集、Harness 与服务商隔离为 `credentials.{harness}.{provider}`）。更新密钥会产生新引用。既有运行与技术重试使用原引用，原凭据不可读时报错，不会改用最新密钥。

| 平台 / 认证类型 | 存储与访问机制 |
|---|---|
| macOS | 由证书签名的 `devdesk-host` 直接访问 macOS Keychain，没有独立的助手程序。Host 校验自身代码签名并限定服务名与账户范围；后台读写禁用交互弹窗，显式授权期间互斥暂停其他钥匙串调用。详见[Host 签名与钥匙串](../crates/devdesk-adapters/signing-and-keychain.md) |
| Linux | 通过 `secret-tool` 访问已解锁的 Secret Service / D-Bus 会话（如 `libsecret-tools` 与 GNOME Keyring），不会改存为明文文件 |
| Codex OAuth | 使用数据集私有的受控认证文件，与系统凭据库中的 API key 隔离 |
| 开发态 `.env`（仅调试构建） | 发行构建不含 `.env` 加载能力。仅开发态（如 `scripts/dev/dev.sh` 或调试构建通过 `DEVDESK_ENV_FILE`）读取权限为 `600` 的 `.env`：GitHub 识别 `GH_TOKEN`、`GITHUB_TOKEN`、`GITHUB_ACCESS_TOKEN`；模型密钥支持各 Harness 声明的键名及共用键 `MINIMAX_API_KEY`、`DEEPSEEK_API_KEY`、`GLM_API_KEY`（连字符可替代下划线） |

## 领域包签名

- ZIP 带签名时，Host 总是验证 Ed25519 签名，签名无效则拒绝。
- 没有签名的包默认可以安装。设置 `DEVDESK_REQUIRE_SIGNED_DOMAINS=1`、在 `core/domain-release-trust.json` 登记该领域，或经受管发布安装时，要求可信签名。
- `domain.install` 传入 `approved_review_digest` 时，Host 会强制与当前 ZIP 的审阅摘要比对，不匹配返回 `domain_review_mismatch`；清单中的逐文件 SHA-256 当前不作为安装拦截条件，未签名的包不提供防篡改保证。

信任策略的格式与密钥轮换见[发布与合入门禁](release-integrity.md#正式发布验证与领域信任)。

## 外部工具出站安全与 OAuth

- OAuth 2.0：外部接入支持公共客户端 Authorization Code + PKCE S256 授权（回调路径 `GET /oauth/integrations/callback`）、令牌刷新与撤销。账户或 scope 变化须重新授权，可能已消费的授权码不会重放。
- HTTP / MCP 出站：外部工具在独立受管 Docker Worker 中执行，受项目绑定策略约束。Host 校验目标 URL，拦截 DNS 解析后的私网地址，并限制 HTTP 重定向。访问本机或内网服务须显式放行。认证头由绑定注入，模型不能通过调用参数覆盖认证头或扩大访问范围。发现外部工具目录后，仍须逐个项目授权才能使用。

## 远程监听与接入认证

开发 Host 默认只监听 `127.0.0.1`。监听其他地址有以下要求，操作步骤见[开发 Host 运行指南](run-binary.md#远程连接)：

- 连接密钥：必须设置 `DEVDESK_ACCESS_TOKEN`，32–512 个非空白 ASCII 字符。客户端通过 `POST /session` 提交密钥，换取 `HttpOnly`、`SameSite=Strict` 会话 Cookie。密钥不放在 URL 或查询参数中。
- 公开地址：经反向代理提供 HTTPS 时配置 `--public-url`（如 `https://desk.example`），并转发匹配的 `Host` / `Origin`。监听 `0.0.0.0` 或 `::` 时必须指定。明文 HTTP 只用于可信内网或加密隧道。

实现细节：[凭据与权限适配器](../crates/devdesk-adapters/credentials-and-permissions.md) · [Host HTTP 与安全](../crates/devdesk-host/http-and-security.md)。
