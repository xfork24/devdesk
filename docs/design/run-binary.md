# 开发 Host 运行指南

本页说明开发 Host 的安装、启动、配置和排查，对应 DevDesk 0.6.0。开发 Host 是 `devdesk-host` 的默认启动方式：一个进程独占一份 SQLite 数据集，运行工作台、工作流、Agent、领域接入、试装和验收。

生产环境的领域服务由同一个二进制的 `--role control|runtime|adapter|agent`（以及离线命令 `preflight|migrate|import-rsi`）承担，状态放在 PostgreSQL 与对象存储，见[领域服务运行时手册](../runtime/README.md)。本页的数据目录、会话、监听和环境变量说明不适用于这些角色。把开发 Host 监听到远程地址，得到的仍是单数据集的开发 Host。

运行打包好的二进制和前端制品，宿主机不需要安装 Rust、Python、Node.js 或数据库服务。运行 Agent、测试和领域处理器需要 Docker Engine。

## 快速启动

```bash
# 只提供协议服务，默认监听 127.0.0.1:4317，数据父目录默认为 ./data
./devdesk-host --data "/完整路径/devdesk-data" --port 4317

# 同时提供本地 Web 工作台，指向解包后的 Web Core 目录
./devdesk-host --data "/完整路径/devdesk-data" --web-dir /path/to/devdesk-core-web-0.6.0
```

仓库还提供以下启动脚本：

- `scripts/dev/dev.sh`：从源码构建并启动。接受 `--web-dir`，传入预构建的 Web Core 时跳过前端构建。
- `scripts/dev/start-devdesk.sh --web-dir ./devdesk-core-web-0.6.0.tar.gz`：启动时把 Web Core 解压到临时目录，Host 退出后清理。
- `scripts/dev/start-devdesk.command`：macOS Finder 启动器。放在 Host 同级目录双击，使用同目录的 `data` 与 Web Core 压缩包并打开浏览器。同一数据集的 Host 已在监听时直接打开页面。

macOS 使用已签名的 `devdesk-host` 才能直接访问 Keychain，签名与凭据授权命令见[Host 签名与钥匙串](../crates/devdesk-adapters/signing-and-keychain.md)。

## 命令行

### 启动参数

