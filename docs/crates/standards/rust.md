# Rust 开发规范

本仓库将格式与静态规则交给 `rustfmt`、`clippy` 与架构脚本自动守卫，代码审查重点放在分层边界、领域纯度、错误/副作用语义与并发一致性。工具链版本以 [rust-toolchain.toml](../../../rust-toolchain.toml) 为准。

## 1. 安全与格式基线

- **禁止 `unsafe`**：`devdesk-domain`、`devdesk-core` 与 `devdesk-host` 在 crate 根声明 `#![forbid(unsafe_code)]`；其余 crate 非必要平台 FFI 外同样不得引入 `unsafe`。
- **格式与 Lint**：遵循 `rustfmt` 默认风格与根目录 `Cargo.toml` 的 `[workspace.lints]`（`clippy::all = "warn"`、`rust::unused = "warn"`）。CI 与 `scripts/check/check-style.sh` 以 `cargo clippy --workspace --all-targets --locked -- -D warnings` 阻断全部警告。
- **局部例外原则**：禁止用 crate 级 `#![allow(...)]` 掩盖单点问题；确需在函数/类型上加 `#[allow(...)]`（如大 DTO 或多参数内部构造）时，须在就近位置注明原因。
- **命名与导出**：文件与函数使用 `snake_case`，类型使用 `PascalCase`，常量使用 `SCREAMING_SNAKE_CASE`。模块默认私有，仅通过明确的 `pub` / `pub use` 暴露稳定入口。

## 2. 自动化架构守卫（`check-architecture.sh`）

[scripts/check/check-architecture.py](../../../scripts/check/check-architecture.py) 在每次检查中强制执行以下几类硬性规则：

1. **单向分层秩（Layer Ranks）**：
   `devdesk-domain (0)` → `devdesk-spi (1)` → `devdesk-core (2)` → `devdesk-engineering (3)` / `devdesk-adapters (3)` → `devdesk-engineering-adapters (4)` → `devdesk-host (5)`。禁止任何低秩 Crate 反向依赖高秩 Crate。
2. **`devdesk-domain` 纯度**：
   非 `#[cfg(test)]` 代码严禁出现 `std::fs`、`std::process`、`std::env`、`std::time`、`std::thread`、`std::sync`、`uuid::`、`rand::`、`tokio::` 或 `devdesk_{core,adapters,engineering,host}::`。所有 ID 与时间戳均由 `core` 通过 `ApplicationEnvironment` 注入。
3. **构建与资源边界**：
   - `devdesk-core` 禁止存在 `build.rs`。
   - `devdesk-adapters` 生产代码禁止从 `CARGO_MANIFEST_DIR` 查找运行时资产，也禁止直接调用 `compile_workflow_sources` 或 `render_source_task`。
   - `devdesk-host` 生产代码禁止直接对业务状态容器执行 `.governance.push(`、`.snapshots.push(`、`.events.push(`、`.documents.push(`。
4. **内核 / 领域包隔离**：
   内核生产源码不得硬编码任何 `plugins/<domain>` 路径、领域包命名空间、已退役的 monolith 工厂 ID，也不得直接引用 `kernel/(core|engineering)` 目录（仅 `crates/adapters/build.rs` 与 `crates/engineering/build.rs` 例外）。
5. **工程词汇棘轮守卫（0 命中）**：
   `crates/domain/src`、`crates/core/src` 与 `crates/adapters/src` 的生产代码必须保持零工程专属词汇（如 `Feature*`、`Task*`、`GitContext`、`PullRequest*`、`Worktree*`、`TestRecipe`、`ProjectTestConfiguration`、`feature_branches`、`engineering.git`、`engineering.tests`、`".git"`）。领域/工程扩展通过 `PlatformRegistry` 与 `ExtensionDescriptor` 动态接入。
6. **工程债务棘轮**：`engineering-debt-ratchet.json` 与 `engineering-wide-ratchet.json` 按文件记录更宽的工程词汇计数，只允许下降。计数下降后运行 `./scripts/check/check-architecture.sh --tighten-ratchet` 收紧基线并提交。
7. **可选扩展、委托协议、扩展存储与锁恢复**：中立层不得依赖某个可选扩展存在，Host 只在 `composition.rs` 引用 L1 crate；通用委托代码不得带领域协议，已退役的仓库专用表不得重新出现，受管模块不得直接 `unwrap` 锁。

## 3. 事务、并发与错误卫生

- **短事务与外部 I/O 分离**：绝不在 SQLite 事务持有期间执行文件大写入、Docker、Git 或网络 I/O。产物正文和 payload 先在事务外落盘并计算 SHA-256，再在短事务内提交引用和状态。
- **显式读集与版本守卫**：所有写命令在准备阶段将决策依赖的每个资源版本（含缺席条件）写入 `ReadSet`，提交时由 `storage/resource_commits/` 原子校验。遇到 `revision_conflict` 或 `storage_busy` 时，只有满足 `Error::retryable_conflict()`（即 `execution_failure` 缺失或为 `NotApplied`）才允许技术重试，且绝不重复派发外部副作用。
- **副作用三态语义**：外部调用失败必须明确区分 `NotApplied`（确认未发生）、`Applied`（已发生）与 `Unknown`（结果未知，须进入只读核对 `reconcile`），严禁把超时或断连直接包装成可安全重试的普通错误。
- **错误与日志脱敏**：使用 `devdesk_domain::err(code, message)` 并通过 `.with_context(op, details)` 附加结构化操作上下文与身份（`project_id`、`execution_id`、`operation_id` 等）；严禁将凭据、OAuth token 或完整用户敏感输入写入错误消息或日志。
- **Panics 控制**：`unwrap()` 仅用于测试或已由前文证明的不可变前提；生产代码使用 `expect("明确前提说明")` 或返回 `Result`。
- **Serde 契约**：外部输入与协议结构体在需要防漂移时使用 `#[serde(deny_unknown_fields)]`；仅在具备清晰业务缺省语义时加 `#[serde(default)]`。

## 4. 文档清单同步

凡在 `crates/` 下新增、重命名或删除源码/测试文件，均需同步更新对应 `docs/crates/devdesk-*/files.md`（保留 `<!-- crate-files:start -->` 与 `<!-- crate-files:end -->` 标记及人工维护的专题链接），并运行校验脚本确认无死链和过期清单。

## 5. 检查命令

```bash
cargo fmt --all -- --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --locked
./scripts/check/check-architecture.sh
python3 scripts/check/check-docs.py
```

前端构建与规范另见[Web 构建与规范](../../web/build-and-standards.md)。
