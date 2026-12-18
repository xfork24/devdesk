# 运行时与 Host 信任边界验收

验收日期为 2026-12-11。实现位于 `codex/runtime-trust`，基线为 `8b16f504`。验证使用空白数据集、临时引导凭证和合成模型服务。日志和构建制品位于工作树下被 Git 忽略的 `target/runtime-trust-evidence/`。

macOS arm64 Docker Desktop 与 Linux arm64 VM 中适用的计划场景通过。两个平台的最终 release Host 均重新通过鉴权和实际人工门禁，macOS 压缩包通过 SHA-256 校验。实机待验项见「环境覆盖」。

## 实施结果

| 范围 | 实现 |
|---|---|
| 控制面 | 本地私有引导文件和配置令牌共用会话交换。页面 GET 无签发权限。Host 登记会话并支持撤销、重启失效和失败预算。配置、凭据、初始化和停机等高权限操作从会话确认操作员身份。 |
| 人工来源 | iframe 能力单独校验，签署和高权限变更由工作台向操作员展示确切请求。新决定保留操作员标识与来源。旧记录结构、幂等键和确切输入检查仍可用。 |
| 运行缓存 | Harness 按数据集、项目或全局讨论、用途和固定镜像隔离。Tests 使用运行级目录。制备对象根据获准清单核验后发布，只读挂载。旧共享目录保留。 |
| 外层网络与 Web | 受管运行容器采用隔离网络，转发只开放已登记的模型、工具桥及安装端点。核对 DNS、TLS 服务名与私有 HTTP 重定向。Web Core 连接限于同源。内核发现使用独立的无凭据探测页，领域 iframe 保留单独 CSP。 |
| DSH | 新 Harness 修订为 `builtin-harness-dsh-multi-provider:3`，新模型目录为 `builtin-model-catalog-dsh:2`。Host 和构建配方使用同一受版本控制的资产。旧修订保留供历史核对。缺少冻结权限的运行仍明确拒绝。 |

## 已核对的制品和场景

- Web Core 与两个领域包完成构建。通过 TypeScript、Web 边界、出厂配置引用索引、文档与权限资产检查。
- macOS arm64 的版本 0.6.0 release Host 通过 `runtime_trust_contract.py`。覆盖匿名读写阻断、只读客户端、操作员初始化、设置写入及回放、凭证及人工操作的入口分离、会话撤销、重启失效、来源失败预算和 CSP。
- 同一 macOS 制品通过 `lifecycle_contract.py`，100 个并发初始化请求只有一个成功，另 99 个命中修订冲突。断开连接的提交仍完成，旧实例前置条件被拒绝。该结果用于生命周期验收。
- Docker Desktop 29.10.1 的隔离网桥探针中，已登记的私有 HTTP 请求获得正确响应，未登记监听端口、跨源重定向和未知外部端点被拒绝。路由单元用例验证控制面监听地址、Docker 主机别名和公网源均不能登记为出站。TLS 证书仍由客户端校验，不同的 TLS 服务名被拒绝。Chromium 的分离 CSP 探针验证了主页面无法跨源连接，隔离探测页可以获取第二个源的内核发现响应。
- DSH v3 配方摘要为 `e846ac4384cb5cf317858c5a89802581dcc9be41ec1363bb086a88598ae76562`。Linux arm64 镜像 ID 为 `sha256:53d1739f39f312f1edfec053a7e2864f5af6ab25f5ef1033224c378470fc7b1b`。镜像内的策略与 runner SHA-256 分别为 `e3e4e2d15a7d12597fb83dc81f4a307430424fdbdd0a109dd91a2d9dd8833e1e` 和 `d12f974941c68bf607cd4488f0bfe48c05b7f438611a6d43313c67514c8c2c12`，均与仓库资产相符。

- 同一 macOS release Host 通过完整 HTTP 入口、数据集升级、模板重置、运行时准备与 SSE 尾随脚本。SSE 验证 100 个 HTTP 订阅者与 520 次突发提交。4 个 Chromium 连接场景与 1 个隔离页面权限场景通过。停机后切换内核复验覆盖已加载的隔离探测页。
- 完成两项目、两种用途和两个镜像的六个 Docker 缓存场景。只读制备对象可见且不能修改，运行级 Tests 缓存不继承 Harness 和上一次 Tests 的标记。旧缓存覆盖变量下的留存文件完整。清理测试回收超过 30 天的写缓存，并保留已发布对象与旧目录。实际 Docker 容器所有权、幂等停止和清理检查通过。Harness 冷样本耗时 6.9、18.5、10.9 秒，热样本 12.4 秒，两次 Tests 样本 9.8、6.4 秒。耗时包含容器准备、启动和观察，当时有并行构建。
- Linux arm64 的 release Host 在 Docker Desktop Linux VM 内通过相同的 `runtime_trust_contract.py` 与 `lifecycle_contract.py`。100 次并发初始化中 1 次成功、99 次修订冲突。
- macOS 与 Linux release Host 均使用实际 OpenCode 镜像验证了模型响应、MCP 上下文工具回执、只读文件边界、Host 重启后续聊和取消。Linux release Host 还完成两步项目工作流与绑定的私有 HTTP 工具调用，并验证未绑定工具未进入模型清单。复验包含启动时短暂等待原生模型目录，以及 Linux MCP 代理使用实际网桥监听地址并保留原始 HTTP authority。

