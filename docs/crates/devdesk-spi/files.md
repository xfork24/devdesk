# `devdesk-spi` 源文件索引

本页由 `python3 scripts/check/check-docs.py --write` 自动维护，列出 `crates/spi` 中的领域无关 SPI 契约与协议原语文件。

<!-- crate-files:start -->

| 文件 | 阅读入口或源码职责 |
|---|---|
| [Cargo.toml](../../../crates/spi/Cargo.toml) | Cargo.toml |
| [src/extensions/driver_capabilities.rs](../../../crates/spi/src/extensions/driver_capabilities.rs) | Executable protocol facts are supplied by the installed adapters, never by source declarations. |
| [src/extensions/extension_manifest.rs](../../../crates/spi/src/extensions/extension_manifest.rs) | Manifests of the built-in L1 extensions (`kernel/<extension>/extension.json`). |
| [src/extensions/extensions.rs](../../../crates/spi/src/extensions/extensions.rs) | Extension groups are kernel-provided capabilities that only some domains need. A domain package binds its own handlers to the hooks a group declares. |
| [src/extensions/handler_registry.rs](../../../crates/spi/src/extensions/handler_registry.rs) | Dynamic registration of kernel and extension platform handlers, capabilities, and domain-neutral tool semantics (P4 / M-1 & M-2). |
| [src/extensions/peer_transport.rs](../../../crates/spi/src/extensions/peer_transport.rs) | Bilateral, authenticated Host transport. Neither a worker tool nor a project-store API. One installed link pins a single pair of Host identities. |
| [src/extensions/tool_binding.rs](../../../crates/spi/src/extensions/tool_binding.rs) | Binds a tool definition to its registered implementation and resolves the semantics it runs with (§2.1–2.2 of the tool-definition plan). |
| [src/lib.rs](../../../crates/spi/src/lib.rs) | Domain-agnostic SPI contracts, concurrency primitives, extension registries, RPC contract inventory, and Domain Protocol v3 capability negotiation. |
| [src/protocol/domain_protocol.rs](../../../crates/spi/src/protocol/domain_protocol.rs) | What a domain package asks of the kernel, and what this Host answers. |
| [src/protocol/rpc_contracts.rs](../../../crates/spi/src/protocol/rpc_contracts.rs) | Explicit ingress inventory shared by admission and regression checks. |
| [src/protocol/service_binding.rs](../../../crates/spi/src/protocol/service_binding.rs) | Signed service declarations contain logical names, never dispatch credentials. |
| [src/resources/concurrency.rs](../../../crates/spi/src/resources/concurrency.rs) | Storage-independent, resource-level optimistic commit contracts. |
| [src/rpc_contracts.json](../../../crates/spi/src/rpc_contracts.json) | src/rpc_contracts.json |

<!-- crate-files:end -->
