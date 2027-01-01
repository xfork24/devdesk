# 运行环境准备与验证

本页说明如何把选定的 Harness 与 Sandbox 配方变成已验证的本地镜像、依赖缓存与模型服务连接。准备在会话执行前显式触发，读取安装列表不会下载、登录或构建镜像。

## 1. 模块职责划分

| 模块 | 核心职责 |
|---|---|
| [runtime_preparation.rs](../../../crates/adapters/src/runtime/runtime_preparation.rs) | `default_execution_recipe` 与 `prepare_execution_recipe`：验证配方摘要、持久化准备进度、检查 Linux Docker Engine 并复用或构建镜像 |
| [runtime_images.rs](../../../crates/adapters/src/runtime/runtime_images.rs) | 按精确配方摘要协调镜像拉取、受管构建与复用。显示版本相同的不同来源也要校验摘要 |
| [runtime_registry.rs](../../../crates/adapters/src/runtime/runtime_registry.rs) | 登记实际安装记录及其协议验证状态 |
| [runtime_verification.rs](../../../crates/adapters/src/runtime/runtime_verification.rs) | 对已构建镜像执行离线、无模型凭据的协议探针（Pi `get_state`、OpenCode/mcode/ZCode ACP v1 握手、Claude Code `initialize` 与模型目录等） |
| [session_resources.rs](../../../crates/adapters/src/conversation/session_resources.rs) | `SessionResourceAdapter`（实现 `ports::SessionResources`）与 `RuntimePreparation`，在会话装配期核对安装、权限与凭据引用 |
| [model_providers.rs](../../../crates/adapters/src/integrations/model_providers.rs) | 解析模型服务连接、路由与凭据引用并生成供应商运行 Profile |
| [runtime/dsh-model-catalog.mjs](../../../crates/adapters/runtime/dsh-model-catalog.mjs) | DSH 运行时模型目录拉取插件，通过 `DEVDESK_CATALOG_ROUTE` 查询，上限 256 条 |

## 2. 7 种 Harness 配方准备要点

- **Codex / DSH**：DSH 在受限 Profile 下通过宿主机准备的包装器（`permissions/backends/dsh/bwrap-runner.sh`）落实文件系统与状态目录边界；Codex 本机认证由 [codex_auth.rs](../../../crates/adapters/src/runtime/codex_auth.rs) 管理。
- **Pi**：登记所选 Harness 修订的物化回执，并用无凭据断网 `get_state` 探针核对 RPC 会话身份。
- **OpenCode / mcode**：OpenCode 按目标架构校验固定版本的 Linux 归档。mcode 固定 npm 工具链版本，只允许白名单中的安装脚本。两者都经离线 ACP v1 探针验收。
- **ZCode**：固定源码提交与归档 SHA-256，在受管 Docker 中构建，完成后经容器内协议桥执行断网探针。构建超时后先核对原准备记录再以相同配方重试。
- **Claude Code**：固定 npm 工具链与包版本，只允许白名单中的安装脚本。断网探针核对 `initialize` 与自带的模型目录。登录使用同一镜像，由 [claude_auth.rs](../../../crates/adapters/src/runtime/claude_auth.rs) 管理。

## 3. 运行时依赖缓存与目录布局

- **容器内工作目录与运行时目录**：源码挂载于 `/work`。运行时依赖通过 Docker bind volume 挂载到 `/tmp/devdesk-runtime`（环境变量 `DEVDESK_RUNTIME_DIR`），避开普通 `/tmp` 的容量与 `noexec` 限制。
- **依赖缓存**：Harness 的可写依赖缓存按数据集、项目或全局讨论、用途及固定镜像隔离。每次 Tests 使用可回收的运行级目录。Host 在确认执行根没有存活容器后清理超过 30 天未使用的 Harness 缓存。测试清理随操作回执回收目录。
- **预制共享缓存**：由受信流程生成目录及 `manifest.json`（每个对象包含 `path`、`sha256`，可选 `executable`）。通过独立可信渠道取得清单的 SHA-256，为 Host 设置 `DEVDESK_PREPARED_DEPENDENCY_CACHE` 与 `DEVDESK_PREPARED_DEPENDENCY_CACHE_SHA256`。Host 验证并原子导入清单对象，在容器内通过 `DEVDESK_PREPARED_CACHE_DIR` 提供只读目录。超过 30 天未使用的已导入清单随依赖缓存一起清理，需要时从来源目录重新导入。旧 `shared-cache/runtime` 目录保留为旧资产，验证并显式纳入清单后才能作为新缓存来源。
- **会话私有状态与回收**：会话私有依赖、线程、权限与日志位于各自的 `state/runtime`。worker 释放并完成原始日志封存（校验 SHA-256）后回收临时目录与只读工作区导出，历史日志从封存产物读取。

### Rust 离线依赖

带 Rust 的沙箱只能使用预制共享缓存里的 crate。`scripts/dev/prepare-cargo-cache.py` 按项目的 `Cargo.lock` 准备它们，逐个核对锁文件中的校验和，最后一行输出清单的 SHA-256：

```bash
python3 scripts/dev/prepare-cargo-cache.py /绝对路径/prepared path/to/Cargo.lock
```

可以再用沙箱镜像把这些 crate 编译一次，后续测试从编译结果开始，不再各自从头编译：

```bash
python3 scripts/dev/prepare-cargo-cache.py /绝对路径/prepared --compile 镜像 项目目录 test --workspace
```

- 编译时只能看到项目的 `Cargo.toml` 和 `Cargo.lock`，源码全部换成空文件，项目自己的编译结果在保存前删除。测试容器只读挂载保存的结果，再解压到本次运行的目录，因此一次运行不能影响另一次。
- 依赖的版本、feature 或编译参数不同时，Cargo 自动重新编译有差异的部分。
- 依赖变化后重新执行以上命令，用新的摘要设置 `DEVDESK_PREPARED_DEPENDENCY_CACHE_SHA256` 并重启 Host。缺少 crate 时，测试以环境错误结束，并列出缺少的名称和版本。
- 只支持来自 crates.io 的依赖。

### Python 离线依赖

断网的沙箱安装不了 `requirements.txt` 里的包。同一个脚本按带哈希的清单下载 wheel，放进预制共享缓存的 `pip/`：

```bash
python3 scripts/dev/prepare-cargo-cache.py /绝对路径/prepared --wheels 镜像 path/to/requirements.txt
```

- wheel 按沙箱镜像里的 Python 版本和平台选择，逐个核对清单中的哈希。不接受源码包，准备时也不执行包里的任何代码。
- 缓存里有 `pip/` 时，Host 为容器设置 `PIP_FIND_LINKS`，断网的容器另设 `PIP_NO_INDEX=1`，因此 `pip install --require-hashes -r requirements.txt` 不需要额外参数。
- 重新执行时替换整个 `pip/`，要一次列出全部清单。之后同样更新 `DEVDESK_PREPARED_DEPENDENCY_CACHE_SHA256` 并重启 Host。

相关验证：[runtime_resources.rs](../../../crates/adapters/tests/runtime_resources.rs)、[runtime_registry.rs](../../../crates/adapters/tests/runtime_registry.rs)、[model_providers.rs](../../../crates/adapters/tests/model_providers.rs) 与 `tests/entrypoints/runtime_preparation.py`。
