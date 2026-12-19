# E2E findings (running log)
Time zone UTC+8. Data dir ./data-e2e, Host :4318. Models: Pi + GLM 5.3 Flash everywhere (user-approved).

## Fixed
1. repo_prepare failed when dynamic plan omitted repository input -> `frozen_source` fallback (crates/engineering, test dynamic_plans_fall_back_to_the_frozen_root_request).
2. agent_auto compose planner cannot express platform semantics (tags, budgets, review/rework policies, completion rules): Run3/4 had no delegation block, 300s budgets, no review gating. Fix: ComposeContract.step_profiles/base_step_deliveries/review+rework policies, inherited by delivery type from the base workflow (crates/domain auto_plan.rs, crates/core auto_planning.rs; tests compose_inherits_*, compose_drops_*). Step profile also carries `completion` (remapped step keys).
3. Coordinator skill: v6..v10 (planning contract, exact input port names - missing `brief` input silently skips the outline-vs-brief platform check; stage must be "delivery"; never accept a review with non-empty missing; task requirements for outline/review/definition: no method=open blueprint items).
## Observed, not (yet) fixed
- Host process stuck at ~100% CPU, SIGTERM did not stop it (needed kill -9) after ~2h; storage_busy errors while it spun.
- GLM Flash sometimes returns truncated/no JSON envelope (feature agent flakiness); coordinator retries OK.
- Rework only possible while the review execution is AwaitingAcceptance. After accepting a review, upstream design defects found at H1 (delivery_modes mismatch, D12 method=open) cannot be reworked -> run must be restarted. Mitigated by completion rule inheritance + task requirements.
- confirmation_blocked recovery (direct step.rework) is refused when the plan declares rework_policies.
- Delegation authorization: DelegationAuthorizationPanel details only exist for failed steps; for a queued step blocked by dispatch the operator must bind services (service.bind x7), publish entry (workflow.delegation.publish on software project) and sign authorization via service interaction (approve), then wake the coordinator.