| 参数 | 默认值 | 说明 |
|---|---|---|
| `--data PATH` | `./data` | 数据父目录。不能指向已有数据集内部，例如包含 `global.sqlite3` 的 `core/` |
| `--setup` | 关 | 在浏览器向导页选择数据父目录，不能与 `--data` 同时使用 |
| `--host IP` | `127.0.0.1` | 监听地址。非本机地址须先设置 `DEVDESK_ACCESS_TOKEN` |
| `--port PORT` | `4317` | 监听端口 |
| `--public-url URL` | 无 | 对外地址 `http(s)://HOST:PORT`，不带路径、账号和参数。监听 `0.0.0.0` 或 `::` 时必填 |
| `--web-dir DIR` | 无 | Web Core 目录。不给时只提供协议服务 |
| `--bootstrap-file PATH` | 见[连接密钥](#本机与远程连接) | 本机连接密钥文件的绝对路径 |
| `--prepare-credentials` | 关 | 凭据预检失败时在监听端口前退出 |
| `--builtin-packages DIR` | 无 | 随本版本提供的领域包目录，启动时比对 |
| `--enable-builtin-packages` | 关 | 安装并启用上述目录中较新、已重建或尚未用过的包，须与 `--builtin-packages` 一起使用 |
| `--trial-web-root DIR`、`--trial-browser FILE` | 无 | 试装核对网页用的源码目录和 Chromium，须一起给出 |

### 其他命令

| 命令 | 作用 |
|---|---|
| `--version`、`--help` | 输出版本或用法。`--help` 目前没有列出 `--role`、`capabilities` 和在线备份命令 |
| `--data PATH --authorize-credential REFERENCE` | 为签名后的 Host 授权一条已保存的系统凭据，然后退出 |
| `capabilities --print`、`--describe` | 输出本二进制的能力清单 JSON，后者附带发现信息 |
| `sandbox-policy --print`、`--check`、`--install` | 查看、检查和安装 [Linux 权限策略](#linux-权限策略) |
| `storage plan`、`migrate`、`upgrade-global`、`rollback` 加 `--data PATH` | [离线存储升级](data-and-recovery.md#离线存储升级与回退) |
| `storage backup --data PATH --out PATH` | [在线备份](data-and-recovery.md#在线备份与隔离恢复) |
| `storage restore --data PATH --from PATH` | 恢复到新目录并隔离 |
| `storage admit --data PATH --reconciliation PATH` | 核对后放行恢复的副本 |
| `--role …` | 集群角色、发布预检和证据导入，见[领域服务运行时手册](../runtime/README.md) |

`storage` 命令的参数顺序固定，`--data` 在前。

### 环境变量

| 变量 | 作用 |
|---|---|
| `DEVDESK_ACCESS_TOKEN` | 操作员连接密钥，32–512 个非空白 ASCII 字符。监听非本机地址或使用 `--public-url` 时必须设置 |
| `DEVDESK_OPERATOR_ID` | 操作员标识，本机密钥默认 `local-owner`，显式密钥默认 `configured-operator` |
| `DEVDESK_CLIENT_ACCESS_TOKEN` | 只读客户端密钥，须与操作员密钥不同 |
| `DEVDESK_PRINCIPALS_FILE` | [项目个人授权](#项目独立审批与审计)文件的绝对路径 |
| `DEVDESK_SERVICE_CONCURRENCY` | 领域服务并发，1–1000，仅在没有保存过启动参数时生效 |
| `DEVDESK_REQUIRE_SIGNED_DOMAINS` | 设为 `1` 时，安装领域包要求可信签名 |
| `DEVDESK_DOMAIN_SIGN_KEY` | 平台构建候选包时使用的 Ed25519 签名私钥路径 |
| `DEVDESK_SDK`、`DEVDESK_PYTHON` | 领域 SDK 目录和 Python 解释器，用于材料处理与候选包构建 |
| `DEVDESK_TRIAL_WEB_ROOT`、`DEVDESK_TRIAL_BROWSER_BIN` | 与 `--trial-web-root`、`--trial-browser` 等价，选项优先 |
| `DEVDESK_LOCAL_OCR_*`、`DEVDESK_LIGHTON_OCR_*`、`DEVDESK_OCR_*` | 识别引擎的模型、地址、策略文件、证书和密钥，见 [OCR 接入](../sdk/ocr.md) |
| `DEVDESK_EXECUTION_PROFILE` | 能力配置文件。安装或运行声明了 `execution_v1` 的服务时必须提供 |
| `DEVDESK_GITHUB_LOCAL_AUTH` | 设为 `environment` 或 `cli` 时使用环境或 GitHub CLI 的登录，只限本机监听 |
| `DEVDESK_RUNTIME_CACHE` | 安装缓存的绝对路径，默认 `$XDG_CACHE_HOME/devdesk/installations`，未设置时在 `~/.cache` 下 |
| `DEVDESK_RUNTIME_MIN_FREE_BYTES` | 启动运行容器要求的可用空间，至少 4 GiB，默认 4 GiB |
| `DEVDESK_PREPARED_DEPENDENCY_CACHE`、`…_SHA256` | 预先准备的依赖目录与清单摘要，须一起设置，见[运行时准备](../crates/devdesk-adapters/runtime-preparation.md) |
| `DEVDESK_FORCE_DOMAIN_IFRAME` | 设为 `1` 时，所有领域页面都用 iframe 隔离 |
| `DEVDESK_PERF_LOG` | 设为 `1` 时输出[详细性能日志](quality-and-limits.md#诊断顺序与性能观测) |
| `DEVDESK_SQLITE_OWNER_WAL` | 设为 `1` 时，新建项目使用 [v68 试点存储](data-and-recovery.md#新建项目的-v68-调度试点)，不用于正式数据 |
| `DEVDESK_ENV_FILE` | 只在调试构建中生效，指定 `.env` 路径 |

## 领域工作台独立发行

Host、Web Core、领域 SDK 和各领域包独立发行。从仓库根目录运行 `./scripts/release/package.sh all`，会构建 Host、Web Core、SDK、软件开发和领域接入包，每份归档附 SHA-256 校验文件。Host 归档不含上面的启动脚本。CI 只验证本仓源码。打桩日报由独立仓库维护，需要时将 `DEVDESK_REPORT_SOURCE` 指向[构建清单](../../scripts/release/domains.json)指定仓库的已授权本地检出，再显式运行 `./scripts/release/package.sh pile-driving-report`。

| 发行制品 | 版本 / 文件名 | 合同与用途 |
|---|---|---|
| Core Host | `devdesk-core-host-0.6.0-<target>.tar.gz` | JSON-RPC 2.0、清单格式 2、领域协议 3；SQLite 基线全局 v26、项目 v67；支持 7 种受管 Harness。同一二进制也用于集群角色 |
| Web Core | `devdesk-core-web-0.6.0.tar.gz` | `web.react` 渲染目标、Web SDK 主版本 `1`、Web Kit `0.6`；提供共享前端运行时 `/assets/devdesk-ui.mjs` 与 `/assets/devdesk-kit.mjs` |
| Domain SDK | `@devdesk/domain-sdk` `0.6.0` | 领域开发 CLI、JSON Schema、Host 能力快照、Worker 引导与 Web `.d.ts`（供开发端构建领域 ZIP） |
| 软件开发领域包 | `software-development-<版本>.zip` | 清单格式 2，依赖 `engineering.git/1` 与 `engineering.tests/1`，提供 Feature、Task、独立测试与 PR 交付工作台。版本以包内 `domain.json` 为准 |
| 打桩日报领域包 | `pile-driving-report-<版本>.zip` | 来源见[发行清单](../../scripts/release/domains.json)，版本以来源仓库的 `domain.json` 为准 |
| 领域接入包 | `domain-onboarding-<版本>.zip` | 依赖 `engineering.git/1`，支持业务访谈、领域包定义、研发交接和验收。版本以包内 `domain.json` 为准 |

### 导入与激活领域包

1. 准备领域 Worker 基础镜像。激活使用 ESM Worker 的领域包前，在宿主机 Docker Engine 拉取 `GET /capabilities` 中 `worker.image` 声明的固定摘要镜像：

```bash
docker pull node@sha256:4660b1ca8b28d6d1906fd644abe34b2ed81d15434d26d845ef0aced307cf4b6f
```

2. 导入并激活。在工作台「领域管理」页选择一个或多个领域 ZIP，审阅权限后安装并激活。同一 Host 可以同时启用多个领域，每个标签页独立选择领域和项目。没有激活任何包时，空领域工作台提供管理员讨论、配置管理、历史记录与内置自检流程，自检不需要模型凭据。
3. 非浏览器客户端先用连接密钥调用 `POST /session` 建立会话，再通过 `query.domain.active` 读取已启用领域及目标领域的 `epoch` 与贡献目录，监听 `GET /domain-events` 跟踪代次切换；项目接口与事件流携带 `project_id` 与 `domain_epoch`，投影类贡献调用 `query.domain.contribution`，其他处理器调用 `query.domain.invoke`。
4. 启动时活动领域的外部存储目录不可用，Host 会回到空领域。在「领域管理」激活该包后，前往「设置 → 数据与运行」重新指定有效目录即可按原项目 ID 接回并修复 Git 工作树路径。

### 启动时比对和启用内置领域包

`--builtin-packages 目录` 告诉 Host 哪些领域包随本版本提供。启动时 Host 打开数据集并取得独占锁之后，用目录里的 ZIP 比对已启用的版本，在标准错误输出一行 `builtin_packages` 记录。没有列在目录里的领域包不读取也不改动。同一个包有多个版本时取最新的。

加上 `--enable-builtin-packages`，Host 会加载目录里的包，只有主动卸载过的和会造成降级的除外：

| 状态 | 含义 | 启动时的动作 |
|---|---|---|
| `current` | 启用的就是随版本提供的归档 | 无 |
| `outdated` | 启用的版本较旧 | 安装并启用，结果记为 `enabled`。失败时记为 `failed` 并写明原因，原版本继续使用 |
| `rebuilt` | 版本号相同，内容不同，例如改了包的源码 | 与 `outdated` 相同 |
| `ahead` | 启用的版本更新 | 无，不降级 |
| `incomparable` | 版本号无法比较大小 | 无 |
| `not_enabled` | 数据集还没有用过这个包 | 与 `outdated` 相同，安装并启用 |
| `unloaded` | 操作员在领域管理里卸载或删除了这个包 | 无。重新激活后，下次启动恢复自动加载 |

- 启用新版不影响已经开始的工作。项目里冻结的 Agent、能力、技能和计划仍按原修订解析，服务请求继续运行受理时那一版的代码。新的工作采用新版。
- 授权不会自动延续。记录里的 `renewals` 列出需要操作员重新办理的事项：`publication` 是要重新发布的对外服务，`binding` 是要重新授权的内部服务绑定。需要该绑定的在途请求会等待，重新授权后继续。
- `scripts/dev/dev.sh` 每次启动都从 `plugins/` 源码重新打包 `software-development` 和 `domain-onboarding`，并带上这两个选项，不需要先打包到 `dist/`，也不需要为了加载改动而提升版本号。要加载打好的 ZIP，用 `--builtin-packages 目录 --enable-builtin-packages` 指定目录，或在领域管理中上传。启动后再改的源码要重启才生效。启动脚本 `start-devdesk.sh` 在旁边有 `builtin-packages` 目录时只做比对，启用需要自己加 `--enable-builtin-packages`。

### 受理前检查

声明了受理前检查的服务（领域接入是其中之一）在收到申请、还没有启动任何工作流时，由 Host 一次查完并列出全部缺项：GitHub 身份、目标仓库与改名跳转、模板基线，已附材料，承接项目和内部服务授权，领域包版本，岗位技能，Docker 与固定镜像，研发项目的测试运行器与镜像格式，测试报告器，研发项目选用的工作流是否与受托入口一致，离线 SDK，发布签名私钥及其公钥是否受信，以及所选页面形态需要的浏览器。有缺项时申请不启动，并逐项给出处理办法。没有受信签名时可以试装，所以发布签名只对静默申请是缺项。受理时还无法知道的事项会注明在哪一步检查。内部服务授权和承接项目的受托入口只对静默申请是缺项：交互申请可以先提交，由人在研发授权面板里选定承接项目并一并授权。技术探索早于这一步，所以交互申请也可以在申请页点“核对并授权研发项目”提前办好。静默申请没有人在场，由提交人在申请页点“核对并授权研发项目”，选定承接项目并一次授权，通过检查后再提交。

检查只报告，不恢复镜像，不准备环境，也不探测识别引擎或模型服务商登录。回执随申请保存，可用 `query.domain.preflight` 读取，格式见 [preflight-receipt.schema.json](../../schemas/preflight-receipt.schema.json)。

### 试装的网页核对

`--trial-web-root 目录` 和 `--trial-browser 文件` 指定服务试装核对页面时使用的网页源码目录（已执行 `npm ci`）和 Chromium 可执行文件，两项需要一起给出。它们等同于环境变量 `DEVDESK_TRIAL_WEB_ROOT` 与 `DEVDESK_TRIAL_BROWSER_BIN`，同时存在时以选项为准。两者都没有时，试装把页面记为未核对，受理前检查也会据此判断。`scripts/dev/run-host.py` 在源码目录里能找到 Playwright 时会自动填好。

在 macOS 的终端里用 `dev.sh` 启动时，屏幕只显示连接密钥文件、地址和平台，诊断信息写进 `~/Library/Application Support/DevDesk/runtime/<数据目录摘要>/host.log`，上一次启动的留在 `host.previous.log`。Host 自己出错退出时，屏幕会显示日志末尾和日志位置。输出被重定向到文件或管道时，诊断信息仍写到标准错误。

制品构建与运行依赖图见[领域平台架构](domain-platform.md#构建与运行依赖)，本地打包与验证流程见[开发者上手指南](../onboard/README.md)。

## 模型与运行准备

DevDesk 受管运行 Codex、DSH、Pi、OpenCode、mcode、ZCode 和 Claude Code 七种 Harness，全部支持根经理编排与角色讨论，固定版本见 [Agent 运行与通信](agent-runtime.md#7-种受管-harness-与-docker-sandbox)。首次使用按以下顺序准备：

1. 准备执行镜像（`runtime.prepare`）。在「设置」中选择默认 Agent Harness，点击「准备所选 Harness 执行镜像」，也可以在基础组件页为某个 Harness 修订单独准备。首次派发步骤或发起讨论时会自动准备。
2. 配置模型服务商与凭据。按 Harness 配置凭据与服务地址。Codex 使用官方 OAuth（数据集私有认证文件），Claude Code 使用 Claude 订阅的官方网页登录，授权后把网页显示的授权码粘贴回设置页，Ollama 默认免密，ZCode 使用智谱编程订阅，MiniMax Code 使用 MiniMax M Plan。在编辑器选择智谱、MiniMax 或 DeepSeek 时可实时拉取 DSH 模型目录，保存的 Model 按服务商系列在多 Harness 间共享。
3. 使用本机 Ollama 时检查容器能否连通。宿主的回环地址在容器连接中转换为 `host.docker.internal`。Linux 的 `host-gateway` 只解决地址解析，只监听 `127.0.0.1` 的 Ollama 仍然连不上，须配置监听地址或可达代理。使用远程 Docker daemon 时，网关不一定指向 Host 本机。DevDesk 不自动拉取模型，Sandbox 禁网时推理请求会被阻止。
4. 首次准备 ZCode 时，Host 下载固定摘要的官方源码归档，在本机 Docker 内编译 CLI。镜像构建与导出共用 40 分钟时限，完成后复用本地缓存。
5. 为项目的编排角色和执行角色绑定 Agent，核对 Sandbox 与双层权限绑定。先用一次角色讨论验证模型连通与工具授权，再启动正式工作流。

发行构建在启动调度前预检已保存的 GitHub Token 与模型凭据。带 `--prepare-credentials` 启动时，任何一项预检失败都会在监听端口前退出。各 Harness 协议与模型连接矩阵见[接入参考](reference/integrations.md#harness-与模型服务)。

### Docker 执行网络

受管运行使用本机 Docker 的无网关隔离网络。每轮 worker 可到达冻结的模型源与本轮 MCP 桥。外层 Sandbox 白名单可另行列出确切 HTTPS 安装源。固定 Node 基础镜像运行转发器，比照这些目的主机和端口检查解析结果，向已核对的 IP 建连。转发器核对 TLS 客户端握手中的服务名，原客户端继续验证服务证书。私有 HTTP 模型与 MCP 保留原 Host 头，跨源重定向会被拒绝。运行容器只使用隔离网络的名称映射，连接控制面也不能通过转发器。Docker daemon 缺少隔离网桥能力或固定转发镜像时，Host 拒绝启动相应运行。

| Harness | 外层模型及 MCP | 内层工具 |
|---|---|---|
| Codex | 官方 OAuth 与模型源 | 可禁网，外层继续服务模型 |
| DSH | 冻结模型源 | 受限文件模式且限定原生工具时可禁网 |
| Claude Code | `api.anthropic.com` 与 `platform.claude.com`，工具走会话通道 | 沿用外层约束 |
| Pi | 冻结模型源，工具走进程内扩展 | 沿用外层约束 |
| OpenCode、MiniMax Code、ZCode | 冻结模型源与轮次 MCP 桥 | 沿用外层约束 |
| Tests | 无网络 | 无网络 |

工具层独立目标清单仍须对应原生可执行策略。当前后端拒绝该配置。固定镜像的安装发生在受信构建阶段。隔离 Git 草稿准备仅允许 Debian 的 HTTPS 包源，运行中的开放工具不继承该授权。

### 在 Docker 中识别执行容器

新建 Agent 执行容器使用 `devdesk-{领域缩写}-{项目短 ID}-{角色}-{短 UUID}`。例如软件开发的 `software-development` 缩为 `sd`，领域接入的 `domain-onboarding` 缩为 `do`。项目和末段均直接使用对应 UUID 的前 8 位十六进制字符。角色保留冻结 Role ID 在 `role-` 后的完整部分，短横线及 Docker 容器名不支持的字符换成下划线，例如 `software-development.role-team-manager` 得到 `team_manager`。全局讨论使用 `core-global`，同一领域共用的处理器 Worker 使用 `shared-worker`，例如 `devdesk-do-shared-worker-01234567`。

当角色标识以 `.role.` 分隔时，现有实现保留完整标识。例如领域接入包的 `domain-onboarding.role.analyst` 显示为 `domain_onboarding.role.analyst`。同一角色出现不同末段表示不同执行，具体任务需结合会话记录核实。

| Docker 中的名称 | 用途与核对方法 |
|---|---|
| `devdesk-egress-{完整执行 UUID 去掉连字符}-{序号}` | 为一次受控执行临时创建的 Node 出站代理。按目标主机名分组排序，同一主机多个端口共用代理，序号从 0 开始。代理会先于主容器启动，执行结束后随网络回收。比较代理 UUID 的前 8 位与主容器末段，再核对完整的 `devdesk.egress` 与 `devdesk.operation` 标签。 |
| Docker 自动分配的短名称 | 临时的工作区写入探测等 `docker run --rm` 也可能出现。仅凭随机名称无法推断归属，应结合镜像、命令与创建时间判断。 |
| `devdesk/managed-{提供方}:{构建配方摘要前24位}` | 受管镜像。不同权限脚本和运行时文件会生成不同摘要。即使工具版本一致，不同配方也可以并存，创建时间不代表 Harness 的修订顺序。 |

Host 结合完整的 `devdesk.operation` 标签和执行根目录核对容器归属。已有的 `devdesk-{旧 UUID}` 容器仍能通过原有名称被核对和清理。

### Host 并发与资源

在工作台打开「设置 → Host 并发与资源」。输入框显示下次启动使用的参数，每项列出当前、已存与推荐值。先填入推荐值或手动修改，再保存并在合适的时间重启 Host。刷新网页不会启动新进程。原有 Agent 会话额度单独设置。推荐值适用于独享的 8 核、16 GiB Apple M1，详见[各项参数与调优方案](../plans/host-concurrency-tuning/PLAN.md)。

领域服务调度和执行使用独立于 HTTP 的线程池，按包版本轮流取得可用名额。未保存过启动参数时按可用 CPU 并行度取 4–24，可通过环境变量 `DEVDESK_SERVICE_CONCURRENCY` 指定 1–1000。保存过后优先使用数据集配置。该数字限制调度准入，实际执行还受阻塞线程、文件描述符和容器资源等约束。超过项目 OCR 并发上限的识别步骤会等待后重试。

JavaScript 领域 Worker 按包摘要和入口复用，每个进程一次处理一个调用。没有空闲 Worker 时，Host 会启动新进程。默认保留阈值为 24，忙碌进程可暂时超过阈值。默认空闲回收时间 120 秒，单 Worker 最多调用 500 次。工程测试和外部工具使用独立的执行容器，WASM 领域处理器在 Host 进程内执行。

## 数据与退出

### 数据目录

Core 数据位于 `<data>/core/`，各领域项目默认位于 `<data>/<domain-id>/projects/<project-id>/`，也可以在设置中配置外部的领域存储父目录。同一 Core 数据目录同一时刻只允许一个 Host 打开。Host 启动前检查库版本与未完成的切换清单，不会自动迁移旧库。目录布局与版本契约见[存储、并发与恢复](data-and-recovery.md#sqlite-基线与数据目录布局)。

### 离线存储升级

停止 Host，以及任何打开了同一外部项目路径的其他 Host，再执行以下命令。`--data` 的路径与当前 Host 一致，指向包含 `core/` 的父目录。

```bash
./devdesk-host storage plan --data /path/to/data
./devdesk-host storage migrate --data /path/to/data
```

`migrate` 支持同一数据集混合全局 v24/v25/v26、项目及讨论 v64/v66/v67。项目与讨论 v65 没有迁移路径，只能只读导出。只升级全局库时用 `storage upgrade-global`。支持范围、备份位置、回退与历史只读导出见[离线存储升级与回退](data-and-recovery.md#离线存储升级与回退)。

### 退出与排空

- 立即停机：工作台设置、`POST /shutdown` 或终端 `Ctrl+C`。Host 停止接收新调度，并核对受管 worker 的停止状态。已执行的 Git 和远端操作不会回滚，重开后自动核对未决操作。关闭浏览器不影响 Host。
- 排空：`POST /drain`、向进程发送 `SIGUSR1`，或 `scripts/dev/dev.sh --drain [--port 端口]`。Host 让正在执行的轮次结束后再退出，见[排空后重新部署](workflow.md#排空后重新部署)。
- 切换 `--data` 目录须退出后重启。

### 凭据来源

发行构建不加载 `.env`，通过设置页把凭据存入系统凭据库。macOS 签名 Host 直连 Keychain，Linux 依赖 `secret-tool` 与已解锁的 Secret Service/D-Bus。

调试构建读取权限为 `600` 的 `.env`，路径由 `DEVDESK_ENV_FILE` 指定，`scripts/dev/dev.sh` 默认使用仓库根目录的 `.env`。GitHub 支持 `GH_TOKEN`、`GITHUB_TOKEN`、`GITHUB_ACCESS_TOKEN`。模型支持各 Harness 键名及 `MINIMAX_API_KEY`、`DEEPSEEK_API_KEY`、`GLM_API_KEY` 和 `OLLAMA_API_KEY`（也接受 `Ollama-API-Key`）。[Ollama 的默认密钥适用范围](reference/integrations.md#本机-ollama-与容器路由注意)取决于实际服务地址。

## Linux 权限策略

Host 内置权限运行资产。在启用 AppArmor 的 Linux 宿主机上使用受限嵌套权限（`docker-nested-v2`）前，请先审阅、检查并安装专用策略：

```bash
./devdesk-host sandbox-policy --print
./devdesk-host sandbox-policy --check
sudo ./devdesk-host sandbox-policy --install
```

从 v1 升级时也需安装 `devdesk-harness-v2`，安装器保留原有的 v1 文件。历史会话仍保留原权限记录。若继续执行时出现 `permission_asset_mismatch`，请创建带上下文的后继会话。

安装器只加载 DevDesk 专用策略并校验资产权限。默认的全权限配置（`docker-default-v1`）不需要安装该策略。缺少必需的权限后端时，Host 拒绝运行，须修复环境或调整权限配置。

## 本机与远程连接

本机 Host 默认只监听 loopback。首次启动会生成用户私有的连接密钥，并在终端报告文件路径。默认路径是 `~/.devdesk-host-auth/<端口>.token`。Windows 使用 `%LOCALAPPDATA%/.devdesk-host-auth/<端口>.token`。可以用 `--bootstrap-file /绝对路径/host.token` 为固定部署选择独立的私有文件，文件及所在目录须位于容器挂载目录之外。在 Unix 上，Host 仅接受当前用户可访问的目录和文件。macOS 可将文件内容直接复制到剪贴板，再贴入「连接密钥」。

### 远程连接

现有部署可以立即设置显式 `DEVDESK_ACCESS_TOKEN`，本机监听也适用。远程监听必须由管理员配置 32–512 个非空白 ASCII 字符的高熵连接密钥。设置稳定的 `DEVDESK_OPERATOR_ID` 可区分不同部署的操作员。`DEVDESK_CLIENT_ACCESS_TOKEN` 向普通 API 客户端签发只读会话。

```bash
export DEVDESK_ACCESS_TOKEN="<32-512位随机非空白ASCII密钥>"
export DEVDESK_OPERATOR_ID="operations"
./devdesk-host --host 192.168.1.10 --port 4317 \
  --data "/完整路径/devdesk-data" \
  --web-dir ./devdesk-core-web-0.6.0
```

- 浏览器访问工作台后输入连接密钥。页面加载和跨源 `/connection` 探测都不签发会话。工作台在内存中保留本次显式输入，原标签页可在 Host 重启后重新交换。没有可用会话或内存凭证时重新登录。
- CLI 用 `POST /session` 提交 `{"access_token":"…"}`，在后续请求中使用返回的 HttpOnly Cookie。通过 `DELETE /session` 撤销当前会话。会话最长有效 12 小时。操作员和只读客户端的会话在 Host 重启后继续有效，更换连接密钥或操作员标识后失效。Host 只在 `core/sessions-<端口>.json` 保存会话令牌的摘要。项目个人授权的会话不保存，重启后重新登录。领域 SDK 的 `verify/dev` 支持默认本机凭证文件，也支持 `DEVDESK_VERIFY_BOOTSTRAP_FILE` 和显式的 `DEVDESK_VERIFY_ACCESS_TOKEN`。
- 初始化、停机、凭据与配置写入、人工确认和批准需要操作员。隔离领域页只能发起声明过的请求，涉及操作员权力时由工作台展示确切请求并征得确认。新人工决定保存操作员标识及连接来源。
- 这里的反向代理只服务单个开发 Host，集群的网关配置见[部署](../runtime/deployment.md)。经反向代理提供 HTTPS 时，通过 `--public-url https://desk.example` 指定有效源，代理透传匹配的 `Host` 与 `Origin`。Host 按直接 TCP 对端和全局预算限制失败交换，忽略请求提供的 `Forwarded` 与 `X-Forwarded-For`。代理前有多个客户端时，在代理层按真实来源限速。
- 监听 `0.0.0.0` 或 `::` 要求指定 `--public-url`。远程浏览器通过「连接内核」探测后进入目标工作台，凭证通过目标工作台提交。明文 HTTP 仅限可信内网或加密隧道。

### 项目独立审批与审计

需要分人提交和审批时，启动 Host 前将 `DEVDESK_PRINCIPALS_FILE` 设为私有 JSON 文件的绝对路径。目录和文件在 Unix 上分别设为 `0700` 和 `0600`，放在工作区、数据集和容器挂载范围之外。示例中的项目 ID 及摘要都要替换。为每人单独生成 32–512 位高熵非空白 ASCII 密钥，文件只存密钥原始字节的 SHA-256 小写十六进制摘要，不包含换行。登录仍用 `POST /session` 提交本人密钥。

```json
{
  "revision": 1,
  "subjects": [
    {"subject_id":"alice","key_sha256":"<独立密钥的64位摘要>","grant":{"project_id":"<项目ID>","role":"operator","version":1}},
    {"subject_id":"bob","key_sha256":"<另一密钥的64位摘要>","grant":{"project_id":"<项目ID>","role":"approver","version":1}}
  ]
}
```

个人授权通过项目 RPC 使用，调用时必须显式传 `params.project_id`。管理员保管配置文件，保证主体 ID 标识稳定且不同人员不共用身份。密钥不得重复。每张凭据仅绑定一个项目和一个角色，均可读本项目的 `query.workflow_instance`、`query.workflow_executions`、`query.workflow_record`。独立会话没有全局设置、事件流、领域页代理或工作台引导权限。

需要团队、兼岗或有期限的岗位时，在单个主体记录中与 `grant` 并列加入 `membership`。例如

```json
{"id":"review-east","source":"staff","organization_id":"org","team_id":"east","position_id":"reviewer","starts_at":1780000000000,"expires_at":1810000000000,"actions":["workflow.decision.resolve"]}
```

同一主体兼岗时每条记录都须有任职，使用相同目录来源与不同的任职 ID 和密钥，服务与自然人身份不可混用。任期为 Unix 毫秒，含起点、不含终点。可选的 `actions` 只允许收窄当前角色的 RPC 范围，空数组表示不允许任何 RPC。更新任职时同时递增授权版本。移除一项任职不会中断同一人的其他岗位。代理或兼岗不改变签署人的身份。用 `GET /session/audit?self=1` 查看本人当前的主体、授权、任职和可用方法，Host 仍在实际提交时核验项目、角色和任期。实名项目会话还返回该项目当前的 `domain_id` 与 `domain_epoch`，其他项目参数不会改变授权范围。全局操作员可用 `&project_id=...` 读取指定项目绑定，未绑定的项目省略这两项。项目审计记录用 `subject_id/任职ID` 区分同一人的不同岗位。

| 角色 | 额外权限 |
|---|---|
| `operator` | 派发步骤、暂停和恢复流程，通过 `workflow.decision.request` 提交确切请求，读写本项目的工作流改进策略 |
| `approver` | 通过 `workflow.decision.resolve` 对指定请求和修订批准或拒绝，查看并确认讨论中的业务规则 |
| `auditor` | 通过 `GET /session/audit?offset=0` 追溯本项目的角色授权变更、个人主体登录、写请求与拒绝记录，通过 `query.workflow_improvement` 查改进委托 |
| `service` | 只读工作流，不能代签 |

若岗位需要管理项目讨论通信，在 `operator` 的 `membership.actions` 明确列出 `agent.channel.configure`、`query.agent_messages` 和 `conversation.send`。该成员仅能向本人已绑定的限定会话发言，消息只接受正文和客户端消息 ID。通道期限不得超过任期。后台收发和受托工作也从目录复核原授权，移除或修改任职会使原授权失效。通信签收不授予工作流审批权。

查询本项目的 `query.project_workflow_summary` 时使用 `view=operations`。操作员与审计员可核对工作及用量，审批人只收到本人相关的决定和标题。权限在每次 RPC 进入时以当前目录为准。

启用后，全 Host 的工作流人工确认都需经过独立审批。原部署密钥保留管理能力，不能直接确认、处理审批请求或通过经理消息代签。新请求绑定提交者、计划修订和交付内容。同一主体即使更换会话或角色也不能自签。未启用时，保留本机单人操作模式，决定回执标明是否同人处理。启用个人授权时已提交的个人请求不能通过关闭此设置改用部署密钥签署。

需要会签时，`workflow.decision.request` 的 `payload` 可附 `reviewers:["bob","charlie"]` 和 `minimum_approvals:2`。省略人数表示全员通过，任何一人拒绝即退回。可用 `decision_by` 约束任职的 `position_id`，保留值 `project_operator` 使用原项目审批权限。全自动流程按已确认规则中的同名字段和 `within_minutes` 冻结决定职责。普通请求可用 `decision_deadline` 指定截止毫秒，另用 `escalation` 指定独立升级人。到期后请求仍然有效，升级人也可以决定，原审批人不失去决定资格。

从运营待办读取请求 ID 和最新修订，调用 `workflow.decision.resolve`。每次操作都写 `reason`，另填三者之一，表态用 `approved`，一次转交用 `delegate_to` 加 `delegate_until`，撤回用 `revoke_delegation:true`。转交仅限同项目符合岗位且未占用席位的独立审批人，最长 24 小时，不得超过决定期限。代理不能再转交。中间回执为 `pending`，以返回的 `revision` 继续。达标生效前会核对每位签署人的当前授权与原产物，失效票保留在最终回执中并标明 `counted:false`。

修改时递增文件 `revision`，轮换密钥或改变授权时也递增对应 `grant.version`。撤权时删除该主体，保留其他条目，原子替换文件。下一次登录、RPC 或审计读取重新校验。已获准的请求完成后，变更生效并注销受影响的全部会话。格式错误、权限过宽或版本倒退会阻止新授权。

Host 在同一目录的 `<文件名>.audit.jsonl` 追加脱敏事件。项目审计员读取的 `identity.policy` 事件仅列出本项目变更前后的授权，分别见 `previous_grants` 和 `grants`，撤权后仍可追溯。其他项目独有的变更、全局策略摘要与版本对项目审计员不可见。管理员可用同一接口查看完整授权变更、匿名登录失败和全局操作，包括安装与信任变更。每页最多 100 行，按返回的 `next_offset` 继续读取。`command_hash` 是命令 ID 的 JSON 字符串编码的 SHA-256，可与项目库的 `command-context:<摘要>` 关联。工作流命令归属和决定与业务变更同事务保存，Host 审计文件单独追加，部署时应连同授权文件保护和备份。

## 按症状排查

| 症状 | 优先检查与处理 |
|---|---|
| 数据集被占用（`dataset_locked`） | 检查宿主机是否已有另一个 Host 进程打开同一目录 |
| Host 提示等待 Docker | 启动 Docker Desktop 或 Docker Engine。Docker 恢复后，Host 自动复查原容器并继续调度 |
| Docker Desktop 拒绝挂载已存在的运行目录 | macOS 上替换同名目录后，Docker 虚拟机可能仍使用旧的路径视图。Host 对识别到的绑定路径用固定基础镜像做只读目录探测，再重新执行原挂载预检。项目归档保留空的 `execution` 和 `execution/sessions` 作为稳定挂载祖先。持续失败时，核对实际数据路径是否位于 Docker Desktop 的文件共享范围内。 |
| 容器启动或权限准备失败 | 检查 Docker 服务、挂载路径许可、镜像可用性以及 Linux AppArmor 策略（`sandbox-policy --check`） |
| ZCode 首次准备超时 | 检查 Docker 磁盘空间、源码与依赖网络连通性及原准备状态；核对原操作后以同一配方重试可复用构建缓存 |
| 模型连接或鉴权失败 | 核对冻结配置版本、系统凭据授权（macOS Keychain / Linux Secret Service）、容器网络及 Ollama 监听地址 |
| 旧讨论在权限更新后无法继续 | 保留原会话，检查当前 Profile 与 Binding，按工作台提示创建继承上下文的后继会话 |
| GitHub 仓库接入失败 | 检查设置中的 GitHub 凭据状态、仓库权限与网络；若克隆尚未开始，更新凭据后点击「核对并重试原操作」 |
| 步骤长期停滞无进展 | 查看步骤状态属于 `needs_input`、`waiting_confirmation`、预算耗尽还是 `needs_reconciliation` |
| 远程工作台拒绝连接 | 核对 `DEVDESK_ACCESS_TOKEN`、`--public-url` 以及反向代理透传的 `Host` / `Origin` 是否一致 |

排查前先记录项目 ID、工作流实例、步骤执行 ID 与原始报错，不要清空数据库或重开任务。更多诊断指标见[质量与边界](quality-and-limits.md)。