- SDK CLI 使用本机私有引导文件完成合成签名包的 Host 权限审阅。独立 Docker 权限用例使用固定 Codex 与 DSH v3 镜像，核对了原生文件边界与工具网络开关。
- DSH v3 正式镜像在 `--network=none` 的本地模型夹具中完成四类模型协议场景，均消费原生工具结果并恢复原生会话。macOS release Host 登记了确切 DSH v3 镜像，全局讨论通过上下文工具回执、原生只读写入拒绝、协调目录隐藏、取消以及 Host 重启后的原生会话恢复。独立项目完成了两步 DSH 工作流和绑定的 HTTP 工具调用，留存真实回执及模型工具清单。未绑定工具从清单中排除。
- Linux VM 的独立桥接探针通过，确认 MCP 原始 HTTP authority 与实际网桥拨号地址能同时保留。
- 两个平台的 release Host 均通过实际人工门禁。只读客户端与无效 iframe 租约提交同一有效请求时被拒绝，操作员批准后读取到确切结果的签署回执，重放获得相同结果。Rust 流程测试另行校验领域 iframe 主体不能签署、操作员拒绝决定送达，封存凭据保留历史 `human` 结构并记录稳定标识和来源。
- 使用固定镜像实际运行离线 Tests，覆盖预期 Red、Green、环境故障、超时回执、停止和清理。
- 使用固定 Codex 镜像运行独立 HTTP 工具验证。已绑定的私有服务真实返回约定结果，重复命令复用结果。缺少私有网络授权的调用返回 `endpoint_denied` 并记录 `not_applied`，服务端没有收到该请求。
- 使用同一固定镜像验证 MCP 服务的两个协议版本、Streamable HTTP 和 stdio。发现、调用和描述符变化拒绝均通过。
- 软件开发领域包 `0.6.51` 的当前 48 个 DSH Capability 和 42 个对应 Agent 以新修订接入 DSH v3。前一版源文件按原字节保存在 `catalog-history/software-development-12/`，当前 ZIP 保持 428 个文件。实际 Host 先安装 `0.6.50`，再激活 `0.6.51`，核对同一项目仍可读取历史确切引用，且新默认架构师解析到带活动 Permission Binding 的 DSH v3。两个浏览器配置用例与新制品的 SHA-256 校验均通过。

## 全仓 Rust 回归

最终 Cargo 清单包含 63 个测试目标。默认执行的 929 项全部通过，无未解决失败，另有 41 项默认忽略。工程工作流 127 项与编排 96 项均通过，最终源码的 6 个文档测试目标执行成功。Docker HTTP 和 MCP 两项默认忽略用例也已单独运行并通过。

- 合并首轮、续跑与针对性复跑的结果，按最终编译产物的目标和确切测试名逐项核对。最终清单无遗漏，核对结果见 `rust-workspace-audit-final.json`。
- 首轮发现独立 Permission schema 与 RPC schema 因一条新增说明而漂移。将说明保留在部署文档，两份定义恢复一致性，契约测试复跑通过。
- 续跑的 SDK WASM 测试在默认 Python 中缺少 `jsonschema`，改用已安装 `jsonschema 4.26.0` 的虚拟环境后通过。100 并发读用例曾出现一次连接池等待超时，独立复测两次均通过。
- Host 模板重置测试发现默认架构师仍引用 DSH v2。发布软件开发目录新修订并更新领域包测试制品后，Host 单元测试 94 项、Adapters 单元测试 158 项和项目测试配置 5 项复跑全过。工具集成 37 项也已在最终运行时源码上复跑通过。

## 环境覆盖

- Linux VM 的 Docker 安全选项为 seccomp 和 cgroupns。独立 Linux 宿主上启用 AppArmor 的 DSH 嵌套隔离场景待实机验收。
- 当前未连接 Windows Docker Desktop，尚无 Windows 实机证据。
- 模型使用合成端点。正式云端凭据、生产数据及业务历史未纳入本次验证。

## 运行记录

```sh
./scripts/release/package.sh host
cargo check --workspace --all-targets --locked
cargo test --workspace --locked
cargo test --workspace --locked --no-run --message-format=json
cargo test --workspace --locked --doc
python3 plugins/software-development/build.py --runtime-only tests/fixtures/domain-packages/software-development-current.zip
./scripts/release/package.sh software-development
python3 tests/entrypoints/runtime_trust_contract.py target/release/devdesk-host web/dist/core
python3 tests/entrypoints/lifecycle_contract.py target/release/devdesk-host
python3 tests/entrypoints/http_contract.py target/release/devdesk-host
python3 tests/entrypoints/pi_harness.py --provider dsh --phase all --wait-seconds 240 --binary target/release/devdesk-host --reports target/runtime-trust-evidence/dsh-repeat
DEVDESK_E2E_PROFILE=release npm --prefix web run test:e2e -- tests/browser/kernel/kernel-connection.spec.ts
cargo test --locked -p devdesk-adapters --test docker_resources runtime_cache_separates_projects_images_and_test_runs -- --ignored --nocapture
cargo test --locked -p devdesk-engineering-adapters --features test-fixtures --test command_tests actual_node_red_green_environment_failure_and_stopped_receipts -- --ignored --nocapture
```
