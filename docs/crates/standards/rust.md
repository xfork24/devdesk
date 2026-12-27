# Rust 开发规范

格式和静态规则由 `rustfmt`、`clippy` 与架构脚本检查，代码审查关注分层边界、错误与副作用语义、并发一致性。工具链版本以 [rust-toolchain.toml](../../../rust-toolchain.toml) 为准。

## 1. 安全与格式基线

- **`unsafe`**：`devdesk-domain`、`devdesk-core` 与 `devdesk-host` 在 crate 根声明 `#![forbid(unsafe_code)]`。其余 crate 只在平台 FFI 处使用，例如 `devdesk-adapters` 调用 `libc`。
- **格式与 Lint**：使用 `rustfmt` 默认风格和根 `Cargo.toml` 的 `[workspace.lints]`（`clippy::all = "warn"`、`rust::unused = "warn"`）。CI 与 `scripts/check/check-style.sh` 运行 `cargo clippy --workspace --all-targets --locked -- -D warnings`。
- **局部例外**：不使用 crate 级 `#![allow(...)]`。需要在函数或类型上加 `#[allow(...)]` 时，就近写明原因。
- **命名与导出**：文件与函数用 `snake_case`，类型用 `PascalCase`，常量用 `SCREAMING_SNAKE_CASE`。模块默认私有，稳定入口通过 `pub` 或 `pub use` 暴露。

## 2. 架构检查（`check-architecture.sh`）

[scripts/check/check-architecture.py](../../../scripts/check/check-architecture.py) 检查以下规则。源码规则只看生产代码：

1. **分层秩**：`devdesk-domain (0)` → `devdesk-spi (1)` → `devdesk-core (2)` → `devdesk-engineering (3)` / `devdesk-adapters (3)` → `devdesk-engineering-adapters (4)` → `devdesk-host (5)`。低秩 crate 不能依赖高秩 crate。
2. **`devdesk-domain` 纯度**：不得出现 `std::fs`、`std::process`、`std::env`、`std::time`、`std::thread`、`std::sync`、`uuid::`、`rand::`、`tokio::` 或 `devdesk_{core,adapters,engineering,host}::`。ID 与时间由 `core` 通过 `ApplicationEnvironment` 传入。
3. **构建与资源边界**：
   - `devdesk-core` 不能有 `build.rs`。
   - `devdesk-adapters` 不从 `CARGO_MANIFEST_DIR` 查找运行时资产，不调用 `compile_workflow_sources` 或 `render_source_task`。
   - `devdesk-host` 不直接执行 `.governance.push(`、`.snapshots.push(`、`.events.push(`、`.documents.push(`。
4. **内核与领域包隔离**：内核源码不得写死 `plugins/<domain>` 路径、领域包命名空间、已退役的出厂 ID，也不得引用 `kernel/(core|engineering)` 目录。`crates/adapters/build.rs` 与 `crates/engineering/build.rs` 可以引用该目录。
5. **工程词汇为零**：`crates/domain/src`、`crates/core/src` 与 `crates/adapters/src` 不得出现 `Feature*`、`Task*`、`GitContext`、`PullRequest*`、`Worktree*`、`TestRecipe`、`ProjectTestConfiguration`、`feature_branches`、`engineering.git`、`engineering.tests`、`".git"`。扩展通过 `PlatformRegistry` 与 `ExtensionDescriptor` 接入。
6. **工程债务基线**：`engineering-debt-ratchet.json` 与 `engineering-wide-ratchet.json` 按文件记录更宽的工程词汇计数，范围包括 `spi` 和 `host`。计数上升会失败，下降后运行 `./scripts/check/check-architecture.sh --tighten-ratchet` 更新基线并提交。
7. **扩展、委托与存储**：中立层不得依赖某个可选扩展存在，Host 只在 `composition.rs` 引用 L1 crate。通用委托代码不得包含某一种交付协议的细节，已退役的仓库专用表不得重新出现。
8. **锁恢复**：受管模块不得对锁调用 `unwrap` 或 `expect`。
9. **Agent 边界**：调度代码不得写死具体运行环境或 Harness 提供方，Harness 只能从登记的入口启动。内核的诊断能力只配专用技能和只读工具。

## 3. 事务、并发与错误

- **短事务**：不在 SQLite 或 PostgreSQL 事务持有期间执行文件大写入、Docker、Git、对象存储或网络 I/O。正文先在事务外落盘并计算 SHA-256，再在短事务内提交引用和状态。
- **读集与版本**：写命令把决策依赖的资源版本（含缺席条件）写入 `ReadSet`，提交时由 `storage/resource_commits/` 校验。遇到 `revision_conflict` 或 `storage_busy` 时，`Error::retryable_conflict()` 返回 `true` 才能技术重试，并且不能重复派发外部副作用。
- **副作用三态**：外部调用失败要区分 `NotApplied`、`Applied` 与 `Unknown`。超时和断连归为 `Unknown`，先只读核对再决定是否重试。
- **领域服务步骤**：外部效果先保存意图，再执行，再保存回执。开发 Host 与集群都通过 `service_runtime::reduce` 推进步骤。
- **错误与日志**：使用 `devdesk_domain::err(code, message)`，通过 `.with_context(op, details)` 附加操作和 `project_id`、`execution_id`、`operation_id` 等身份。凭据、OAuth 令牌和用户敏感输入不写入错误与日志。
- **Panic**：`unwrap()` 用于测试或前文已证明的前提。其他生产代码使用 `expect("前提说明")` 或返回 `Result`。
- **Serde**：需要防字段漂移的外部输入与协议结构体使用 `#[serde(deny_unknown_fields)]`。只在缺省值有明确业务含义时使用 `#[serde(default)]`。

## 4. 文档清单

在 `crates/` 下增删或重命名源码、测试文件后，运行 `python3 scripts/check/check-docs.py --write` 刷新 `docs/crates/devdesk-*/files.md`，保留 `<!-- crate-files:start -->` 与 `<!-- crate-files:end -->` 标记。

## 5. 检查命令

```bash
cargo fmt --all -- --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --locked
./scripts/check/check-architecture.sh
python3 scripts/check/check-docs.py
```

前端规范见[Web 构建与规范](../../web/build-and-standards.md)。
