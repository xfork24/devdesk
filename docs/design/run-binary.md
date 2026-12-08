# DevDesk 0.6 运行指南

Host、Web Core 和领域 ZIP 独立发行。运行已打包的制品无需 Python、Rust、宿主 Node 或数据库服务。

## 启动

解压与操作系统和 CPU 匹配的 Host。API 客户端可以直接连接仅启动 Host 的工作台。

```bash
./devdesk-host --data "/完整路径/DevDesk 数据" --port 4317
```

运行 Web 工作台时解压 Web Core，并加上 `--web-dir`。终端会显示连接地址，默认是 `http://127.0.0.1:4317`。默认使用启动目录下的 `./data` 作为数据父目录。用 `--data PATH` 指定其他父目录，或用 `--setup` 在 Web 页面选择。macOS 使用可访问 Keychain 的签名 Host。见[签名与凭据](../crates/devdesk-adapters/signing-and-keychain.md)。

## 领域工作台独立发行

解压与操作系统及 CPU 匹配的 `devdesk-core-host-0.6.0-<target>.tar.gz` 和 `devdesk-core-web-0.6.0.tar.gz`。启动后，在工作台「领域管理」页导入并激活与 Host 一起发布的领域包 ZIP。软件开发与电商出库的包版本各自维护。发行渠道提供的 SHA-256 校验文件可用于核对下载内容。 [当前源码的制品](../../README.md#run-the-workbench)

```bash
./devdesk-host --data /path/to/new-dataset --web-dir /path/to/devdesk-core-web-0.6.0
```

也可把仓库中的 `scripts/dev/start-devdesk.sh` 放在已解包的 Host 旁，运行 `./start-devdesk.sh --web-dir ./devdesk-core-web-0.6.0.tar.gz`。脚本在启动时临时解压 Web Core，Host 退出后清理。源码开发入口 `scripts/dev/dev.sh` 也接受相同的 `--web-dir` 参数，指定预构建 Web Core 时跳过前端构建。

在 macOS 上，把 `scripts/dev/start-devdesk.command` 也放在同一目录，便可在 Finder 双击它启动 Host。启动器使用同目录的 `data` 和 `devdesk-core-web-0.6.0.tar.gz`，等工作台就绪后在默认浏览器打开 `http://127.0.0.1:4317`。同一数据目录的 Host 已在该端口运行时，双击会直接打开工作台。

空领域工作台提供管理员讨论、流程与规范、角色与代理、基础组件、历史记录和设置。可从「流程与规范」运行内置基础测试。领域管理支持批量导入 ZIP，激活、卸载和删除分别操作。卸载保留安装包，删除保留项目数据。切换更新所有客户端的活动代次，并检查在途工作流和待核对的仓库操作。同一领域的不同版本共享项目目录和历史，打开同一 GitHub 仓库及主分支会复用已有项目。激活带处理器的包之前，在 Host 的 Docker Engine 准备 `GET /capabilities` 中的 `worker.image`。 [领域开发者上手指南](../onboard/README.md#用本地-host-安装和验证)

打开数据集时，如果原活动领域设置的数据目录找不到，Host 会进入空领域。可以在「领域管理」导入并激活该包，再到领域工作台的「设置 → 数据与运行」指定并验证可用目录。若原项目数据库已移到所选目录，Host 会核对项目 ID 和仓库归属，修复当前 Git 工作树路径，并按原项目 ID 打开。保留原项目数据库的目录继续承担该项目的存储。

```bash
docker pull node@sha256:4660b1ca8b28d6d1906fd644abe34b2ed81d15434d26d845ef0aced307cf4b6f
```

| 工件 | 合同和兼容性 |
| --- | --- |
| Core Host 0.6.0 | JSON-RPC 2.0、领域协议 2、领域包清单格式 2。`GET /capabilities` 发布能力目录，安装时协商 Host 版本、平台处理器、扩展组与 RPC；只接受格式 2 的包。接入 Codex、DSH、Pi、OpenCode、mcode 与 ZCode（本机源码配方）。数据库基线为 global 25 / project 64 |
| Web Core 0.6.0 | 呈现目标为 `web.react`、Web SDK 主版本 1，使用组件套件时声明 `kit`（`0.6`）。只加载 `sdk` 与自身一致、`kit` 与自身版本一致的目标。提供共享 React 实例、组件、布局、项目 RPC 和事件作用域。模块从 `/assets/devdesk-ui.mjs` 与 `/assets/devdesk-kit.mjs` 获取运行时，类型声明和 JSON Schema 随 `@devdesk/domain-sdk` 发布 |
| 领域 SDK 0.6.0 | `devdesk-domain`、Schema、Host 能力快照、处理器引导、Web 类型和构建配置。见[内核 SDK 契约](kernel-sdk.md) |
| 软件开发 ZIP | 清单格式 2，依赖 `engineering.git/1` 与 `engineering.tests/1`。声明 Feature、Task、仓库对象和交付工作流。版本见[软件开发清单](../../plugins/software-development/domain.json) |
| 电商出库 ZIP | 清单格式 2，仅依赖通用内核能力。提供下单、库房操作和物流配送三个工作流。版本见[电商出库清单](../../plugins/ecommerce-outbound/domain.json) |

Host 可以独立服务 API 客户端。搭建领域 Web 工作台时再部署 Web Core 和所选 ZIP。开发者使用领域 SDK 制品构建 ZIP。 [制品依赖图](domain-packages.md#构建与运行依赖) · [电商出库流程](ecommerce-outbound.md)

非浏览器客户端先调用 `POST /session` 建立 Host 会话，随后从 `query.domain.active` 读取活动代次和贡献目录，并监听 `GET /domain-events`。项目事件流和已有项目 RPC 携带 `project_id` 及 `domain_epoch`。声明 `projection: true` 的贡献用 `query.domain.contribution` 读取，其他贡献的包处理器沿用 `query.domain.invoke`。

```json
{
  "jsonrpc": "2.0",
  "id": 1,
  "method": "query.domain.contribution",
  "params": {
    "epoch": 4,
    "contribution": "software-development.branches",
    "input": {
      "project_id": "b510137f-93ce-48d4-927e-d069e39a6701",
      "types": ["software-development.feature:1"],
      "limit": 50
    }
  }
}
```

请求示例中的代次和项目来自当前活动目录和项目数据。前端可选择适合自身平台的呈现绑定并使用同一贡献目录及 RPC。激活包的 Web 插件与 Web Core 共享当前浏览器会话和 DOM。

## 数据与退出

Core 使用父目录下的 `core/`，领域默认使用同一父目录下以领域 ID 命名的子目录。Core 数据目录只能由一个 Host 管理。旧版平铺目录应单独归档，启动时使用新的数据父目录。生产数据标记为 `devdesk-profile-runtime-v2`，全局布局为 `single-host-domain-packages-v1`，数据库基线为 global 25 / project 64。切换到 0.6 前，归档 v63 及更旧的项目库和全局讨论库，使用空路径初始化新数据集。兼容的 v64 数据集若仍使用 global 24，可单独离线升级全局库。

停止该数据集的 Host 后，可以执行显式维护命令。`--data` 仍指向父目录。

```sh
devdesk-host storage upgrade-global --data /path/to/data
devdesk-host storage compact --data /path/to/data --project <project-id>
devdesk-host storage archive --data /path/to/data --project <project-id>
devdesk-host storage archive-feature --data /path/to/data --project <project-id>
devdesk-host storage split-feature --data /path/to/data --project <project-id> --feature <feature-id>
devdesk-host storage rebuild-workflow-display --data /path/to/data --project <project-id>
```

全局升级命令持有数据集独占锁，先在数据集外备份 global 24，再升级安装表并保留已有安装。输出包含源版本、目标版本、安装行数与备份路径。

全局讨论库使用项目参数 `00000000-0000-4000-8000-000000000000`。`storage compact` 将仍被引用的对象合并，核验每条索引对应的正文后清理散文件。备份项目时一起保存项目库、`artifacts/`、`payloads/` 和 `history/`。

项目 Host 按 Feature 工作流树自动封包。封包等待对应流程、主管、会话写权和待处理操作结束。仍能原地重试的失败流程继续保有运行状态。同项目的其他 Feature 可继续运行。项目库持有项目配置、Feature 目录和归档定位索引，以及仍在运行的记录。已封包的工作流、会话、交付、资源版本和可明确归属的命令回执由包内数据库提供。Host 核验包成员与项目库记录后清退原记录，并回收可用页。

`storage archive` 适用于已经停止、无在途工作和容器的项目。它将封存产物和仍被引用的正文写入按对象独立读取的压缩包，校验正文后回收散文件。产物 ID、SHA-256 和下载链接保持原样。已消费的原生观察正文可外置到同一存储。已封存协议、写权已撤销且无额外工作文件的终态正式会话可清退原生目录，后续工作从旧记录开启后继会话。请用支持压缩包的 Host 打开归档后的项目。回到旧版时恢复归档前配套的项目数据库及文件。

每个已归档 Feature 使用一个 `features/<feature-id>.pack`。包内包含 `feature.sqlite3`、带成员摘要的 `feature.json`、正文和具有明确归属的执行资料。多个包能独立存在。工作台按原 ID 和顺序读取材料、会话和原文件，读缓存可从已核验的包重建。永久删除 Feature 会先退役该包的项目索引，再删除包文件。仍被在线记录使用的旧共享正文会在删除前保留。

进入已归档 Feature 时，Host 在后台预取项目 `cache/<feature-id>/` 的 SQLite 读缓存。执行目录、交付定位、计划步骤和聊天分页使用对应索引，已读取的原文件与正文按 SHA-256 缓存在同一目录。当前 Feature 的详情按工作归属和记录身份定位，仅在读取对应的历史记录时使用归档缓存。Host 按最后访问时间回收超过七天的缓存。删除缓存后，首次读取可以从项目数据库与 Feature 包重建。

归档时按 Git 操作身份和工作归属收录 `execution/git-operations` 中的日志，摘要核对后清退原件。Git 工作树仅在执行期间使用。已归档 Feature 的检出目录在工作树干净且同一提交仍能从项目仓库分支恢复时清退。仍在运行、含未提交改动或无法核对分支的检出目录保留。

已有旧格式 Feature 包的项目可停机运行 `storage split-feature`，为原包补齐旧回执和版本索引并清退项目库中的副本。旧存储中只有一个已终止 Feature 且现有会话均可归属时，可以先用 `storage archive-feature` 发布，读回确认后带 `--retire-sources` 运行以清退旧包外文件及干净的 Git 检出目录。使用旧版 Host 时需要恢复归档前的项目数据。

在仓库根目录可以用 `python3 tests/live/export_evidence.py --data /path/to/data --project <project-id> --output /tmp/devdesk-evidence` 导出并核验项目及各 Feature 包已登记的产物。输出目录应尚未存在。新写入和导出的对应目录统一使用 `protocols/`、`conversations/` 和 `deliveries/`。`MANIFEST.json` 的 `artifact_path_aliases` 提供旧路径到导出路径的映射。导出器按产物的 SHA-256 校验字节内容。

导出目录的 `project.sqlite3` 是工程库的同一时点快照。`project-records.json` 将快照表展开供阅览。完整恢复需要同时保存项目目录内的 `features/`、Git 仓库和当时仍在使用的项目运行文件。

流程展示回填使用固定的项目事件位置，从已提交的流程实例和步骤版本批量恢复展示表。回填事务提交前核对数量及精确引用，支持 v64。

遇到不兼容错误时保留原数据。验证新版本请使用独立空目录，不以清空旧目录作为恢复步骤。切换数据目录需退出后重新启动。

退出可用工作台设置或 Ctrl+C。Host 停止新的调度工作，并核对它管理的 worker 是否停止。关闭浏览器、切换项目或退出 Host 都不会回滚已经发生的 Git/远端操作；重开后系统会核对未确认的执行。

## 模型与运行准备

1. 在工作台设置中选择「默认 Agent Harness」，用「准备所选 Harness 执行镜像」检查默认配方。自定义 Harness 修订可在基础组件中单独准备。首次分配任务或开始讨论可自动准备相应镜像。
2. 在模型服务商设置中按 Harness 配置凭据及服务地址。Codex 使用官方 OAuth，Ollama 默认免密。ZCode 使用智谱编程订阅，MiniMax Code 使用 MiniMax M Plan。编辑 Model 时，选定智谱、MiniMax 或 DeepSeek 后会读取本机 DSH 的模型目录。保存的 Model 按供应商和模型 ID 共享，各 Harness 使用自己的连接和凭据。
3. 为项目的 Role 选择引用相应 Model 和 Harness 的 Agent，核对 Sandbox 和两层权限绑定。准备成功后，先运行一个角色讨论，再用实际步骤核对已授权工具及回执。
4. 使用 Agent 调度时，为根经理选择支持编排的 Agent。Software Development 的项目设置使用 Engineering Standard，并按岗位配置 Agent。 [岗位与 Agent](engineering-delivery.md#岗位与-agent)

OpenCode、mcode 和 ZCode 使用本地 Docker daemon 访问宿主 MCP 桥。首次准备 ZCode 时，Host 下载固定的官方源码归档，校验摘要并在本机 Docker 内构建 CLI。镜像构建和导出共用 40 分钟上限。发布 Host 提供可验证的配方，后续可复用已核验的本地镜像。 [Harness 与出厂模型连接](reference/integrations.md#harness-与模型服务) · [配方与协议检查](../crates/devdesk-adapters/runtime-preparation.md)

Ollama 可填写本机服务根地址。容器必须实际访问到该服务；Linux 的 host-gateway 不会自动开放只监听 loopback 的进程。更改地址后保存并采用新的 Model/Agent 组合，原会话继续使用原连接。

## 系统凭据

macOS 由签名后的 `devdesk-host` 直接访问钥匙串。旧版创建的条目可以继续使用。若 macOS 要求确认新的访问者，可在模型服务商设置中执行钥匙串授权。GitHub 和其他集成的显式授权命令见 [Host 签名与钥匙串](../crates/devdesk-adapters/signing-and-keychain.md)。

Linux 需要 `secret-tool` 和已解锁的 Secret Service/D-Bus 会话，例如 libsecret-tools 与 GNOME Keyring。不降级为明文 API key 文件。Codex OAuth 使用数据集私有认证文件，Ollama 默认免密。

本地测试用 `scripts/dev/dev.sh` 启动时会读取仓库根目录权限为 `600` 的 `.env`。调试构建也可用 `DEVDESK_ENV_FILE` 明确指定路径。GitHub 识别 `GITHUB_TOKEN` 和 `GITHUB_ACCESS_TOKEN`。内置的固定端点模型可使用各 Harness 声明的密钥名，也支持共用的 `MINIMAX_API_KEY`、`DEEPSEEK_API_KEY` 与 `GLM_API_KEY`。键名中的连字符可替代下划线。Host 按已配置的服务端点使用对应密钥。

发行构建不含 `.env` 加载功能，发行归档也不含本地 `.env`。请在发行版的设置页面配置 GitHub 连接和模型服务商凭据，由系统凭据库保存。

发行版在开始调度前验证已配置的 GitHub Token，并检查已保存的模型凭据。需要钥匙串确认时会在前台请求授权。首次可在设置页录入凭据。重新启动时如果校验失败，发行版会在终端报告原因，并保留设置页供用户更新凭据。开发脚本完成签名后传入 `--prepare-credentials`。启用此选项时，Host 也会验证 GitHub CLI 登录作为无 Token 时的凭据来源，任何预检失败都会在监听端口前结束启动。如果认证在克隆开始前失败，更新凭据后可在原项目中点击“核对并重试原操作”。

仓库接入期间可以继续保存项目配置。Host 核对仓库、主干和工作区绑定，并将已经保存的 Git 回执应用到最新项目修订。Git clone 已结束且未创建目标仓库时，可以通过「核对并重试原操作」继续同一次接入。旧记录中因项目修订冲突而挂起的接入会重新核对这些条件，复用原回执。

## Linux 权限策略

Host 内置权限运行资产。使用受限嵌套权限且启用 AppArmor 时，在 Docker 宿主上审阅、检查并安装内置专用策略。

```bash
./devdesk-host sandbox-policy --print
./devdesk-host sandbox-policy --check
sudo ./devdesk-host sandbox-policy --install
```

安装器只加载 DevDesk 专用策略，Host 会校验资产和权限。默认全权限绑定不要求该嵌套策略。缺少必需后端时应修复环境或明确选择适合的权限配置，不能把启动失败视为已隔离运行。

## 远程连接

默认只监听 loopback。远程监听前设置 `DEVDESK_ACCESS_TOKEN`，要求 32–512 个非空白 ASCII 字符，再运行：

```bash
./devdesk-host --host 192.168.1.10 --port 4317 --data "/完整路径/DevDesk 数据" \
  --web-dir ./devdesk-core-web-0.6.0
```

客户端通过“连接内核”探测并打开目标工作台，输入同一连接密钥。数据、Docker、Git 和凭据均位于目标 Host 机器。

反向代理提供 HTTPS 时配置 `--public-url https://desk.example`，并传递匹配的 Host/Origin。监听 `0.0.0.0` 或 `::` 必须指定公开地址。明文 HTTP 只用于可信网络或隧道。

## 按症状排查

| 症状 | 优先检查 |
|---|---|
| 数据集被占用 | 是否已有 Host 使用相同目录，避免并行启动 |
| Host 提示等待 Docker | 启动 Docker Desktop 或 Docker 服务。Host 会自动复查原容器，Docker 恢复后继续调度 |
| 安装或容器启动失败 | Docker 是否运行、挂载是否允许、镜像及权限策略是否可用 |
| ZCode 首次准备超时 | 检查 Docker 磁盘、源码和依赖访问、原准备状态。核对原操作后用同一配方重试，可复用已有构建缓存 |
| 模型连接失败 | 所选配置版本、系统凭据授权、容器网络及服务地址 |
| 旧讨论在权限更新后无法继续 | 保留原会话，核对当前 Profile 和 Binding，并按提示建立继承上下文的后继会话 |
| GitHub 仓库接入失败 | 设置中的 GitHub 连接状态、目标仓库权限和网络 |
| 步骤等待而无进展 | 是等待输入、等待人工确认、预算阻止，还是外部结果待核对 |
| 远程工作台拒绝连接 | 连接密钥、公开地址与 Host/Origin 是否匹配 |

记录对应项目、执行、会话和错误信息后再处理。不要用反复创建新执行或删除数据掩盖原故障。

设计与开发入口收录在[仓库文档索引](../README.md)。
