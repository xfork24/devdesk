# `devdesk-adapters` 文件索引

返回 [adapters 概览](overview.md)。本表列出 `crates/adapters` 的全部源码、构建脚本、运行时资产与集成测试文件。

由 `python3 scripts/check/check-docs.py --write` 维护；保留已有的人工专题链接。

<!-- crate-files:start -->

| 文件 | 阅读入口或源码职责 |
|---|---|
| [Cargo.toml](../../../crates/adapters/Cargo.toml) | Crate 清单（依赖 `domain`/`core`、SQLite/Axum/Tokio 等，含 `test-fixtures` feature） |
| [build.rs](../../../crates/adapters/build.rs) | [出厂配置嵌入与全局目录](factory-and-configuration.md)（通过[共用构建代码](../../../scripts/rust/catalog_build.rs)校验并嵌入 `kernel/core/`） |
| [examples/export_runtime_recipes.rs](../../../crates/adapters/examples/export_runtime_recipes.rs) | [出厂配置嵌入与全局目录](factory-and-configuration.md)（导出当前出厂运行配方供原生验收使用） |
| [runtime/domain-worker.mjs](../../../crates/adapters/runtime/domain-worker.mjs) | [领域包管理与跨项目经验索引](domain-packages-and-experience.md)（领域处理器容器内引导脚本） |
| [runtime/dsh-model-catalog.mjs](../../../crates/adapters/runtime/dsh-model-catalog.mjs) | [运行环境准备与验证](runtime-preparation.md)（DSH 模型目录查询插件） |
| [runtime/egress-relay.cjs](../../../crates/adapters/runtime/egress-relay.cjs) | `dns`、`fs`、`http` |
| [runtime/mcode-tool-transport.mjs](../../../crates/adapters/runtime/mcode-tool-transport.mjs) | [Harness 协议与 Docker 容器](harness-and-protocols.md)（mcode 工具策略与只读 Skill 路径校验桥） |
| [runtime/node-check.mjs](../../../crates/adapters/runtime/node-check.mjs) | `read`、`writable`、`status` |
| [runtime/tool-worker.mjs](../../../crates/adapters/runtime/tool-worker.mjs) | [HTTP、MCP、OAuth 与 Skill 接入](external-integrations.md)（HTTP/OpenAPI/MCP 受管工具执行器） |
| [runtime/turn-supervisor.mjs](../../../crates/adapters/runtime/turn-supervisor.mjs) | `say`、`parts`、`line` |
| [src/configuration/catalog.rs](../../../crates/adapters/src/configuration/catalog.rs) | [出厂配置嵌入与全局目录](factory-and-configuration.md)（`GlobalStore`） |
| [src/configuration/catalog_records.rs](../../../crates/adapters/src/configuration/catalog_records.rs) | Catalog records that several datasets hold in the same words. Every project keeps its own copy of the global and packaged definitions, and in memory one copy is enough. Records are compared in full, so a record that differs in anything, its scope included, is never shared. |
| [src/configuration/configuration_backend.rs](../../../crates/adapters/src/configuration/configuration_backend.rs) | [出厂配置嵌入与全局目录](factory-and-configuration.md) |
| [src/configuration/configuration_cache.rs](../../../crates/adapters/src/configuration/configuration_cache.rs) | [出厂配置嵌入与全局目录](factory-and-configuration.md) |
| [src/configuration/configuration_reset.rs](../../../crates/adapters/src/configuration/configuration_reset.rs) | [出厂配置嵌入与全局目录](factory-and-configuration.md) |
| [src/configuration/factory_bundle.rs](../../../crates/adapters/src/configuration/factory_bundle.rs) | [出厂配置嵌入与全局目录](factory-and-configuration.md)（`initialize()`） |
| [src/configuration/project_records.rs](../../../crates/adapters/src/configuration/project_records.rs) | [SQLite、资源提交与产物文件](storage-and-source-codecs.md)（单项目元数据分页与精确记录读取） |
| [src/configuration/source_dependencies.rs](../../../crates/adapters/src/configuration/source_dependencies.rs) | [SQLite、资源提交与产物文件](storage-and-source-codecs.md)（治理正文消费精确源修订的依赖见证） |
| [src/configuration/source_store.rs](../../../crates/adapters/src/configuration/source_store.rs) | [SQLite、资源提交与产物文件](storage-and-source-codecs.md) |
| [src/configuration/source_views.rs](../../../crates/adapters/src/configuration/source_views.rs) | [出厂配置嵌入与全局目录](factory-and-configuration.md) |
| [src/configuration/standard_reads.rs](../../../crates/adapters/src/configuration/standard_reads.rs) | [SQLite、资源提交与产物文件](storage-and-source-codecs.md)（无需重建执行历史的规范采用记录读取） |
| [src/conversation/context_calls.rs](../../../crates/adapters/src/conversation/context_calls.rs) | [SQLite、资源提交与产物文件](storage-and-source-codecs.md)（上下文调用与实时调用方见证读取） |
| [src/conversation/conversation_captures.rs](../../../crates/adapters/src/conversation/conversation_captures.rs) | [SQLite、资源提交与产物文件](storage-and-source-codecs.md)（已完成对话派生快照的有界事实读取） |
| [src/conversation/conversation_queries.rs](../../../crates/adapters/src/conversation/conversation_queries.rs) | [SQLite、资源提交与产物文件](storage-and-source-codecs.md) |
| [src/conversation/conversation_reads.rs](../../../crates/adapters/src/conversation/conversation_reads.rs) | [SQLite、资源提交与产物文件](storage-and-source-codecs.md)（单轮对话元数据与原 worker 授权读取） |
| [src/conversation/conversation_sources.rs](../../../crates/adapters/src/conversation/conversation_sources.rs) | [SQLite、资源提交与产物文件](storage-and-source-codecs.md)（对话首轮/恢复派发的冻结事实读取） |
| [src/conversation/model_usage/packed.rs](../../../crates/adapters/src/conversation/model_usage/packed.rs) | `packed_agent_providers_match_the_frozen_route_and_isolate_replays` |
| [src/conversation/model_usage.rs](../../../crates/adapters/src/conversation/model_usage.rs) | Read only immutable counts, rates and attribution. Do not expose conversation text, credentials or the full runtime binding in the accounting projection. |
| [src/conversation/session_resources.rs](../../../crates/adapters/src/conversation/session_resources.rs) | [运行环境准备与验证](runtime-preparation.md) |
| [src/conversation/tool_calls.rs](../../../crates/adapters/src/conversation/tool_calls.rs) | [SQLite、资源提交与产物文件](storage-and-source-codecs.md)（有限原生工具行与冻结视图恢复） |
| [src/domain_packages/builtin.rs](../../../crates/adapters/src/domain_packages/builtin.rs) | The packages a release or a launcher supplies with this Host, compared with the ones the data set has enabled. "Built-in" means exactly that: the package id is among the supplied archives. A package that was installed any other way is never read, reported or changed here. |
| [src/domain_packages/extension.rs](../../../crates/adapters/src/domain_packages/extension.rs) | Public, package-authored inventory for an extension interview. Never read a tenant project, an execution, agent prompts, credentials, or local overlays. |
| [src/domain_packages/invocation.rs](../../../crates/adapters/src/domain_packages/invocation.rs) | `service_catalog`、`validate_service`、`service_step` |
| [src/domain_packages/lifecycle.rs](../../../crates/adapters/src/domain_packages/lifecycle.rs) | `EnabledSnapshot`、`registry_interrupted`、`registry_connection` |
| [src/domain_packages/manifest.rs](../../../crates/adapters/src/domain_packages/manifest.rs) | `Manifest`、`Runtime`、`Extension` |
| [src/domain_packages/mod.rs](../../../crates/adapters/src/domain_packages/mod.rs) | [领域包管理与跨项目经验索引](domain-packages-and-experience.md)（`DomainPackages` 安装与活动代次管理） |
| [src/domain_packages/overview.rs](../../../crates/adapters/src/domain_packages/overview.rs) | A read-only operator view of every enabled domain's services: which package version offers them, whether each is internal, what it depends on and which projects are bound to that package. Public contracts stay as `service.list` returns them; this view adds the fields an operator needs to audit them. |
| [src/domain_packages/package/model_entry.rs](../../../crates/adapters/src/domain_packages/package/model_entry.rs) | The SDK's explicit workflow entry is a linked Standard, entity and workflow. A plain catalog, a goal and a package from another authoring format need not supply that entry. |
| [src/domain_packages/package.rs](../../../crates/adapters/src/domain_packages/package.rs) | `Package`、`entity_workflow_binding`、`execution_sources` |
| [src/domain_packages/project_scope.rs](../../../crates/adapters/src/domain_packages/project_scope.rs) | `projects`、`project_visibility`、`configuration_scope` |
| [src/domain_packages/registry.rs](../../../crates/adapters/src/domain_packages/registry.rs) | `allow_package_rebuilds`、`ArchiveLocation`、`source` |
| [src/domain_packages/release_gate.rs](../../../crates/adapters/src/domain_packages/release_gate.rs) | Durable admission control for a managed package switch. All mutating checks run under the domain lease, so installing a fence drains callers that already checked the old state before the snapshot is compared. |
| [src/domain_packages/release_trust.rs](../../../crates/adapters/src/domain_packages/release_trust.rs) | Operator-provisioned publisher keys for specific domain IDs. |
| [src/domain_packages/sandbox.rs](../../../crates/adapters/src/domain_packages/sandbox.rs) | Where handler containers run. By default that is the `docker` of this machine, and their files lie in the temporary directory. A production node names a rootless Podman by its socket, and a directory that the engine sees under the same path. The service manager may give both of them different temporary directories. |
| [src/domain_packages/service_upgrade.rs](../../../crates/adapters/src/domain_packages/service_upgrade.rs) | Service identity survives a UI change. Old invocations always use the immutable runtime in their original ZIP, never the successor's code. |
| [src/domain_packages/shared_files.rs](../../../crates/adapters/src/domain_packages/shared_files.rs) | Files that containers mount, named by their content. Docker Desktop keeps handles for every path it was ever given, also after the container is gone, and visits all of them at every start. A new name per container made each start slower than the one before. |
| [src/domain_packages/signature.rs](../../../crates/adapters/src/domain_packages/signature.rs) | Offline RFC 8032 Ed25519 signature verification for domain packages. |
| [src/domain_packages/storage.rs](../../../crates/adapters/src/domain_packages/storage.rs) | [领域包管理与跨项目经验索引](domain-packages-and-experience.md)（可选外部项目存储绑定与恢复） |
| [src/domain_packages/tests.rs](../../../crates/adapters/src/domain_packages/tests.rs) | `ENTRY`、`GIT`、`TESTS` |
| [src/domain_packages/wasm_worker.rs](../../../crates/adapters/src/domain_packages/wasm_worker.rs) | In-process WebAssembly (`wasmi`) domain worker backend. |
| [src/domain_packages/worker.rs](../../../crates/adapters/src/domain_packages/worker.rs) | [领域包管理与跨项目经验索引](domain-packages-and-experience.md)（领域包有界只读 Docker 沙箱传输） |
| [src/experience/experience.rs](../../../crates/adapters/src/experience/experience.rs) | [领域包管理与跨项目经验索引](domain-packages-and-experience.md)（跨项目只读经验投影） |
| [src/experience/experience_directory.rs](../../../crates/adapters/src/experience/experience_directory.rs) | [领域包管理与跨项目经验索引](domain-packages-and-experience.md)（有界经验目录展示头信息） |
| [src/experience/experience_index.rs](../../../crates/adapters/src/experience/experience_index.rs) | [领域包管理与跨项目经验索引](domain-packages-and-experience.md)（按角色分区的经验索引与逻辑删除集） |
| [src/experience/lessons.rs](../../../crates/adapters/src/experience/lessons.rs) | Read side of personal lessons: indexed lookup by subject plus aggregation of the immutable use/outcome facts. Ranking itself is the pure `devdesk_domain::rank_lessons`. |
| [src/experience/observations.rs](../../../crates/adapters/src/experience/observations.rs) | Re-read both project grants and the source for each delivery. No shared snapshot cache. |
| [src/extensions/core_workspace.rs](../../../crates/adapters/src/extensions/core_workspace.rs) | Built-in domain-agnostic file workspace extension (`core.workspace/1`). |
| [src/extensions/extension_ledger.rs](../../../crates/adapters/src/extensions/extension_ledger.rs) | Indexed, namespace-scoped reads for the project extension ledger. |
| [src/extensions/extension_state.rs](../../../crates/adapters/src/extensions/extension_state.rs) | Isolated OCC-versioned SQLite persistence for L1 platform extensions. |
| [src/extensions/external_extensions/builtin.rs](../../../crates/adapters/src/extensions/external_extensions/builtin.rs) | Extensions that ship with the Host. |
| [src/extensions/external_extensions/mod.rs](../../../crates/adapters/src/extensions/external_extensions/mod.rs) | Signed out-of-process L1 extension host protocol (`ExternalProcessExtension`). |
| [src/extensions/external_extensions/process_bridge.rs](../../../crates/adapters/src/extensions/external_extensions/process_bridge.rs) | A bounded request channel to a sandboxed native extension process. |
| [src/extensions/external_extensions/providers.rs](../../../crates/adapters/src/extensions/external_extensions/providers.rs) | `input_provider`、`workspace_provider`、`Input` |
| [src/extensions/external_extensions/registry.rs](../../../crates/adapters/src/extensions/external_extensions/registry.rs) | `SCHEMA`、`Registration`、`activate` |
| [src/extensions/external_extensions/tool_records.rs](../../../crates/adapters/src/extensions/external_extensions/tool_records.rs) | What a signed manifest may declare about its handlers: tool semantics and the tool records that let a domain package and its Agents call them. |
| [src/extensions/local_ocr.rs](../../../crates/adapters/src/extensions/local_ocr.rs) | Built-in local text-recognition extensions (`ocr.local/1`, `ocr.lighton/1`). |
| [src/extensions/workspace_read.rs](../../../crates/adapters/src/extensions/workspace_read.rs) | [SQLite、资源提交与产物文件](storage-and-source-codecs.md)（有界工作区视图读取） |
| [src/harness/acp.rs](../../../crates/adapters/src/harness/acp.rs) | [Harness 协议与 Docker 容器](harness-and-protocols.md)（共享 ACP v1 客户端） |
| [src/harness/acp_log.rs](../../../crates/adapters/src/harness/acp_log.rs) | The cause of a failed turn from the harness's own log. ACP carries only a generic error, so the status, code and message of the provider are read where the harness wrote them. |
| [src/harness/acp_setup.rs](../../../crates/adapters/src/harness/acp_setup.rs) | [Harness 协议与 Docker 容器](harness-and-protocols.md)（OpenCode/mcode/ZCode ACP 会话配置） |
| [src/harness/acp_tail.rs](../../../crates/adapters/src/harness/acp_tail.rs) | 在工具边界与正常结束前送出经脱敏的 ACP 剩余文本，失败和取消时丢弃暂存。 |
| [src/harness/acp_usage.rs](../../../crates/adapters/src/harness/acp_usage.rs) | [Harness 协议与 Docker 容器](harness-and-protocols.md)（OpenCode 终态用量、ZCode 当前轮次的原生用量记录及完整性检查） |
| [src/harness/bridge.rs](../../../crates/adapters/src/harness/bridge.rs) | [Harness 协议与 Docker 容器](harness-and-protocols.md)（单轮认证宿主 MCP 工具桥） |
| [src/harness/claude.rs](../../../crates/adapters/src/harness/claude.rs) | Claude Code's stream-json conversation: launch, handshake and the projection of its frames. |
| [src/harness/claude_tests.rs](../../../crates/adapters/src/harness/claude_tests.rs) | `MODEL`、`recorded`、`permissions` |
| [src/harness/claude_tools.rs](../../../crates/adapters/src/harness/claude_tools.rs) | The Host as Claude Code's MCP server, over the same stdio as the conversation: platform tools, and the approval of native tools the frozen permission asks about. |
| [src/harness/codex_history.rs](../../../crates/adapters/src/harness/codex_history.rs) | Codex sends no item for a command its own sandbox refuses: the model sees the refusal, the client sees nothing. The native history keeps every call with its output, so the missing ones are added to the conversation before the turn ends. |
| [src/harness/codex_history_tests.rs](../../../crates/adapters/src/harness/codex_history_tests.rs) | `THREAD`、`TURN`、`session` |
| [src/harness/contract.rs](../../../crates/adapters/src/harness/contract.rs) | `managed_adapter_contract`、`managed_adapter_identity`、`validate_managed_adapter` |
| [src/harness/docker.rs](../../../crates/adapters/src/harness/docker.rs) | [Harness 协议与 Docker 容器](harness-and-protocols.md) |
| [src/harness/docker_lease.rs](../../../crates/adapters/src/harness/docker_lease.rs) | Temporary Docker runs shared with scripts/domain/docker_resources.py. A killed Host releases the flock but leaves the engine's full ID for inspection. |
| [src/harness/docker_tests.rs](../../../crates/adapters/src/harness/docker_tests.rs) | `storage_maintenance_requires_an_authoritative_empty_container_list`、`runtime_space_is_checked_and_project_caches_are_separate_by_default`、`runtime_downloads_builds_and_temporary_files_are_outside_source_and_private_state` |
| [src/harness/dsh.rs](../../../crates/adapters/src/harness/dsh.rs) | DSH retries inside a single Turn. A final RATE_LIMIT alone says nothing about earlier attempts, tool effects, or whether the provider billed a call. |
| [src/harness/egress.rs](../../../crates/adapters/src/harness/egress.rs) | Managed workers use an isolated Docker network. A small relay serves exactly the approved host/port pairs and has no worker mounts or credentials. |
| [src/harness/environment.rs](../../../crates/adapters/src/harness/environment.rs) | The environment block of the first-turn context: what is mounted, which tools work and where the offline SDK is. It is built from the values the container is started with, never from what a skill remembers about them. |
| [src/harness/environment_tests.rs](../../../crates/adapters/src/harness/environment_tests.rs) | `ERRORS`、`permissions`、`lease` |
| [src/harness/jsonl.rs](../../../crates/adapters/src/harness/jsonl.rs) | [Harness 协议与 Docker 容器](harness-and-protocols.md) |
| [src/harness/mod.rs](../../../crates/adapters/src/harness/mod.rs) | [Harness 协议与 Docker 容器](harness-and-protocols.md)（模块入口与 worker 归属，路由在 `routing.rs`） |
| [src/harness/native_command_output.rs](../../../crates/adapters/src/harness/native_command_output.rs) | [Harness 协议与 Docker 容器](harness-and-protocols.md)（worker 脱敏命令结果展示投影） |
| [src/harness/pi.rs](../../../crates/adapters/src/harness/pi.rs) | [Harness 协议与 Docker 容器](harness-and-protocols.md)（Pi RPC 帧与工具传输） |
| [src/harness/protocol.rs](../../../crates/adapters/src/harness/protocol.rs) | `SessionPath`、`log`、`dynamic_tools` |
| [src/harness/protocol_tests.rs](../../../crates/adapters/src/harness/protocol_tests.rs) | `codex_turn_wire_uses_frozen_effort_or_model_default`、`foreign_tool_requests_are_denied_without_revoking_the_parent_turn`、`codex_flushes_late_tool_and_usage_evidence_before_terminal` |
| [src/harness/provider_limit.rs](../../../crates/adapters/src/harness/provider_limit.rs) | Reads a model provider's refusal into one typed value for every Harness. Providers put the same facts in different places (HTTP status, vendor codes, prose), so this module is the only one that interprets their wording. |
| [src/harness/provider_limit_tests.rs](../../../crates/adapters/src/harness/provider_limit_tests.rs) | Every Harness turns its own refusal shape into the same typed status event, and only a refusal without earlier output or tools is reported as free of effects. |
| [src/harness/routing.rs](../../../crates/adapters/src/harness/routing.rs) | `new`、`check`、`subscribe_wakeup` |
| [src/harness/runtime_workers.rs](../../../crates/adapters/src/harness/runtime_workers.rs) | `new`、`cell`、`location` |
| [src/harness/startup.rs](../../../crates/adapters/src/harness/startup.rs) | [Harness 协议与 Docker 容器](harness-and-protocols.md) |
| [src/harness/stop_fence.rs](../../../crates/adapters/src/harness/stop_fence.rs) | Durable ordering between cold provider startup and a stop already authorized by the kernel. A fence forbids another open. It is never a stop receipt. |
| [src/harness/tests.rs](../../../crates/adapters/src/harness/tests.rs) | `tool_binding`、`a_domain_tool_is_advertised_to_the_provider_like_a_kernel_tool`、`workflow_lint_advertises_only_the_frozen_draft_contract_to_pi_and_dsh` |
| [src/harness/tool_visibility.rs](../../../crates/adapters/src/harness/tool_visibility.rs) | Which native tools a frozen permission leaves an Agent, in one derivation for every Harness. Where the pinned version can drop a tool from the model's list the launch configuration does so; the rest is named in the first-turn context together with what to use instead. The policies in `permissions/backends` still decide each call. |
| [src/harness/tool_visibility_tests.rs](../../../crates/adapters/src/harness/tool_visibility_tests.rs) | `permissions`、`scoped`、`plain` |
| [src/harness/toolchain.rs](../../../crates/adapters/src/harness/toolchain.rs) | The domain SDK the Host itself uses, offered read-only to Agent containers so an implementer runs exactly the checks the candidate check will run. It holds public definitions only: no keys, no credentials, no project data. |
| [src/harness/turn.rs](../../../crates/adapters/src/harness/turn.rs) | One turn of a cluster agent: Pi in a container of its own. The container has no network, no mounts and no environment of ours. What the model is asked goes out as a frame, and the caller, who holds the credential, decides whether and where to send it. |
| [src/harness/worker.rs](../../../crates/adapters/src/harness/worker.rs) | `dsh_usage`、`codex_refusal`、`redacted` |
| [src/harness/workspace.rs](../../../crates/adapters/src/harness/workspace.rs) | [Harness 协议与 Docker 容器](harness-and-protocols.md)（容器启动前工作区租约物化） |
| [src/host_tuning.rs](../../../crates/adapters/src/host_tuning.rs) | The Host serves one dataset per process. Only successful startup publishes a profile. Reads of the active limits do not query the configuration store or take a mutex. |
| [src/integrations/argument_schema.rs](../../../crates/adapters/src/integrations/argument_schema.rs) | Validation feedback for tool arguments, without echoing business data. |
| [src/integrations/integration_oauth.rs](../../../crates/adapters/src/integrations/integration_oauth.rs) | [HTTP、MCP、OAuth 与 Skill 接入](external-integrations.md)（PKCE S256 授权与刷新） |
| [src/integrations/integrations.rs](../../../crates/adapters/src/integrations/integrations.rs) | [HTTP、MCP、OAuth 与 Skill 接入](external-integrations.md)（`NativeTools` 实现 `ToolExecutor`） |
| [src/integrations/model_providers.rs](../../../crates/adapters/src/integrations/model_providers.rs) | [运行环境准备与验证](runtime-preparation.md) |
| [src/integrations/outbound_http.rs](../../../crates/adapters/src/integrations/outbound_http.rs) | Outbound HTTPS for webhooks. The Host has no general HTTP client on purpose: this one can only POST, only to a public address, and never follows a redirect. |
| [src/integrations/peer_link.rs](../../../crates/adapters/src/integrations/peer_link.rs) | Bilateral transport over local sockets or mutually authenticated TLS. Authenticate the listener before sending any payload. Both signatures cover the protocol and fresh handshake. No user login, shared datastore or remote project handle is used. |
| [src/lib.rs](../../../crates/adapters/src/lib.rs) | [SQLite、资源提交与产物文件](storage-and-source-codecs.md)（`SqliteStore`、`PROJECT_SCHEMA_VERSION`、`FileArtifacts`） |
| [src/lifecycle/archive_plan_tests.rs](../../../crates/adapters/src/lifecycle/archive_plan_tests.rs) | Finished work is read through `UNION ALL` views over an archive that keeps every provider poll. A join that does not name its record type, or a correlated event lookup, materializes all of it before finding one row. |
| [src/lifecycle/domain_work_purge.rs](../../../crates/adapters/src/lifecycle/domain_work_purge.rs) | [存储生命周期、归档与维护](storage-lifecycle-and-maintenance.md)（项目本地人工领域对象工作清除） |
| [src/lifecycle/feature_cache.rs](../../../crates/adapters/src/lifecycle/feature_cache.rs) | [存储生命周期、归档与维护](storage-lifecycle-and-maintenance.md)（已归档工作项的可丢弃只读索引快照缓存） |
| [src/lifecycle/feature_pack/archive.rs](../../../crates/adapters/src/lifecycle/feature_pack/archive.rs) | `ownership`、`include_linked_records`、`strings` |
| [src/lifecycle/feature_pack/databases.rs](../../../crates/adapters/src/lifecycle/feature_pack/databases.rs) | The databases inside the packs of a project, opened once and kept while they are in use. |
| [src/lifecycle/feature_pack/mod.rs](../../../crates/adapters/src/lifecycle/feature_pack/mod.rs) | [存储生命周期、归档与维护](storage-lifecycle-and-maintenance.md)（不可变终结工作包封装，先发布后退役旧文件） |
| [src/lifecycle/feature_pack/retirement.rs](../../../crates/adapters/src/lifecycle/feature_pack/retirement.rs) | `clean_archived_project`、`retire_legacy_payloads`、`register_old_owners` |
| [src/lifecycle/feature_pack/sources.rs](../../../crates/adapters/src/lifecycle/feature_pack/sources.rs) | Source dependencies are evidence, not owners. Ancestors copied here must never extend the set of live records eligible for retirement. |
| [src/lifecycle/feature_pack/tests.rs](../../../crates/adapters/src/lifecycle/feature_pack/tests.rs) | `archive_cleanup_keeps_stable_execution_mount_ancestors`、`improvement_schedule_and_archive_obey_the_same_lifecycle_after_reopen`、`experience_index_keeps_archived_and_live_work_visible_once` |
| [src/lifecycle/feature_projection.rs](../../../crates/adapters/src/lifecycle/feature_projection.rs) | [存储生命周期、归档与维护](storage-lifecycle-and-maintenance.md)（终结工作包的可丢弃 SQL 只读投影） |
| [src/lifecycle/history_archive.rs](../../../crates/adapters/src/lifecycle/history_archive.rs) | [存储生命周期、归档与维护](storage-lifecycle-and-maintenance.md)（不可变带校验和冷历史归档块） |
| [src/lifecycle/project_migration.rs](../../../crates/adapters/src/lifecycle/project_migration.rs) | [存储生命周期、归档与维护](storage-lifecycle-and-maintenance.md)（项目库离线迁移、归档与外部搬迁挂载） |
| [src/lifecycle/project_storage.rs](../../../crates/adapters/src/lifecycle/project_storage.rs) | [SQLite、资源提交与产物文件](storage-and-source-codecs.md)（不可变快照正文与开库载荷裁剪） |
| [src/lifecycle/session_cache.rs](../../../crates/adapters/src/lifecycle/session_cache.rs) | [存储生命周期、归档与维护](storage-lifecycle-and-maintenance.md)（闲置索引/运行私有副本的会话缓存去重） |
| [src/lifecycle/storage_maintenance.rs](../../../crates/adapters/src/lifecycle/storage_maintenance.rs) | [存储生命周期、归档与维护](storage-lifecycle-and-maintenance.md)（WAL checkpoint 与共享缓存维护） |
| [src/performance/connections.rs](../../../crates/adapters/src/performance/connections.rs) | Never capture SQL, bindings or pathnames. Keep errors separate from bounded lifecycle samples so a cold-open burst cannot hide a failure. |
| [src/performance/mod.rs](../../../crates/adapters/src/performance/mod.rs) | [存储生命周期、归档与维护](storage-lifecycle-and-maintenance.md)（opt-in 有界请求与读池直方图） |
| [src/performance/store_changes.rs](../../../crates/adapters/src/performance/store_changes.rs) | [SQLite、资源提交与产物文件](storage-and-source-codecs.md) |
| [src/performance/transactions.rs](../../../crates/adapters/src/performance/transactions.rs) | [存储生命周期、归档与维护](storage-lifecycle-and-maintenance.md)（opt-in 单事务边界统计） |
| [src/runtime/claude_auth.rs](../../../crates/adapters/src/runtime/claude_auth.rs) | Claude Code's own browser login, run by the official CLI inside the execution image. The CLI writes and refreshes the credential file; DevDesk places the file and never reads it. |
| [src/runtime/claude_auth_tests.rs](../../../crates/adapters/src/runtime/claude_auth_tests.rs) | `CLI`、`login`、`opened` |
| [src/runtime/codex_auth.rs](../../../crates/adapters/src/runtime/codex_auth.rs) | [凭据与权限后端](credentials-and-permissions.md)（Codex 数据集私有 OAuth 材料） |
| [src/runtime/process.rs](../../../crates/adapters/src/runtime/process.rs) | [Harness 协议与 Docker 容器](harness-and-protocols.md)（协调器有界子进程封装） |
| [src/runtime/runtime_hint_tests.rs](../../../crates/adapters/src/runtime/runtime_hint_tests.rs) | The workflow scheduling hints read projected headers and step rows instead of parsing each record again. The expressions below read the records alone; both must select the same work. |
| [src/runtime/runtime_images.rs](../../../crates/adapters/src/runtime/runtime_images.rs) | [运行环境准备与验证](runtime-preparation.md) |
| [src/runtime/runtime_preparation.rs](../../../crates/adapters/src/runtime/runtime_preparation.rs) | [运行环境准备与验证](runtime-preparation.md) |
| [src/runtime/runtime_queries.rs](../../../crates/adapters/src/runtime/runtime_queries.rs) | [SQLite、资源提交与产物文件](storage-and-source-codecs.md)（基于读池的工作流调度读取） |
| [src/runtime/runtime_recipe.rs](../../../crates/adapters/src/runtime/runtime_recipe.rs) | Adapter-level Dockerfile & container image recipe synthesis from pure domain specs. |
| [src/runtime/runtime_registry.rs](../../../crates/adapters/src/runtime/runtime_registry.rs) | [运行环境准备与验证](runtime-preparation.md) |
| [src/runtime/runtime_verification.rs](../../../crates/adapters/src/runtime/runtime_verification.rs) | [运行环境准备与验证](runtime-preparation.md) |
| [src/schema_report.rs](../../../crates/adapters/src/schema_report.rs) | What is wrong with a value under a published schema: every violation with its place and the keyword behind it, but never with the value itself, which may be a secret. |
| [src/security/credentials.rs](../../../crates/adapters/src/security/credentials.rs) | [凭据与权限后端](credentials-and-permissions.md) |
| [src/security/credentials_macos.rs](../../../crates/adapters/src/security/credentials_macos.rs) | [凭据与权限后端](credentials-and-permissions.md)、[macOS Host 签名与钥匙串](signing-and-keychain.md) |
| [src/security/permission_profiles.rs](../../../crates/adapters/src/security/permission_profiles.rs) | [凭据与权限后端](credentials-and-permissions.md) |
| [src/security/permissions.rs](../../../crates/adapters/src/security/permissions.rs) | [凭据与权限后端](credentials-and-permissions.md) |
| [src/storage/body_cache.rs](../../../crates/adapters/src/storage/body_cache.rs) | Bodies this process has already checked against their digest. |
| [src/storage/connection_pool/budget.rs](../../../crates/adapters/src/storage/connection_pool/budget.rs) | Only the head waiter can reclaim. Pop under the index lock, revalidate the exact idle generation under its lane lock and close outside both. A weak pool reference never keeps a dataset or its handles alive. |
| [src/storage/connection_pool/facts.rs](../../../crates/adapters/src/storage/connection_pool/facts.rs) | Pool-local committed facts. The dataset lock excludes other writers. Do not share entries across replacement pools, even at the same pathname. |
| [src/storage/connection_pool/retry.rs](../../../crates/adapters/src/storage/connection_pool/retry.rs) | Bound all checkouts in one synchronous workspace read. Only the named, side-effect-free snapshot readers below may replay, once per request. |
| [src/storage/connection_pool.rs](../../../crates/adapters/src/storage/connection_pool.rs) | [SQLite、资源提交与产物文件](storage-and-source-codecs.md) |
| [src/storage/dataset.rs](../../../crates/adapters/src/storage/dataset.rs) | `core_data_root`、`data_parent`、`lock_dataset` |
| [src/storage/file_artifacts.rs](../../../crates/adapters/src/storage/file_artifacts.rs) | `project_storage_idle`、`artifact_directory`、`FileArtifacts` |
| [src/storage/image_integrity.rs](../../../crates/adapters/src/storage/image_integrity.rs) | Whether an uploaded picture is complete. The first bytes only say what a file claims to be; a truncated or altered picture has to be refused at the upload, before anything refers to it. |
| [src/storage/named_artifacts.rs](../../../crates/adapters/src/storage/named_artifacts.rs) | [SQLite、资源提交与产物文件](storage-and-source-codecs.md) |
| [src/storage/payload_store.rs](../../../crates/adapters/src/storage/payload_store.rs) | [SQLite、资源提交与产物文件](storage-and-source-codecs.md)（项目内 SHA-256 长正文对象存储） |
| [src/storage/resource_commits/commit.rs](../../../crates/adapters/src/storage/resource_commits/commit.rs) | `commit_once`、`commit` |
| [src/storage/resource_commits/delegation_reads.rs](../../../crates/adapters/src/storage/resource_commits/delegation_reads.rs) | `delegation_wait_selects_the_latest_delivered_projection_in_its_own_turn`、`TEXT` |
| [src/storage/resource_commits/mod.rs](../../../crates/adapters/src/storage/resource_commits/mod.rs) | [SQLite、资源提交与产物文件](storage-and-source-codecs.md) |
| [src/storage/resource_commits/owners/files.rs](../../../crates/adapters/src/storage/resource_commits/owners/files.rs) | `sync_dir`、`paths`、`validate` |
| [src/storage/resource_commits/owners/mod.rs](../../../crates/adapters/src/storage/resource_commits/owners/mod.rs) | Project-scoped redo journals for independently writable resources. The durable order is a project checkpoint followed by unapplied owner commands in cursor order. Never advance a checkpoint past a reservation. |
| [src/storage/resource_commits/owners/projection.rs](../../../crates/adapters/src/storage/resource_commits/owners/projection.rs) | `install`、`patches` |
| [src/storage/resource_commits/owners/projection.sql](../../../crates/adapters/src/storage/resource_commits/owners/projection.sql) | src/storage/resource_commits/owners/projection.sql |
| [src/storage/resource_commits/owners/publisher.rs](../../../crates/adapters/src/storage/resource_commits/owners/publisher.rs) | At most one ready item per project. The worker owns no owner lease, waits for no missing reservation, and yields after each small prefix. |
| [src/storage/resource_commits/owners/rollup.rs](../../../crates/adapters/src/storage/resource_commits/owners/rollup.rs) | One shared reduction for the creation transaction and owner-local changes. Only structural edits expand an instance. Subsequent edits use indexed minima and the stage/status counters maintained by the local transaction. |
| [src/storage/resource_commits/owners/route.rs](../../../crates/adapters/src/storage/resource_commits/owners/route.rs) | `Owner`、`file`、`route` |
| [src/storage/resource_commits/owners/rows.rs](../../../crates/adapters/src/storage/resource_commits/owners/rows.rs) | Owner-local rows. Structural commands use the project checkpoint and invalidate a local generation by advancing the native record revision. |
| [src/storage/resource_commits/owners/schema.sql](../../../crates/adapters/src/storage/resource_commits/owners/schema.sql) | src/storage/resource_commits/owners/schema.sql |
| [src/storage/resource_commits/owners/snapshot.rs](../../../crates/adapters/src/storage/resource_commits/owners/snapshot.rs) | An immutable prefix of the redo log over one pinned SQLite read snapshot. All shadow tables live in TEMP and are rolled back with the reader lease. No other connection sees them. The underlying database is opened read-only. |
| [src/storage/resource_commits/owners/tests.rs](../../../crates/adapters/src/storage/resource_commits/owners/tests.rs) | `Pause`、`pause`、`fixture` |
| [src/storage/resource_commits/read.rs](../../../crates/adapters/src/storage/resource_commits/read.rs) | `read`、`read_uncached`、`read_on` |
| [src/storage/resource_commits/read_revision.rs](../../../crates/adapters/src/storage/resource_commits/read_revision.rs) | `revision_projection`、`snapshot`、`current_revision` |
| [src/storage/resource_commits/read_value.rs](../../../crates/adapters/src/storage/resource_commits/read_value.rs) | `value`、`REFUSED`、`IN` |
| [src/storage/resource_commits/schema.rs](../../../crates/adapters/src/storage/resource_commits/schema.rs) | `table`、`owner_documents` |
| [src/storage/resource_commits/write.rs](../../../crates/adapters/src/storage/resource_commits/write.rs) | `SqlWrite`、`ColumnSpecs`、`encode_column` |
| [src/storage/resource_read_scope.rs](../../../crates/adapters/src/storage/resource_read_scope.rs) | [SQLite、资源提交与产物文件](storage-and-source-codecs.md) |
| [src/storage/schema_migration/assets.rs](../../../crates/adapters/src/storage/schema_migration/assets.rs) | `Asset`、`mkdir`、`sync_dir` |
| [src/storage/schema_migration/driver_names.rs](../../../crates/adapters/src/storage/schema_migration/driver_names.rs) | Stored driver modes were renamed: `agent` to `agent-workflow` and `agent_auto` to `agent-auto`. The offline upgrade rewrites them once, only where a record holds a driver mode. |
| [src/storage/schema_migration/mod.rs](../../../crates/adapters/src/storage/schema_migration/mod.rs) | Explicit offline dataset upgrades. The journal is the commit decision for the whole set; each database replacement is atomic on its own filesystem. |
| [src/storage/schema_migration/online.rs](../../../crates/adapters/src/storage/schema_migration/online.rs) | A short cross-database writer barrier pins a read transaction in each store. Copying and hashing happen after the barrier. Incomplete copies never admit a Host. |
| [src/storage/schema_migration/schema.rs](../../../crates/adapters/src/storage/schema_migration/schema.rs) | Compare the actual SQLite schema to the pinned source before changing it. |
| [src/storage/schema_migration/tests.rs](../../../crates/adapters/src/storage/schema_migration/tests.rs) | `GLOBAL`、`PROJECT`、`fixture` |
| [src/storage/schema_migration/v67_tests.rs](../../../crates/adapters/src/storage/schema_migration/v67_tests.rs) | Project v67 judges a changed step with one trigger. It has to say what the four of v66 said. |
| [src/storage/service_cluster/accounts.rs](../../../crates/adapters/src/storage/service_cluster/accounts.rs) | The database accounts of the services: whose scopes each of them reaches, and as what. Only the owner of the schema declares them. The policies of `sql/runtime/010.sql` apply what is said here. |
| [src/storage/service_cluster/address.rs](../../../crates/adapters/src/storage/service_cluster/address.rs) | Where a database is, and how a connection to it is protected. The address of the deployment is understood as PostgreSQL's own tools understand it, except that a certificate is always checked completely when there is one. |
| [src/storage/service_cluster/audit.rs](../../../crates/adapters/src/storage/service_cluster/audit.rs) | Who decided, changed or was refused what in a scope. All of it has one form, whatever it is about: `at`, `kind`, `action`, `actor`, `role`, and `request_id`, `reason` and `detail` where there is one. Beside it: the messages to a webhook, which an administrator lists and repeats. |
| [src/storage/service_cluster/bells.rs](../../../crates/adapters/src/storage/service_cluster/bells.rs) | Who learns that there is something to do. A loop looks at the store once, with one read, and then sleeps until the next record is due, until somebody rings, or for `SCAN` at the latest. A lost notice therefore costs time and nothing else. |
| [src/storage/service_cluster/connections.rs](../../../crates/adapters/src/storage/service_cluster/connections.rs) | The connections of one store for one purpose. They open when they are needed, up to a limit, so that a slow transaction holds up only itself. |
| [src/storage/service_cluster/coordination.rs](../../../crates/adapters/src/storage/service_cluster/coordination.rs) | Arbitration happens in the same transaction as the domain transition. Cross-scope readers see aggregate consumption and opaque owner keys only. |
| [src/storage/service_cluster/desk.rs](../../../crates/adapters/src/storage/service_cluster/desk.rs) | Reads for the people who approve and operate: which requests wait for whom, and a search. They belong into a snapshot (`Store::read`) and lock nothing. Every query names its scope. A position in a list is the time a request was accepted and its id, which never change. |
| [src/storage/service_cluster/durability.rs](../../../crates/adapters/src/storage/service_cluster/durability.rs) | Optional strict primary + designated synchronous standby. The deployment manager fences the old writer AND its egress before changing this pin. |
| [src/storage/service_cluster/findings.rs](../../../crates/adapters/src/storage/service_cluster/findings.rs) | What an alert is about: the requests behind it, where they are, and why. Every condition stands here once, for the number that raises the alert and for the rows that explain it. |
| [src/storage/service_cluster/ledger.rs](../../../crates/adapters/src/storage/service_cluster/ledger.rs) | Conversion between the core's logical ledger and the selected logical rows. Unmodelled commands always retain the aggregate conflict boundary. |
| [src/storage/service_cluster/line.rs](../../../crates/adapters/src/storage/service_cluster/line.rs) | The socket to a database. The server limits what a statement may take, but a server whose packets no longer arrive limits nothing, and the kernel waits for minutes or for ever. So this side counts too: whoever waits and hears nothing at all for the agreed time gives up. |
| [src/storage/service_cluster/link.rs](../../../crates/adapters/src/storage/service_cluster/link.rs) | One connection with the statements it has prepared, so that a query costs one round trip. |
| [src/storage/service_cluster/locks.rs](../../../crates/adapters/src/storage/service_cluster/locks.rs) | Which records a transaction locks, and in which order. |
| [src/storage/service_cluster/manager.rs](../../../crates/adapters/src/storage/service_cluster/manager.rs) | What Patroni says about the server this process is connected to. It is asked when a term begins and from time to time for the health report, never inside a transaction. The answers are read by pure functions, and whatever is missing or unclear counts as no answer. |
| [src/storage/service_cluster/meter.rs](../../../crates/adapters/src/storage/service_cluster/meter.rs) | What the operators see of the store: the refusals of the database in the log, and how often and how long it is used. |
| [src/storage/service_cluster/objects/keys.rs](../../../crates/adapters/src/storage/service_cluster/objects/keys.rs) | The key a place is opened with. It is fixed in the deployment, or it ends and is fetched again from a file or a program, in the form cloud tools give it (`credential_process`). Keys travel over stdin, never in arguments, named files or logs. |
| [src/storage/service_cluster/objects/parts.rs](../../../crates/adapters/src/storage/service_cluster/objects/parts.rs) | A large file goes in parts, so that a line that breaks costs one part and not everything. |
| [src/storage/service_cluster/objects/tests.rs](../../../crates/adapters/src/storage/service_cluster/objects/tests.rs) | `ADDRESS`、`Place`、`new` |
| [src/storage/service_cluster/objects.rs](../../../crates/adapters/src/storage/service_cluster/objects.rs) | Content-addressed S3 objects in one place. The system `curl` signs and sends the requests. Loopback or HTTPS only. A transfer has no total limit: it ends when nothing moves any more. |
| [src/storage/service_cluster/policy.rs](../../../crates/adapters/src/storage/service_cluster/policy.rs) | The rules of a scope that change while it runs. Every transaction learns their revision with the gate and reads them only if this process does not know that revision yet, so a change counts for whoever begins after it, in every process, and costs the others nothing. |
| [src/storage/service_cluster/registry.rs](../../../crates/adapters/src/storage/service_cluster/registry.rs) | What only the release registry and the nodes ask of the store. |
| [src/storage/service_cluster/retention.rs](../../../crates/adapters/src/storage/service_cluster/retention.rs) | What leaves the store after its time. The application may delete nothing itself: the functions of the schema do it, and each of them checks the conditions again. |
| [src/storage/service_cluster/rounds.rs](../../../crates/adapters/src/storage/service_cluster/rounds.rs) | The rounds that wait for an agent, reduced to what tells whether one can be claimed. Looking for work happens at every wake-up of every executor and at every health report, so nothing here hands out an input, a specification, a context or a delivery, however many rounds are waiting. |
| [src/storage/service_cluster/settings.rs](../../../crates/adapters/src/storage/service_cluster/settings.rs) | What can be said about the database of a deployment file before anybody connects to it. |
| [src/storage/service_cluster/term.rs](../../../crates/adapters/src/storage/service_cluster/term.rs) | The term of a primary that a high-availability manager may replace while the service runs. |
| [src/storage/service_cluster/versions.rs](../../../crates/adapters/src/storage/service_cluster/versions.rs) | The versions of the runtime schema. `migrate` is the only code that changes it: it runs as the schema owner, one transaction per version, so an interrupted run goes on where it stopped. Every other process only checks that it knows the version it finds. |
| [src/storage/service_cluster.rs](../../../crates/adapters/src/storage/service_cluster.rs) | Short per-conflict-domain transactions. Handlers and object I/O run outside these locks. |
| [src/storage/sql_rows.rs](../../../crates/adapters/src/storage/sql_rows.rs) | `columns`、`load_table`、`load_table_filtered` |
| [src/storage/sqlite_store.rs](../../../crates/adapters/src/storage/sqlite_store.rs) | `SqliteStore`、`HistoryCursor`、`due` |
| [src/storage/store_impls/catalog.rs](../../../crates/adapters/src/storage/store_impls/catalog.rs) | `work_configuration_view`、`standard_work_snapshot`、`encode_runtime_record` |
| [src/storage/store_impls/entity.rs](../../../crates/adapters/src/storage/store_impls/entity.rs) | `purge_domain_work`、`finish_domain_work_purges`、`operational_read` |
| [src/storage/store_impls/resource.rs](../../../crates/adapters/src/storage/store_impls/resource.rs) | `replay_commit`、`read_resources`、`submit_changes` |
| [src/storage/store_impls/runtime.rs](../../../crates/adapters/src/storage/store_impls/runtime.rs) | `has_pending_tool_calls`、`provider_tool_intent_page`、`provider_poll_page` |
| [src/storage/store_impls/workflow.rs](../../../crates/adapters/src/storage/store_impls/workflow.rs) | `orchestration_summary`、`orchestration_history`、`orchestration_history_member` |
| [src/telemetry/journal.rs](../../../crates/adapters/src/telemetry/journal.rs) | The log of a production process. One event is one line on standard error: JSON for a machine, or words for a person at a terminal. The names of events and fields are stable. A line never holds what a request, a file or a model says, and no credential. |
| [src/telemetry/metrics.rs](../../../crates/adapters/src/telemetry/metrics.rs) | Counters of this process, in the text format of Prometheus. Every family is listed here with what it means. A label only has values that the program or the deployment names: never a request, a person, a digest or a text from outside. |
| [src/telemetry/mod.rs](../../../crates/adapters/src/telemetry/mod.rs) | What a process of the production cluster tells its operators: one line for every event, and counters that a monitoring system collects. |
| [src/workflow/domain_entity_page.rs](../../../crates/adapters/src/workflow/domain_entity_page.rs) | [SQLite、资源提交与产物文件](storage-and-source-codecs.md)（SQL 层领域实体筛选排序分页与工作流状态） |
| [src/workflow/execution_read.rs](../../../crates/adapters/src/workflow/execution_read.rs) | [SQLite、资源提交与产物文件](storage-and-source-codecs.md)（单快照有界执行页读取） |
| [src/workflow/improvement_executions.rs](../../../crates/adapters/src/workflow/improvement_executions.rs) | Project-scoped, read-only RSI projection. Page by root, never by finding.request_id: re-diagnosis replaces that pointer, but not the earlier request or its receipt. |
| [src/workflow/operational_reads.rs](../../../crates/adapters/src/workflow/operational_reads.rs) | [SQLite、资源提交与产物文件](storage-and-source-codecs.md) |
| [src/workflow/operations.rs](../../../crates/adapters/src/workflow/operations.rs) | Read-only project operations, keyed by accepted root rather than execution attempts. All local facts (including the usage page) share one read snapshot. |
| [src/workflow/read_models.rs](../../../crates/adapters/src/workflow/read_models.rs) | [SQLite、资源提交与产物文件](storage-and-source-codecs.md)（索引化展示读模型） |
| [src/workflow/scheduling_read.rs](../../../crates/adapters/src/workflow/scheduling_read.rs) | [SQLite、资源提交与产物文件](storage-and-source-codecs.md) |
| [src/workflow/step_facts.rs](../../../crates/adapters/src/workflow/step_facts.rs) | [SQLite、资源提交与产物文件](storage-and-source-codecs.md)（未完成流程的步骤汇总，按记录摘要记住，供调度提示和工作台计数） |
| [src/workflow/step_facts_tests.rs](../../../crates/adapters/src/workflow/step_facts_tests.rs) | 工作台计数与逐步骤统计一致，并随提交更新 |
| [src/workflow/workflow_details.rs](../../../crates/adapters/src/workflow/workflow_details.rs) | [SQLite、资源提交与产物文件](storage-and-source-codecs.md) |
| [src/workflow/workflow_events.rs](../../../crates/adapters/src/workflow/workflow_events.rs) | [SQLite、资源提交与产物文件](storage-and-source-codecs.md) |
| [src/workflow/workflow_intents.rs](../../../crates/adapters/src/workflow/workflow_intents.rs) | [SQLite、资源提交与产物文件](storage-and-source-codecs.md) |
| [src/workflow/workflow_observations.rs](../../../crates/adapters/src/workflow/workflow_observations.rs) | [SQLite、资源提交与产物文件](storage-and-source-codecs.md)（终态账本与已停止 worker 证据读取） |
| [src/workflow/workflow_projection.rs](../../../crates/adapters/src/workflow/workflow_projection.rs) | [SQLite、资源提交与产物文件](storage-and-source-codecs.md)（事务性展示投影元数据） |
| [src/workflow/workflow_readers.rs](../../../crates/adapters/src/workflow/workflow_readers.rs) | [SQLite、资源提交与产物文件](storage-and-source-codecs.md) |
| [src/workflow/workflow_stop_events.rs](../../../crates/adapters/src/workflow/workflow_stop_events.rs) | [SQLite、资源提交与产物文件](storage-and-source-codecs.md)（正常终态与停止证明事件识别） |
| [tests/advisory_read_bounds.rs](../../../crates/adapters/tests/advisory_read_bounds.rs) | [SQLite、资源提交与产物文件](storage-and-source-codecs.md)（有界只读查询边界测试） |
| [tests/agent_capabilities.rs](../../../crates/adapters/tests/agent_capabilities.rs) | [Harness 协议与 Docker 容器](harness-and-protocols.md)（Agent 工具调用与权限能力测试） |
| [tests/builtin_extensions.rs](../../../crates/adapters/tests/builtin_extensions.rs) | Extensions that ship with the Host are enabled at start by the release key compiled into it, without an operator's review, and an operator can still switch one off. |
| [tests/catalog_commit_cache.rs](../../../crates/adapters/tests/catalog_commit_cache.rs) | [出厂配置嵌入与全局目录](factory-and-configuration.md) |
| [tests/collection_versions.rs](../../../crates/adapters/tests/collection_versions.rs) | [SQLite、资源提交与产物文件](storage-and-source-codecs.md)（SQLite 集合版本令牌并发测试） |
| [tests/configuration_catalog.rs](../../../crates/adapters/tests/configuration_catalog.rs) | [出厂配置嵌入与全局目录](factory-and-configuration.md) |
| [tests/configuration_changes.rs](../../../crates/adapters/tests/configuration_changes.rs) | [出厂配置嵌入与全局目录](factory-and-configuration.md)（配置变更预览与提交测试） |
| [tests/configuration_resources.rs](../../../crates/adapters/tests/configuration_resources.rs) | [出厂配置嵌入与全局目录](factory-and-configuration.md)（配置资源版本化测试） |
| [tests/configuration_simplification.rs](../../../crates/adapters/tests/configuration_simplification.rs) | [凭据与权限后端](credentials-and-permissions.md)（Profile 权限、安装输入与工作流调度契约测试） |
| [tests/conversations.rs](../../../crates/adapters/tests/conversations.rs) | [Harness 协议与 Docker 容器](harness-and-protocols.md)（会话并发预留与取消测试） |
| [tests/credential_updates.rs](../../../crates/adapters/tests/credential_updates.rs) | [凭据与权限后端](credentials-and-permissions.md) |
| [tests/dataset_preflight.rs](../../../crates/adapters/tests/dataset_preflight.rs) | [出厂配置嵌入与全局目录](factory-and-configuration.md) |
| [tests/dataset_upgrade.rs](../../../crates/adapters/tests/dataset_upgrade.rs) | A data set initialised by an older kernel is opened by a newer one. |
| [tests/delivery_migration.rs](../../../crates/adapters/tests/delivery_migration.rs) | [存储生命周期、归档与维护](storage-lifecycle-and-maintenance.md)（离线交付传输迁移校验） |
| [tests/directory_publication.rs](../../../crates/adapters/tests/directory_publication.rs) | [领域包管理与跨项目经验索引](domain-packages-and-experience.md)（派生目录快照发布测试） |
| [tests/docker_resources.rs](../../../crates/adapters/tests/docker_resources.rs) | [Harness 协议与 Docker 容器](harness-and-protocols.md) |
| [tests/entities_create.rs](../../../crates/adapters/tests/entities_create.rs) | [SQLite、资源提交与产物文件](storage-and-source-codecs.md)（内核平台工具 `entities.create` 集成测试） |
| [tests/experience_directory.rs](../../../crates/adapters/tests/experience_directory.rs) | [领域包管理与跨项目经验索引](domain-packages-and-experience.md) |
| [tests/experience_imports.rs](../../../crates/adapters/tests/experience_imports.rs) | [领域包管理与跨项目经验索引](domain-packages-and-experience.md)（只增历史经验导入测试） |
| [tests/extension_maintenance.rs](../../../crates/adapters/tests/extension_maintenance.rs) | Separate integration binary: the registry is process scoped. |
| [tests/extension_spi.rs](../../../crates/adapters/tests/extension_spi.rs) | End-to-end verification of the executable L1 Platform Extension SPI. Exercises `PlatformExtension`, `WorkspaceLeaseProvider`, `ExtensionStateStore`, `CoreInputProvider`, `HookDispatcher`, `ProvidedInput`, and `core_adapters` without modifying `devdesk-core`. |
| [tests/frozen_history_performance.rs](../../../crates/adapters/tests/frozen_history_performance.rs) | [存储生命周期、归档与维护](storage-lifecycle-and-maintenance.md)（只读冷历史编解码基准） |
| [tests/governance.rs](../../../crates/adapters/tests/governance.rs) | [出厂配置嵌入与全局目录](factory-and-configuration.md)（配置治理集成测试） |
| [tests/improvement_findings.rs](../../../crates/adapters/tests/improvement_findings.rs) | The improvement observer on a real project database: what it raises, that reading the same events again changes nothing, and that it leaves business records alone. |
| [tests/intake.rs](../../../crates/adapters/tests/intake.rs) | [领域包管理与跨项目经验索引](domain-packages-and-experience.md)（`intake-register` 非工程领域端到端验证） |
| [tests/integration_operations.rs](../../../crates/adapters/tests/integration_operations.rs) | [HTTP、MCP、OAuth 与 Skill 接入](external-integrations.md) |
| [tests/lessons.rs](../../../crates/adapters/tests/lessons.rs) | Personal lessons on a real project database: authoritative records, immutable use and outcome facts, indexed retrieval, ranking and the rejection of pre-v66 databases. |
| [tests/lint_reference.rs](../../../crates/adapters/tests/lint_reference.rs) | A long step result can be submitted by reference to a value the same step execution validated with spec.lint; nothing else resolves. |
| [tests/manager_workspace.rs](../../../crates/adapters/tests/manager_workspace.rs) | [SQLite、资源提交与产物文件](storage-and-source-codecs.md)（经理工作台与脚本化编排测试） |
| [tests/materialization_receipts.rs](../../../crates/adapters/tests/materialization_receipts.rs) | [SQLite、资源提交与产物文件](storage-and-source-codecs.md) |
| [tests/model_providers.rs](../../../crates/adapters/tests/model_providers.rs) | [运行环境准备与验证](runtime-preparation.md) |
| [tests/orchestration.rs](../../../crates/adapters/tests/orchestration.rs) | [SQLite、资源提交与产物文件](storage-and-source-codecs.md)（编排控制权与停止核对集成测试） |
| [tests/peer_network.rs](../../../crates/adapters/tests/peer_network.rs) | Exercise the production network adapter with short-lived local certificates. |
| [tests/permission_profiles.rs](../../../crates/adapters/tests/permission_profiles.rs) | [凭据与权限后端](credentials-and-permissions.md) |
| [tests/permissions.rs](../../../crates/adapters/tests/permissions.rs) | [凭据与权限后端](credentials-and-permissions.md) |
| [tests/phase4_l2_capabilities.rs](../../../crates/adapters/tests/phase4_l2_capabilities.rs) | Phase 4 acceptance tests: 1. Domain Protocol v3 declarative `integration_template` + mock ERP/WMS HTTP server 2. Unified Intent-First timeout auto-reconcile (read-only GET, never retries POST) + `operation_evidence` witnessing 3. 5,000+ SKU `domain_entity_index` SQL index lookups (exact, prefix, numeric range) 4. OCC-protected atomic `entities.patch` stock deduction + `artifact_fields` validation 5. Built-in non-Git file workspace extension (`core.workspace/1`) |
| [tests/phase5_scale_and_trust.rs](../../../crates/adapters/tests/phase5_scale_and_trust.rs) | Phase 5 acceptance tests: 1. 20 concurrent Domain Protocol v3 packages activated & queried simultaneously 2. Persistent `DomainWorkerPool` concurrent multiplexing across 20 domains (warm reuse + LRU eviction + zero cross-domain blocking during hot upgrade) 3. Cross-runtime Ed25519 signature verification (Node.js `sdk/domain/lib/sign.mjs` -> Rust RFC 8032 verifier) 4. Install-time permission review (`review_digest` TOCTOU guard, `require_trusted_signature`, single-byte tamper rejection) |
| [tests/project_creation.rs](../../../crates/adapters/tests/project_creation.rs) | [SQLite、资源提交与产物文件](storage-and-source-codecs.md)（项目元数据原子准入测试） |
| [tests/project_reservations.rs](../../../crates/adapters/tests/project_reservations.rs) | [SQLite、资源提交与产物文件](storage-and-source-codecs.md)（项目身份预留幂等测试） |
| [tests/project_standards.rs](../../../crates/adapters/tests/project_standards.rs) | [出厂配置嵌入与全局目录](factory-and-configuration.md)（项目规范不可变快照测试） |
| [tests/publication_retry.rs](../../../crates/adapters/tests/publication_retry.rs) | [存储生命周期、归档与维护](storage-lifecycle-and-maintenance.md)（离线发布重试恢复回归） |
| [tests/read_models.rs](../../../crates/adapters/tests/read_models.rs) | [SQLite、资源提交与产物文件](storage-and-source-codecs.md) |
| [tests/resource_commits.rs](../../../crates/adapters/tests/resource_commits.rs) | [SQLite、资源提交与产物文件](storage-and-source-codecs.md) |
| [tests/runtime_registry.rs](../../../crates/adapters/tests/runtime_registry.rs) | [运行环境准备与验证](runtime-preparation.md) |
| [tests/runtime_resources.rs](../../../crates/adapters/tests/runtime_resources.rs) | [运行环境准备与验证](runtime-preparation.md) |
| [tests/schema_contracts.rs](../../../crates/adapters/tests/schema_contracts.rs) | [出厂配置嵌入与全局目录](factory-and-configuration.md)（全量 Schema 与定义离线往返校验） |
| [tests/service_cluster.rs](../../../crates/adapters/tests/service_cluster.rs) | The cluster store against a real PostgreSQL. `DEVDESK_TEST_POSTGRES` names a database this suite may write to; every test uses its own scope. |
| [tests/settings_concurrency.rs](../../../crates/adapters/tests/settings_concurrency.rs) | [SQLite、资源提交与产物文件](storage-and-source-codecs.md)（全局设置并发版本控制测试） |
| [tests/source_revision_identity.rs](../../../crates/adapters/tests/source_revision_identity.rs) | Ordinary imports of an identity and revision are idempotent only for identical content. |
| [tests/standard_snapshots.rs](../../../crates/adapters/tests/standard_snapshots.rs) | [出厂配置嵌入与全局目录](factory-and-configuration.md)（规范快照与采用合同测试） |
| [tests/state_bindings.rs](../../../crates/adapters/tests/state_bindings.rs) | The state binding rule has a second implementation in the SDK (`checkStateBindings` in sdk/domain/lib/package.mjs). Both judge the same table; see sdk/domain/tests/state-bindings.test.mjs. |
| [tests/support/adoption_restart.rs](../../../crates/adapters/tests/support/adoption_restart.rs) | Stop the real SQLite writer after each durable boundary, before the caller can observe success. Only the provider observations come from a fixture. |
| [tests/support/agent_messages.rs](../../../crates/adapters/tests/support/agent_messages.rs) | Two native workers, a real SQLite project and real tool admission. The deterministic harness substitutes only the provider, never the mailbox. |
| [tests/support/appended_repair.rs](../../../crates/adapters/tests/support/appended_repair.rs) | 已合入的工作被整体评审驳回：主管只用平台给出的动作追加修复，第一轮和以后各轮都不需要人。 |
| [tests/support/approval_fixture.rs](../../../crates/adapters/tests/support/approval_fixture.rs) | `approval_flows`、`approval_cases`、`broken_handoff` |
| [tests/support/auto_plan.rs](../../../crates/adapters/tests/support/auto_plan.rs) | V10–12. Exercise the real start command, native control channel and durable leases. |
| [tests/support/contended_store.rs](../../../crates/adapters/tests/support/contended_store.rs) | A store in which another change wins once, just before a command that has already sealed its files is admitted. |
| [tests/support/control_modes.rs](../../../crates/adapters/tests/support/control_modes.rs) | V17. Compare identical public control requests without ticking the selected driver. |
| [tests/support/decision_principals.rs](../../../crates/adapters/tests/support/decision_principals.rs) | D13 exercises real workflow writes and durable SQLite receipts. |
| [tests/support/diagnosis.rs](../../../crates/adapters/tests/support/diagnosis.rs) | Real project configuration, authority, source commands and Agent receipts. The deterministic reader supplies only a proposed diagnosis, never a grant. |
| [tests/support/feature_intake.rs](../../../crates/adapters/tests/support/feature_intake.rs) | A09. The model asks for evidence and echoes only the files actually supplied in its continuation. The policy, published proposal, registration tool, Feature schema, storage and delivery launch are the production paths. |
| [tests/support/finding_triage.rs](../../../crates/adapters/tests/support/finding_triage.rs) | From an observed trouble to a judged finding: rules, the read-only diagnosis and the operator. The deterministic reader answers in place of the model. |
| [tests/support/header_reuse.rs](../../../crates/adapters/tests/support/header_reuse.rs) | The scheduler reads the header of every open workflow on each pass, and a pass follows every event. An instance that did not change is not decoded again. |
| [tests/support/improvement_matching.rs](../../../crates/adapters/tests/support/improvement_matching.rs) | T01/T02. Real project grants, publication, admission, replay and scoped SQLite reads. |
| [tests/support/join_amendment.rs](../../../crates/adapters/tests/support/join_amendment.rs) | A root whose delegations are all signed off may re-plan its join step in place: the blocked call takes one more argument reference, everything finished before it stays, and the amended step and what follows it run again. The ledger, root store and plan-change path are the production ones; only the tool call itself is the generic capture tool. |
| [tests/support/manager_actions.rs](../../../crates/adapters/tests/support/manager_actions.rs) | What a manager is offered, how it learns of new messages inside its turn, and what happens when a turn moves nothing or a worker's reply is defective. The manager and the workers are scripts: they only use what the platform hands them. |
| [tests/support/manager_adoption.rs](../../../crates/adapters/tests/support/manager_adoption.rs) | The manager itself moves its run to the configuration the project saved since. Nobody takes the run over: it is offered, previewed, submitted and applied by the platform. |
| [tests/support/manager_corrections.rs](../../../crates/adapters/tests/support/manager_corrections.rs) | A manager that does not agree with an offered repeat says so and stops, and a word of the operator reaches the steps a rework has already lined up. |
| [tests/support/manager_replay.rs](../../../crates/adapters/tests/support/manager_replay.rs) | The recorded misuse of the last pilot, one entry at a time. The tests run over the files, so a record added later is replayed without a new test. |
| [tests/support/mod.rs](../../../crates/adapters/tests/support/mod.rs) | 集成测试共享夹具与 Docker 安装内容 ID 冻结辅助 |
| [tests/support/native_context_recovery.rs](../../../crates/adapters/tests/support/native_context_recovery.rs) | Real context admission and SQLite, with only reader/provider I/O substituted. |
| [tests/support/parallel_calls.rs](../../../crates/adapters/tests/support/parallel_calls.rs) | `MovedController`、`root`、`snapshot` |
| [tests/support/peer_learning.rs](../../../crates/adapters/tests/support/peer_learning.rs) | Cross-project approval and paired-evaluation policy admission against two real stores. |
| [tests/support/phase_gate.rs](../../../crates/adapters/tests/support/phase_gate.rs) | Generic phase with two independently named results and a post-approval tool. The reviewer is a scripted native Harness. The test exercises the Host's dispatch, typed deliveries and human decisions, not model quality. |
| [tests/support/platform_acceptance.rs](../../../crates/adapters/tests/support/platform_acceptance.rs) | What the platform ran itself it also accepts, when its rules hold. The manager is asked for judgement, not to confirm what was already checked. |
| [tests/support/platform_release.rs](../../../crates/adapters/tests/support/platform_release.rs) | Local V08/V09/V16. The package and external observations are deterministic. Request, registration, delivery, review, feedback and cold read use the real engine. |
| [tests/support/provider_waits.rs](../../../crates/adapters/tests/support/provider_waits.rs) | Provider quota and throttle refusals: who waits, for how long, and what a wait costs. The provider is scripted with the typed events the Harness adapters produce, and time is a clock the test moves. No model, network or real waiting is involved. |
| [tests/support/remote_messages.rs](../../../crates/adapters/tests/support/remote_messages.rs) | Two independent databases, keys, listeners and native harnesses. The fault shim drops only a successful reply after the remote transaction is durable. |
| [tests/support/review_fields.rs](../../../crates/adapters/tests/support/review_fields.rs) | A review report carries the kernel's check results plus whatever its delivery declares. |
| [tests/support/runtime_adoption.rs](../../../crates/adapters/tests/support/runtime_adoption.rs) | A person resumes a run after the project saved another harness and model. The provider is scripted, so the only difference between two runs is the configuration. |
| [tests/support/scoped_segments.rs](../../../crates/adapters/tests/support/scoped_segments.rs) | Real bilateral Agent turns, durable grants, original commands and SQLite. |
| [tests/support/segment_actions.rs](../../../crates/adapters/tests/support/segment_actions.rs) | `unowned_result_requires_acceptance_before_the_manager_can_sleep`、`delegated_completion_must_fit_the_finite_operation_budget`、`overlapping_delegations_share_one_exact_human_request` |
| [tests/support/silent_approval.rs](../../../crates/adapters/tests/support/silent_approval.rs) | Runs a person submitted as silent. The manager script only copies what the platform offers; the opinion comes from a stand-in Host whose answer each test sets. |
| [tests/support/step_context.rs](../../../crates/adapters/tests/support/step_context.rs) | What a step is told about the work around it, when it starts and again when it resumes. The Agent is scripted; no model or container is involved. |
| [tests/support/step_exits.rs](../../../crates/adapters/tests/support/step_exits.rs) | Every state a step can be in has an exit: the platform moves it, its manager has a call that works, or a named person is told. The matrix is executor by status by failure by retry budget by driver, and every call the list offers is really submitted. |
| [tests/support/superseded_decisions.rs](../../../crates/adapters/tests/support/superseded_decisions.rs) | A request to sign one execution ends with that execution. Rework, a plan change or cancellation must not leave an approval that nobody can answer. |
| [tests/tool_integrations.rs](../../../crates/adapters/tests/tool_integrations.rs) | [HTTP、MCP、OAuth 与 Skill 接入](external-integrations.md) |
| [tests/v65_entity_recovery.rs](../../../crates/adapters/tests/v65_entity_recovery.rs) | Integration test for v65 project DB: domain_entity-owned workflows, entities.create, host restart recovery, cancel, rework, and concurrent entity commits. |
| [tests/wave2_wasm_and_external_l1.rs](../../../crates/adapters/tests/wave2_wasm_and_external_l1.rs) | Wave 2 acceptance tests: - E1: In-process `wasmi` WASM domain worker backend (100 concurrent domains, sub-millisecond cold-start/dispatch, bounded LRU cache, fuel infinite-loop trap, 128 MiB memory cap, zero-import WASI/host rejection, and end-to-end `.wasm` Domain Protocol v3 package). - E3: Signed out-of-process L1 extension dynamic loading protocol (`ExternalProcessExtension`: Ed25519 trust verification, SHA-256 tamper detection, TOCTOU `review_digest`, JSON-RPC handshake, and live `devdesk_core::PlatformExtension` SPI execution without host rebuild). |
| [tests/workflow_performance.rs](../../../crates/adapters/tests/workflow_performance.rs) | [存储生命周期、归档与维护](storage-lifecycle-and-maintenance.md)（opt-in 组件性能测试） |
| [tests/workflow_progress.rs](../../../crates/adapters/tests/workflow_progress.rs) | [SQLite、资源提交与产物文件](storage-and-source-codecs.md)（工作流进度读模型夹具测试） |
| [tests/workflow_resource_concurrency.rs](../../../crates/adapters/tests/workflow_resource_concurrency.rs) | [SQLite、资源提交与产物文件](storage-and-source-codecs.md)（工作流资源并发与读者验收测试） |
| [tests/workflow_storage_scaling.rs](../../../crates/adapters/tests/workflow_storage_scaling.rs) | [SQLite、资源提交与产物文件](storage-and-source-codecs.md) |
| [tests/workflows.rs](../../../crates/adapters/tests/workflows.rs) | [SQLite、资源提交与产物文件](storage-and-source-codecs.md)（工作流端到端状态机集成测试） |
| [tests/worktree_receipt_concurrency.rs](../../../crates/adapters/tests/worktree_receipt_concurrency.rs) | [SQLite、资源提交与产物文件](storage-and-source-codecs.md)（SQLite 工作副本回执并发提交测试；真实 Git 实现测试见 [engineering-adapters](../devdesk-engineering-adapters/git-and-github.md)） |

<!-- crate-files:end -->
