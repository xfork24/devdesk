# `devdesk-domain` 文件索引

返回 [domain 概览](overview.md)。本表用于按文件名定位源码，模块关系见概览中的专题。

由 `python3 scripts/check/check-docs.py --write` 维护；保留已有的人工专题链接。

<!-- crate-files:start -->

| 文件 | 阅读入口或源码职责 |
|---|---|
| [Cargo.toml](../../../crates/domain/Cargo.toml) | Crate 清单（纯领域依赖，无 I/O / 异步运行时） |
| [src/agent_context.rs](../../../crates/domain/src/agent_context.rs) | Versioned, read-only context access shared by every Agent identity. |
| [src/agent_task.rs](../../../crates/domain/src/agent_task.rs) | Constants shared by the canonical Workflow task renderer. |
| [src/agents/agents.rs](../../../crates/domain/src/agents/agents.rs) | Agent identity/revisions are independent of runtime installation and model preferences. |
| [src/agents/conversation.rs](../../../crates/domain/src/agents/conversation.rs) | Discussion is a persistent domain workflow, independent of engineering Attempts and Runs. |
| [src/agents/experience.rs](../../../crates/domain/src/agents/experience.rs) | Portable observations have a closed vocabulary. Free text, locators and source ids stay local. |
| [src/agents/lesson.rs](../../../crates/domain/src/agents/lesson.rs) | Distilled personal lessons: small, many, retrieved per task. A lesson is not a personal method: it is never inlined into the Skill, only offered as read-only context. |
| [src/agents/messages.rs](../../../crates/domain/src/agents/messages.rs) | Bounded, bilateral discussions. Acknowledging a letter, accepting a delegation and finishing the admitted work are three different facts. |
| [src/agents/observations.json](../../../crates/domain/src/agents/observations.json) | src/agents/observations.json |
| [src/configuration/agent_rsi.rs](../../../crates/domain/src/configuration/agent_rsi.rs) | Agent-level choice of personal improvement protocol. Asset grants remain project-owned. |
| [src/configuration/configuration.rs](../../../crates/domain/src/configuration/configuration.rs) | Independent configuration resources and explicit workflow specifications. |
| [src/configuration/configuration_graph.rs](../../../crates/domain/src/configuration/configuration_graph.rs) | Typed source edges. Free text, literal inputs and example JSON never create dependencies. |
| [src/configuration/configuration_usages.rs](../../../crates/domain/src/configuration/configuration_usages.rs) | Read-only reverse references derived from exact source revisions. |
| [src/configuration/governance.rs](../../../crates/domain/src/configuration/governance.rs) | Versioned configuration and executable workflow contracts. No I/O. |
| [src/configuration/records.rs](../../../crates/domain/src/configuration/records.rs) | The configuration records of one state. Copying a state copies pointers; a record is copied when somebody changes it, so no state ever sees a change that was made to another. |
| [src/configuration/source.rs](../../../crates/domain/src/configuration/source.rs) | Canonical source revisions and transient execution views. |
| [src/configuration/standards.rs](../../../crates/domain/src/configuration/standards.rs) | Immutable normative source selections. Consumers and execution facts are not part of a Standard. |
| [src/configuration/template_catalog.rs](../../../crates/domain/src/configuration/template_catalog.rs) | Directory membership is independent of immutable configuration and execution history. |
| [src/delivery/artifact.rs](../../../crates/domain/src/delivery/artifact.rs) | Exact identity and immutable bytes for a prepared local file seal. |
| [src/delivery/deliverable.rs](../../../crates/domain/src/delivery/deliverable.rs) | Reusable deliverable types and exact producer/consumer declarations. |
| [src/delivery/row_coverage.rs](../../../crates/domain/src/delivery/row_coverage.rs) | `declares`、`RowCoverage`、`RowSource` |
| [src/delivery/spec_checks.rs](../../../crates/domain/src/delivery/spec_checks.rs) | Bounded structural checks and evidence locations. No environment or execution claims. |
| [src/error/mod.rs](../../../crates/domain/src/error/mod.rs) | Domain errors and retry disposition shared by all execution layers. |
| [src/execution/execution.rs](../../../crates/domain/src/execution/execution.rs) | Versioned runtime definitions and concrete execution instances. |
| [src/execution/execution_recipe.rs](../../../crates/domain/src/execution/execution_recipe.rs) | Configurable immutable runtime inputs; labels never determine protocol compatibility. |
| [src/execution/integrations.rs](../../../crates/domain/src/execution/integrations.rs) | Versioned integration contracts. No network, filesystem or provider calls. |
| [src/execution/provider_limit.rs](../../../crates/domain/src/execution/provider_limit.rs) | A model provider's refusal, as the Harness adapter observed it, and the wait the Host holds for it. Pure values and time arithmetic; the caller supplies the clock. |
| [src/execution/runtime.rs](../../../crates/domain/src/execution/runtime.rs) | Shared runtime identities. Registering an artifact does not certify authentication or execution. |
| [src/execution/service_step.rs](../../../crates/domain/src/execution/service_step.rs) | Portable domain-service decisions. No lease, workspace, storage or wall clock. |
| [src/lib.rs](../../../crates/domain/src/lib.rs) | [domain 概览](overview.md)（汇总导出各模块，`valid_dag`） |
| [src/model_provider.rs](../../../crates/domain/src/model_provider.rs) | Model routing is independent of the Harness identity. No credentials or I/O live here. Provider rosters, endpoints and capacities are configuration instances resolved from state; this module only defines the concepts and the pure rules over supplied facts. |
| [src/model_usage.rs](../../../crates/domain/src/model_usage.rs) | Provider counters. Cached reads/writes are subsets of input, reasoning is part of output. |
| [src/permission_profile.rs](../../../crates/domain/src/permission_profile.rs) | Versioned permission profiles and exact runtime bindings. |
| [src/permissions/permission.rs](../../../crates/domain/src/permissions/permission.rs) | Versioned access policies. Container isolation and approval are separate concerns. |
| [src/records/mod.rs](../../../crates/domain/src/records/mod.rs) | Project state and the records shared across configuration and runtime. |
| [src/workflow/appended_repair.rs](../../../crates/domain/src/workflow/appended_repair.rs) | 已合入的工作不能重做。返工策略声明的步骤在这里照原样追加一轮：新一轮接在上一轮之后， 原执行、合入回执和评审门禁都不动。 |
| [src/workflow/approval_grant.rs](../../../crates/domain/src/workflow/approval_grant.rs) | Whose authority a silent run carries, and what a decision taken under it has to prove. A person grants it once; it has no expiry and ends only when a person revokes it. A decision under a grant is a manager's own act on someone's behalf: it is never stored, read or shown as that person's signature. |
| [src/workflow/auto_plan.rs](../../../crates/domain/src/workflow/auto_plan.rs) | A planner proposes a graph. Only the trusted compiler supplies executors and authority. |
| [src/workflow/improvement.rs](../../../crates/domain/src/workflow/improvement.rs) | The request owns execution facts. A policy revision grants authority, never progress. |
| [src/workflow/improvement_data.rs](../../../crates/domain/src/workflow/improvement_data.rs) | The typed view of an improvement request's stored facts. |
| [src/workflow/improvement_meta.rs](../../../crates/domain/src/workflow/improvement_meta.rs) | Recursion rules for improving the improvement machinery itself. |
| [src/workflow/mod.rs](../../../crates/domain/src/workflow/mod.rs) | Configuration-owned work, independent of business stages and role names. |
| [src/workflow/obligations.rs](../../../crates/domain/src/workflow/obligations.rs) | Obligations a base workflow places on a free-form agent-auto plan, judged by outcome. |
| [src/workflow/orchestration.rs](../../../crates/domain/src/workflow/orchestration.rs) | Harness orchestration authority and immutable execution decisions. |
| [src/workflow/paired_evaluation.rs](../../../crates/domain/src/workflow/paired_evaluation.rs) | Admission is a decision about one sealed suite, never a claim about future work. |
| [src/workflow/phases.rs](../../../crates/domain/src/workflow/phases.rs) | Planning units are separate from evidence-bearing operations. An authored phase permits one dispatch but never grants a new executor or bypasses a vote. |
| [src/workflow/structural_improvement.rs](../../../crates/domain/src/workflow/structural_improvement.rs) | A long-lived workflow improvement may refine explicitly delegated hand-offs. Executor rights, delivery contracts and required approvals stay with the source. |
| [src/workflow/tests.rs](../../../crates/domain/src/workflow/tests.rs) | `workflow`、`arbitrary_business_steps_inherit_roles_without_named_actions`、`ports_dependencies_tasks_and_resource_ranges_are_real_constraints` |
| [src/workflow/workflow_change.rs](../../../crates/domain/src/workflow/workflow_change.rs) | Typed changes and impact analysis; no external actions or state mutations. |
| [src/workflow/workflow_driver.rs](../../../crates/domain/src/workflow/workflow_driver.rs) | Data policies for the installed workflow scheduling primitive. |
| [src/workflow/workflow_failure.rs](../../../crates/domain/src/workflow/workflow_failure.rs) | Failure facts describe a trusted boundary observation, never a model's retry suggestion. |
| [src/workflow/workflow_time.rs](../../../crates/domain/src/workflow/workflow_time.rs) | Explicit v1 limits for logical execution wall time and Human waiting. Legacy activity time remains a separate budget. No clock or environment I/O. |
| [src/workflow/workspace_mounts.rs](../../../crates/domain/src/workflow/workspace_mounts.rs) | A workspace snapshot in a step's inputs is a reference: without a mount the Agent sees an identifier and an empty directory. The base workflow shows which deliveries are mountable, so the compiler supplies the mount a planner left out instead of letting a step judge files it never received. |
| [tests/auto_plan.rs](../../../crates/domain/tests/auto_plan.rs) | `proposal`、`compose`、`goal_graph_is_closed_and_bounded` |
| [tests/structural_improvement.rs](../../../crates/domain/tests/structural_improvement.rs) | `scenario`、`node`、`preview` |

<!-- crate-files:end -->
