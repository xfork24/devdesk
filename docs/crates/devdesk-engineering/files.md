# `devdesk-engineering` 文件索引

返回 [engineering 概览](overview.md)。本表列出 `crates/engineering` 的源码文件与职责，由 `python3 scripts/check/check-docs.py --write` 维护。

<!-- crate-files:start -->

| 文件 | 阅读入口或源码职责 |
|---|---|
| [Cargo.toml](../../../crates/engineering/Cargo.toml) | Crate 清单（零 I/O 依赖：`devdesk-domain`、`devdesk-core`、`serde`、`serde_json`） |
| [src/lib.rs](../../../crates/engineering/src/lib.rs) | [engineering 概览](overview.md)（`ENGINEERING_GIT`、`ENGINEERING_TESTS`、`register()`、`git_connection()`） |

<!-- crate-files:end -->
