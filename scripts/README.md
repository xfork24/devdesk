# 操作脚本索引

从仓库根目录使用以下入口。脚本按自身位置定位仓库。

| 目录 | 入口 | 用途 |
|---|---|---|
| `dev/` | [compose.yaml](dev/compose.yaml) | [本地联调的 PostgreSQL 与 MinIO](../docs/runtime/deployment.md#本地联调与临时容器) |
| `domain/` | [docker_resources.py](domain/docker_resources.py) | 列出 Docker 资源，按单次运行的登记记录核实和回收中断的临时容器及其测试卷 |
| `dev/` | `build.sh` | 安装前端依赖、校验权限资产、构建 Web 和 release Host，并在 macOS 上签名 |
| `dev/` | `dev.sh` | 构建 Web 和 debug Host、签名并启动；macOS 从独立签名副本运行，参数传给 Host |
| `dev/` | `run-host.py` | 启动已构建的 Host。macOS 按数据目录复用固定的私有签名副本，使用锁和原子更新保护运行中的进程 |
| `dev/` | `start-devdesk.sh`、`start-devdesk.command` | 启动已构建的 Host，可在启动时解压 Web Core 压缩包。`.command` 供 macOS Finder 双击使用 |
| `dev/` | `prepare-cargo-cache.py` | 按 `Cargo.lock` 为断网的沙箱准备 crate，可选用沙箱镜像预先编译；`--wheels` 按带哈希的 `requirements.txt` 准备 Python wheel，用法见[运行环境准备与验证](../docs/crates/devdesk-adapters/runtime-preparation.md#rust-离线依赖) |
| `domain/` | `list-services.py` | 只读列出运行中 Host 每个已启用领域的服务：包版本、内部/外部、模式、依赖（`--deps`）、委托入口、操作和绑定项目（标出试点与仍在旧包的项目）；`--port`、`--domain`、`--internal`/`--external`、`--json` |
| `domain/` | `ops.py` | 生产集群：读取健康和请求摘要，暂停或恢复受理 |
| `domain/` | `policy.py` | 生产集群：查看和在线修改并发、配额、令牌、发布公钥和审批人 |
| `domain/` | `catalog.py` | 生产集群：切换前只读比较两份 Control 配置 |
| `domain/` | `sync_evidence.py` | 生产集群：按游标增量同步获准的改进证据 |
| `domain/` | `recovery_inventory.py`、`handover.py` | 数据库换主：核对对象与包，执行五阶段交接 |
| `domain/` | `retention.py` | 生产集群：只读审计已清理的历史，核对声明链、签名和归档 |
| `domain/` | `agent_bridge.py` | 生产 Agent 岗位的执行端示例 |
| `domain/deploy/` | `install.sh`、`check-node.py`、systemd 单元、`image/Dockerfile`、`agent-image/Dockerfile`、`haproxy.cfg` | 在 Linux 上安装生产角色、检查本机缺项、构建容器镜像。用法见[部署](../docs/runtime/deployment.md#在-linux-上安装) |
| `quality/` | `run.py` 等 | 变更影响、依赖、覆盖率和实现规模的度量脚本 |
| `storage/` | `export-legacy.py` | [旧版数据只读导出](../docs/design/data-and-recovery.md#旧版只读导出) |
| `check/` | `check.sh` | 默认回归：权限资产、Web、Rust、HTTP、运行环境准备、debug/release Chromium |
| `check/` | `check-live.sh` | 调用 `tests/live/check_live.py`，执行专用资源上的真实验收或已有证据复核 |
| `check/` | `check-architecture.sh` | 检查层依赖、domain 环境访问、出厂资产与业务接纳边界；内核生产代码不得引用领域包、出厂资源目录或已退役的出厂标识，已知例外须恰好覆盖剩余引用 |
| `check/` | `check-web-boundaries.mjs` | 检查 Web import 边界：Web Core 源码不得引用领域包，领域的 Web 源码不得引用 Web Core 源码；现有越界记录在 `web-boundaries.json`，新增即失败，消除后须同步删除记录 |
| `check/` | `check-style.sh` | 风格与构建门禁：rustfmt、clippy `-D warnings`、ESLint、TypeScript、Prettier 与 Web 构建；规范见 [Rust 规范](../docs/crates/standards/rust.md) 与 [Web 构建与规范](../docs/web/build-and-standards.md) |
| `check/` | `check-permissions.sh` | 校验权限预设、后端 manifest 与不可变文件摘要 |
| `check/` | `doctor.sh` | 检查宿主环境、Docker、GitHub CLI 和所选权限后端 |
| `check/` | `check-*.py`、`catalog-audit.py`、`configuration_usage.py`、`doctor.py` | 检查实现、默认岗位的选择、配置引用索引与宿主诊断 |
| `check/` | `measure-project-storage.py` | 测量项目数据库与内容归档 |
| `release/` | [platform-release.mjs](release/platform-release.md) | 按签名委托领取、核验和恢复平台发布动作 |
| `release/` | `catalog-cascade.py` | 某条目录记录出了新修订后，为所有引用旧修订的当前记录逐层生成新修订，更新清单和 `--update` 列出的文件；未发布的记录可 `--in-place` 原处更新；先用 `--dry-run` 预览 |
| `release/` | `catalog-prune.py` | 从领域包目录中删除没有任何引用的旧修订，连同正文文件和清单条目。每个记录的最新修订、服务和实体配置绑定的修订、`released-workflows.json` 中的流程及它们引用的记录都保留。数据集保留装过的全部修订，不受影响 |
| `release/` | `skill-blocks.py` | 把多个技能共用的文字（`skill-text/`）和[规则登记表](../schemas/service-acceptance-rules.json)里各岗位负责的验收规则写进两个包的当前技能；`--write` 重新生成，`--check` 核对区块没有过期、每条规则都在负责岗位的技能和自检里。`check/check-defaults.sh` 每次都核对，并检查技能里的计划骨架与默认流程的修订一致（`check/plan-skeletons.py`） |
| `release/` | `package.sh` | 按目标或用 `all` 一次生成 Host、Web Core、SDK 和内置插件的独立制品及 SHA-256 |
| `release/` | `sign-domains.sh` | 为已构建的领域 ZIP 签名 |
| `release/` | `package-source.sh`、`package-source.py` | 打包当前工作区源码与文件清单，排除运行数据和构建产物 |
| `platform/macos/` | `setup-macos-signing.sh` | 准备或导入 DevDesk 本地稳定签名身份 |
| `platform/macos/` | `sign-macos.sh` | 对 Host 应用配置好的签名身份 |
| `platform/linux/` | `install-linux-sandbox-policy.sh` | 检查或安装受限嵌套沙箱的命名 AppArmor 策略 |

完整检查前，在已激活的 Python 虚拟环境中执行 `python3 -m pip install -r scripts/check/requirements.txt`；MCP 浏览器验收需要 Docker，`prepare_browser_runtime.py` 从已选出厂源预热镜像构建缓存。

常用命令：

```bash
./scripts/dev/build.sh
./scripts/dev/dev.sh --data ./data --port 4317
./scripts/check/check.sh
./scripts/release/package.sh all
./scripts/release/package.sh host
./scripts/release/package.sh web
./scripts/release/package.sh sdk
./scripts/release/package.sh software-development
./scripts/release/package.sh pile-driving-report
./scripts/release/package.sh domain-onboarding
./scripts/release/package-source.sh
```

macOS 首次配置见 [Host 签名与钥匙串](../docs/crates/devdesk-adapters/signing-and-keychain.md)，软件交付验收见 [软件开发插件](../docs/plugins/software-development.md)，测试分层见 [测试索引](../tests/README.md)。旧版 `scripts/<文件名>.sh` 已移动到上表目录，历史执行报告保留当时的命令。

CI 的 Rust 测试经 `python3 scripts/check/cargo-test.py [cargo test 参数]` 执行：跑完全部套件，并把失败的测试名和断言写成 GitHub 注解，不登录也能看到失败原因。

文档检查：`python3 scripts/check/check-docs.py` 验证当前说明的本地链接和各 crate 的 `files.md` 索引，并核对配置字段表与 `runtime-deployment.schema.json`；修改该 Schema，或新增、删除、移动 crate 文件后运行 `python3 scripts/check/check-docs.py --write`。检查器回归为 `python3 tests/entrypoints/test_docs_checker.py`，已纳入 check.sh。原生配方导出由 `cargo run --quiet --locked -p devdesk-adapters --example export_runtime_recipes` 调用领域组合器，不复制另一份 Python 配方编译逻辑。

## 全量打包

`./scripts/release/package.sh all` 依次构建 Host、Web Core、SDK 和本仓的软件开发、领域接入两个领域包。打桩日报须显式执行 `./scripts/release/package.sh pile-driving-report`。独立日报仓库的本地根目录直接配置在[清单](release/domains.json)的 `path` 字段中（支持绝对路径或相对本仓根目录的路径，也可通过 `DEVDESK_REPORT_SOURCE` 临时覆盖）。SDK 默认使用本次构建的 Host 导出能力目录，显式设置的 `DEVDESK_SDK_HOST` 优先。`DEVDESK_HOST_BINARY` 指向已经为本平台构建好的 Host 时，`host` 目标不再编译，直接打包该文件。

制品、`.sha256` 及领域包的 `.zip.source.json` 来源回执默认写入 `dist/`。可用 `DEVDESK_RELEASE_OUT` 指定空目录，避免混入旧包。联合构建会核对完整清单，也可以单独执行 `python3 scripts/release/domains.py verify dist`。

`all --profile speed` 等选项只影响 Host。同一命令中重复指定的目标和配置只构建一次。

插件构建需要安装 `scripts/check/requirements.txt` 中的依赖。可通过 `DEVDESK_PYTHON` 指定解释器。未指定时使用已激活的虚拟环境，否则优先使用仓库的 `.venv/bin/python3`，最后使用系统的 `python3`。

## Host 打包选项

| 命令 | Rust 配置 | 制品名称 |
| --- | --- | --- |
| `./scripts/release/package.sh host` 或 `host --profile size` | 体积优化 `opt-level = "s"`、Thin LTO、移除符号表 | 标准名称 |
| `./scripts/release/package.sh host --profile speed` | `opt-level = 3`、Thin LTO、移除符号表 | 增加 `-speed` 后缀 |
| `./scripts/release/package.sh host --profile symbols` | 体积优化、Thin LTO、保留符号表 | 增加 `-symbols` 后缀 |

每种配置在 macOS 上构建完成后签名，并生成压缩包和 SHA-256 校验文件。`symbols` 保留函数符号，沿用 Release 的调试信息设置。
