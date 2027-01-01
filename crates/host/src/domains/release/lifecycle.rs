//! A managed domain delivery stays on the original root. Approval of a
//! definition never grants access to another project or to sample files.
use super::rules::Rule;
use super::*;
use devdesk_core::workflow_delegation::OfferBasis;
use devdesk_domain::{StepExecution, domain_entity_key};

fn managed_steps(steps: &[devdesk_domain::StepDefinition]) -> bool {
    steps.iter().any(|s| {
        matches!(
            &s.executor,
            devdesk_domain::StepExecutor::Tool { tool_ref, arguments, .. }
            // A store installs the factory catalog when it opens; without it nothing is selected.
            if devdesk_core::tool_selected("package.prepare.managed", Some(tool_ref.as_str()))
                .unwrap_or(false)
                && arguments.contains_key("definition")
        )
    })
}

pub(super) fn managed(root: &WorkflowHeaderFacts) -> bool {
    managed_steps(&root.instance.plan.document.steps)
}

mod definition_check;
mod draft_lint;
mod main_table;
mod operation_calls;
mod signed_workbook;
pub(super) use definition_check::{
    check_public_rejection_reasons, relevant, validate_cases, validate_definition,
};
#[cfg(test)]
pub(crate) use signed_workbook::{synthetic_generated_binding, synthetic_trial_binding};

pub(in crate::domains) fn prepare_delivery_lint(
    resources: &devdesk_core::extension_runtime::WorkflowResources,
    delivery_ref: &str,
    value: &Value,
) -> Result<(Option<Value>, Vec<String>)> {
    let steps = &resources.instance.plan.document.steps;
    if !managed_steps(steps) {
        return Ok((None, Vec::new()));
    }
    let output = steps.iter().any(|s| {
        s.node_id == resources.execution.node_id
            && s.outputs
                .values()
                .any(|port| port.delivery_ref == delivery_ref)
    });
    let draft = resources.execution.inputs.get("draft");
    draft_lint::prepare(draft, output, value)
}

// Bind validation to the exact port consumed by the frozen decision, never
// to a model's choice of field names or a hard-coded reviewer step name.
pub(in crate::domains) fn validate_delivery_port(
    resources: &devdesk_core::extension_runtime::WorkflowResources,
    port: &str,
    value: &Value,
) -> Result<()> {
    let execution = &resources.execution;
    for consumer in &resources.instance.plan.document.steps {
        if !consumer.tags.iter().any(|t| t == "decision-audit:findings") {
            continue;
        }
        if let Some(devdesk_domain::InputBinding::Source { source }) =
            consumer.inputs.get("findings")
            && source.step == execution.step
            && source.port == port
            && source.pointer.is_empty()
        {
            super::coverage::review(value)?;
        }
        if consumer.node_id == execution.node_id
            && port == "result"
            && let Some(audit) = execution.inputs.get("findings")
        {
            super::coverage::validate(audit, value)?;
        }
    }
    if port == "result" && states_verdicts(resources) {
        // The addenda are read from the delegation when the review is linted
        // and again when the build uses it.
        let definition = execution.inputs.get("definition").unwrap_or(&Value::Null);
        let naming =
            super::acceptance_criteria::requested_naming(resources.instance.inputs.get("request"));
        super::verdicts::check(value, &super::verdicts::signed(definition, naming), false)?;
    }
    if port == "result" {
        super::dispatch::check_report(
            &resources.instance.plan.document.steps,
            &execution.step,
            execution.inputs.get("candidate").unwrap_or(&Value::Null),
            value,
        )?;
        check_release_plan(
            &resources.instance.plan.document.steps,
            &execution.step,
            execution.inputs.get("candidate").unwrap_or(&Value::Null),
            value,
        )?;
    }
    Ok(())
}

/// H3 compares the plan with the tested candidate. Its author is told while it is still
/// writing, not after the round has ended.
fn check_release_plan(
    steps: &[devdesk_domain::StepDefinition],
    step: &str,
    candidate: &Value,
    plan: &Value,
) -> Result<()> {
    let decides = steps
        .iter()
        .any(|s| s.key == step && s.tags.iter().any(|t| t == "required-decision:release"));
    if decides && managed_steps(steps) && candidate["build_id"].is_string() {
        super::candidates::release_fields(candidate, plan)?;
    }
    Ok(())
}

pub(in crate::domains) fn lint_delivery(
    workspace: &Workspace,
    engine: &Engine,
    resources: &devdesk_core::extension_runtime::WorkflowResources,
    delivery_ref: &str,
    value: &Value,
) -> Result<Vec<String>> {
    if let Some(step) = resources
        .instance
        .plan
        .document
        .steps
        .iter()
        .find(|s| s.node_id == resources.execution.node_id)
    {
        for (port, spec) in &step.outputs {
            if spec.delivery_ref == delivery_ref
                && !spec.content_checks
                && let Err(error) = validate_delivery_port(resources, port, value)
            {
                return Ok(vec![error.message]);
            }
        }
    }
    let steps = &resources.instance.plan.document.steps;
    if !managed_steps(steps) || !definition_check::applies(value) {
        return review_issues(engine, resources, value);
    }
    Ok(definition_check::checked_issues(
        workspace,
        engine,
        &resources.instance.project_id,
        steps,
        &resources.execution,
        value,
    ))
}

/// What the manager needs to know about a design that waits to be accepted: it passed the
/// H1 rules, and the private cases in it are required there. A manager who does not know
/// that they never reach the implementer refuses a correct design.
pub(in crate::domains) fn result_facts(
    workspace: &Workspace,
    engine: &Engine,
    resources: &devdesk_core::extension_runtime::WorkflowResources,
) -> Result<Option<Value>> {
    let steps = &resources.instance.plan.document.steps;
    let Some(output) = resources.execution.outputs.get("result") else {
        return Ok(None);
    };
    if !managed_steps(steps) {
        return Ok(None);
    }
    let row = restored(engine, &one(engine.store.as_ref(), "governance", output)?)?;
    let value = &row.data["value"];
    if !definition_check::applies(value) {
        return Ok(None);
    }
    Ok(Some(design_facts(
        value,
        &definition_check::checked_issues(
            workspace,
            engine,
            &resources.instance.project_id,
            steps,
            &resources.execution,
            value,
        ),
    )))
}

/// The same for a step that works from the design. The H1 Spec forbids private answers in
/// what the signing step writes, and also asks it to copy the design word for word.
pub(in crate::domains) fn input_facts(
    resources: &devdesk_core::extension_runtime::WorkflowResources,
) -> Option<Value> {
    managed_steps(&resources.instance.plan.document.steps)
        .then(|| private_inputs(&resources.execution.inputs))
        .flatten()
}

fn private_inputs(inputs: &std::collections::BTreeMap<String, Value>) -> Option<Value> {
    let names = inputs
        .iter()
        .filter(|(_, value)| definition_check::applies(value) && has_private_cases(value))
        .map(|(name, _)| name)
        .collect::<Vec<_>>();
    (!names.is_empty()).then(|| {
        json!({"inputs":names,"belongs_here":
            "这些输入的 verification.cases 含留验用例，连同封存文件的引用和预期值，是设计稿必填的内容（S13），不是泄露，也不需要移出。签署稿的 verification 与设计稿逐字一致，留验用例一并保留。规范中“不得包含留验答案”约束的是本步骤自己撰写的文字：摘要、覆盖结论、处置结论、委托说明和对外文案。交给研发时平台会剥离留验，含留验答案的委托会被拒绝。不要因此停下、退回设计或请求人处理"
        })
    })
}

fn has_private_cases(value: &Value) -> bool {
    value["verification"]["cases"]
        .as_array()
        .is_some_and(|cases| cases.iter().any(|case| case["kind"] == "holdout"))
}

fn design_facts(value: &Value, issues: &[String]) -> Value {
    let mut facts = json!({"rules":if issues.is_empty() {
        json!("平台已按 H1 规则核对本稿，全部通过")
    } else {
        json!(issues)
    }});
    if has_private_cases(value) {
        facts["belongs_here"] = json!(
            "留验用例连同封存文件的引用和预期值，是设计稿必填的内容（S13），不是泄露。本稿只在委托方内部流转。交给研发时平台会剥离留验，含留验答案的委托会被拒绝。不要因此退回或搁置"
        );
    }
    facts
}

/// A step whose frozen tag asks for a verdict on every acceptance criterion.
fn states_verdicts(resources: &devdesk_core::extension_runtime::WorkflowResources) -> bool {
    resources.instance.plan.document.steps.iter().any(|s| {
        s.node_id == resources.execution.node_id
            && s.tags.iter().any(|t| t == "review-verdicts:criteria")
    })
}

/// E6 with everything readable: the criteria of the delegation the reviewed
/// implementation names, its addenda included.
fn review_issues(
    engine: &Engine,
    resources: &devdesk_core::extension_runtime::WorkflowResources,
    value: &Value,
) -> Result<Vec<String>> {
    if !states_verdicts(resources) || value.get("criteria").is_none() {
        return Ok(Vec::new());
    }
    let inputs = &resources.execution.inputs;
    let wanted = super::verdicts::wanted(
        engine,
        inputs.get("definition").unwrap_or(&Value::Null),
        inputs.get("implementation").unwrap_or(&Value::Null),
        super::acceptance_criteria::requested_naming(resources.instance.inputs.get("request")),
    )?;
    Ok(super::verdicts::check(value, &wanted, true)
        .err()
        .map(|e| e.message)
        .into_iter()
        .collect())
}

/// Every H1 rule the signing draft of this step breaks.
pub(super) fn definition_issues(
    steps: &[devdesk_domain::StepDefinition],
    step: &StepExecution,
    value: &Value,
) -> Vec<String> {
    definition_check::issues(steps, &step.step, &step.inputs, value)
}

pub(super) fn decision_tag(unified: bool) -> &'static str {
    if unified {
        "required-decision:definition"
    } else {
        "required-decision:requirements"
    }
}

pub(super) fn authorization(engine: &Engine, root: &str, id: &str) -> Result<Option<Value>> {
    let row = match engine.read_domain_entity(id) {
        Err(e) if e.code == "not_found" => return Ok(None),
        other => other?,
    };
    let h = WorkflowHeaderFacts::read(engine, root)?;
    let mut refs = h
        .instance
        .plan
        .document
        .steps
        .iter()
        .filter(|s| {
            s.tags
                .iter()
                .any(|t| t == "decision-source:current-definition")
        })
        .flat_map(|s| &s.tags)
        .filter_map(|t| t.strip_prefix("delegation-grant:"));
    let grant_type = refs
        .next()
        .ok_or_else(|| err("permission_denied", "原计划未声明研发授权类型"))?;
    require(refs.next().is_none(), "研发授权类型必须唯一")?;
    let data = &row["data"];
    require(
        data["kind"] == "workflow.delegation.authorization"
            && row["type_ref"] == grant_type
            && row["revision"] == 1
            && row["origin"].is_null()
            && data["confirmation"] == id
            && data["root"] == root
            && data["scope"] == "synthetic_only"
            && text(data, "environment").is_ok()
            && text(data, "destination").is_ok(),
        "研发授权与本次签署不符，请核对授权原件",
    )?;
    Ok(Some(data.clone()))
}

struct DelegationEntryStatus {
    ready: bool,
    expected_revision: u64,
    existing_sources: Vec<String>,
    type_ref: String,
    workflow_ref: String,
    conflict: Option<WorkflowConflict>,
}

/// The project starts another workflow than the entry names, so it would refuse the work.
#[derive(Debug, Clone, PartialEq, Eq)]
struct WorkflowConflict {
    entry: String,
    selected: String,
    /// The entry can be published again with the workflow the project has selected.
    renewable: bool,
}

impl WorkflowConflict {
    fn detail(&self, entry: &str) -> String {
        format!(
            "目标研发项目选用的工作流是 {}，委托接单入口（{entry}）使用 {}，接单会被拒绝。{}",
            self.selected,
            self.entry,
            if self.renewable {
                "请重新发布接单入口，或在该项目的设置中改选入口使用的工作流"
            } else {
                "请在该项目的设置中改选入口使用的工作流"
            }
        )
    }
}

/// The workflows new work of this project may start as: the selected one and the one it
/// was derived from (`begin` compares both). Empty when nothing is known.
fn selected_workflows(packages: &DomainPackages, target: &Engine, project: &str) -> Vec<String> {
    let saved = target
        .store
        .configuration_snapshot()
        .ok()
        .and_then(|snapshot| {
            let rows = snapshot.state.governance.iter();
            rows.filter(|r| r.r#type == "project_configuration" && r.definition_id == project)
                .max_by_key(|r| r.version)
                .map(|r| {
                    vec![
                        r.data["workflow_ref"].clone(),
                        r.data["base_workflow_ref"].clone(),
                    ]
                })
        });
    saved
        .unwrap_or_else(|| {
            let default = packages.project_default(project, "workflow_ref");
            default.ok().flatten().into_iter().collect()
        })
        .iter()
        .filter_map(Value::as_str)
        .map(str::to_owned)
        .collect()
}

/// The workflow the entry names or should be published with, given what the project has
/// selected. `accepts` tells which workflows the delegated work can start as.
fn entry_workflow(
    published: String,
    selected: &[String],
    accepts: impl Fn(&str) -> bool,
) -> (String, Option<WorkflowConflict>) {
    if selected.is_empty() || selected.contains(&published) {
        return (published, None);
    }
    let fitting = selected.iter().find(|workflow| accepts(workflow));
    let conflict = WorkflowConflict {
        entry: published.clone(),
        selected: selected[0].clone(),
        renewable: fitting.is_some(),
    };
    (fitting.cloned().unwrap_or(published), Some(conflict))
}

fn default_delegation_workflow_ref(
    packages: &DomainPackages,
    destination: &str,
    provider: Option<&DelegationProvider>,
) -> String {
    let Some(provider) = provider else {
        return String::new();
    };
    let Ok(Some(catalog)) = packages.template_catalog(&provider.domain_id) else {
        return String::new();
    };
    let type_ref = provider.type_ref.as_str();
    // Highest bound revision wins; catalog order carries no meaning.
    let bound = catalog
        .records
        .iter()
        .filter(|record| {
            record.r#type == "workflow" && record.definition_id == provider.workflow_family
        })
        .filter(|record| {
            let candidate = format!("{}:{}", record.definition_id, record.version);
            packages
                .workflow_binding(destination, type_ref, &candidate)
                .ok()
                .flatten()
                .is_some()
        })
        .max_by_key(|record| record.version)
        .map(|record| format!("{}:{}", record.definition_id, record.version));
    bound
        .or_else(|| catalog.defaults["workflow_ref"].as_str().map(str::to_owned))
        .unwrap_or_default()
}

/// The provider package's own default entry workflow, shown before any entry is published.
fn package_default_workflow_ref(provider: Option<&DelegationProvider>) -> String {
    provider
        .map(|provider| provider.default_workflow_ref.clone())
        .unwrap_or_default()
}

fn check_delegation_entry_status(
    workspace: &Workspace,
    packages: &DomainPackages,
    source_project_id: &str,
    destination: &str,
    entry_name: &str,
) -> DelegationEntryStatus {
    let provider = packages.delegation_provider(entry_name).ok().flatten();
    let default_type_ref = provider
        .as_ref()
        .map(|provider| provider.type_ref.clone())
        .unwrap_or_default();
    let default_workflow_ref =
        default_delegation_workflow_ref(packages, destination, provider.as_ref());
    let unpublished = |workflow_ref, conflict| DelegationEntryStatus {
        ready: false,
        expected_revision: 0,
        existing_sources: Vec::new(),
        type_ref: default_type_ref.clone(),
        workflow_ref,
        conflict,
    };
    let Ok(target) = workspace.project_engine(Some(destination)) else {
        return unpublished(default_workflow_ref, None);
    };
    let selected = selected_workflows(packages, &target, destination);
    let accepts = |type_ref: &str, workflow: &str| {
        packages
            .workflow_binding(destination, type_ref, workflow)
            .is_ok_and(|binding| binding.is_some())
    };
    let key = format!("entry:{entry_name}");
    let Ok(Some(row)) = devdesk_core::workflow_delegation::get(&target, &key) else {
        let (workflow_ref, conflict) = entry_workflow(default_workflow_ref, &selected, |w| {
            accepts(&default_type_ref, w)
        });
        // Nothing is published yet, so a workflow that fits is simply the one to publish.
        return unpublished(
            workflow_ref,
            conflict.filter(|conflict| !conflict.renewable),
        );
    };
    let existing_sources: Vec<String> = row.value["sources"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|v| v.as_str().map(str::to_owned))
        .collect();
    let named = |key: &str, default: &str| {
        row.value[key]
            .as_str()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or(default)
            .to_owned()
    };
    let type_ref = named("type_ref", &default_type_ref);
    let (workflow_ref, conflict) = entry_workflow(
        named("workflow_ref", &default_workflow_ref),
        &selected,
        |workflow| accepts(&type_ref, workflow),
    );
    let ready = row.value["name"] == entry_name
        && row.value["origin_field"] == "origin"
        && row.value["result_ports"] == json!(["result"])
        && existing_sources.iter().any(|s| s == source_project_id)
        && conflict.is_none();
    DelegationEntryStatus {
        ready,
        expected_revision: row.revision,
        existing_sources,
        type_ref,
        workflow_ref,
        conflict,
    }
}

/// Whether the project that would do the work belongs to this installation's own
/// team: its published entry says so, or, before one is published, it runs the
/// package that provides the entry.
pub(crate) fn internal_team(
    workspace: &Workspace,
    source: &str,
    destination: &str,
) -> Result<bool> {
    let entry = super::super::handoff::SERVICE_ENTRY;
    let packages = workspace.domain_packages()?;
    if source == destination {
        return Ok(false);
    }
    let target = workspace.project_engine(Some(destination))?;
    if let Some(row) = devdesk_core::workflow_delegation::get(&target, &format!("entry:{entry}"))?
        && row.value["trust"].is_string()
    {
        return Ok(super::super::protocol::Trust::of(&row.value["trust"])
            == super::super::protocol::Trust::Internal);
    }
    let Some(provider) = packages.delegation_provider(entry)? else {
        return Ok(false);
    };
    Ok(packages
        .projects(&provider.domain_id)?
        .iter()
        .any(|id| id == destination))
}

/// Every dependency binding of the project's services with its status
/// (`bound`, `missing`, `stale`), keyed by consumer service and version.
fn dependency_bindings(workspace: &Workspace, project: &str) -> Vec<(String, u64, Vec<Value>)> {
    let Ok(packages) = workspace.domain_packages() else {
        return Vec::new();
    };
    let Ok((_, _, services)) = packages.service_catalog(project) else {
        return Vec::new();
    };
    services
        .iter()
        .filter_map(|svc| {
            let id = svc["id"].as_str()?;
            let version = svc["version"].as_u64()?;
            let deps = crate::services::binding_status(workspace, project, id, version).ok()?;
            (!deps.is_empty()).then(|| (id.to_owned(), version, deps))
        })
        .collect()
}

/// Whether the binding this workflow's delegation goes through was left behind by
/// a package change. Bindings of other services do not hold it up: a request
/// delegates through the one service its intent names, and a workflow without a
/// request through one that serves this entry.
fn delegation_binding_stale(
    workspace: &Workspace,
    project: &str,
    root: &str,
    entry: &str,
    bindings: &[(String, u64, Vec<Value>)],
) -> bool {
    let used = crate::services::delegated_service(workspace, project, root).unwrap_or_default();
    needed_binding_stale(used.as_ref(), entry, bindings)
}

fn needed_binding_stale(
    used: Option<&Value>,
    entry: &str,
    bindings: &[(String, u64, Vec<Value>)],
) -> bool {
    bindings.iter().any(|(consumer, version, dependencies)| {
        dependencies.iter().any(|dependency| {
            dependency["status"] == "stale"
                && match used {
                    Some(used) => {
                        used["consumer"] == *consumer
                            && used["consumer_version"] == *version
                            && used["service"] == dependency["service"]
                    }
                    None => dependency["entry"] == entry,
                }
        })
    })
}

#[cfg(test)]
mod binding_tests {
    use super::*;

    #[test]
    fn only_the_binding_the_delegation_uses_holds_it_up() {
        let row = |service: &str, entry: Value, status: &str| json!({"service":service,"version":1,"status":status,"entry":entry});
        let bindings = |advice: &str, deliver: &str, change: &str| {
            vec![(
                "a.lifecycle".to_owned(),
                1,
                vec![
                    row("b.advice", Value::Null, advice),
                    row("b.deliver", json!("entry"), deliver),
                    row("b.change", json!("entry"), change),
                ],
            )]
        };
        let used = json!({"consumer":"a.lifecycle","consumer_version":1,"service":"b.deliver"});
        let stale = |used: Option<&Value>, rows: Vec<_>| needed_binding_stale(used, "entry", &rows);
        assert!(!stale(Some(&used), bindings("stale", "bound", "stale")));
        assert!(stale(Some(&used), bindings("bound", "stale", "bound")));
        // Nobody named the service: any that serves the entry may be the one.
        assert!(!stale(None, bindings("stale", "bound", "bound")));
        assert!(stale(None, bindings("bound", "bound", "stale")));
    }
}

#[cfg(test)]
mod entry_tests {
    use super::*;

    #[test]
    fn an_entry_follows_the_workflow_its_project_starts() {
        let choose = |published: &str, selected: &[&str]| {
            let selected: Vec<String> = selected.iter().map(|w| w.to_string()).collect();
            let (workflow, conflict) =
                entry_workflow(published.into(), &selected, |w| w.starts_with("feature:"));
            (workflow, conflict.map(|c| (c.selected, c.renewable)))
        };
        assert_eq!(
            choose("feature:3", &["feature:3"]),
            ("feature:3".into(), None)
        );
        // A project that adapted the workflow still counts by what it was derived from.
        assert_eq!(
            choose("feature:3", &["own:1", "feature:3"]),
            ("feature:3".into(), None)
        );
        assert_eq!(choose("feature:3", &[]), ("feature:3".into(), None));
        // Publishing it again with the project's own choice settles this one,
        assert_eq!(
            choose("feature:3", &["feature:2"]),
            ("feature:2".into(), Some(("feature:2".into(), true)))
        );
        // but not a choice that cannot do delegated work.
        assert_eq!(
            choose("feature:3", &["task:1"]),
            ("feature:3".into(), Some(("task:1".into(), false)))
        );
    }
}

/// The projects that could take work through this entry from `source`, and
/// whether each has published it to that project.
pub(in crate::domains) fn entry_candidates(
    workspace: &Workspace,
    packages: &DomainPackages,
    source: &str,
    entry_name: &str,
) -> Vec<Value> {
    let provider = packages.delegation_provider(entry_name).ok().flatten();
    let mut candidates = Vec::new();
    for project in provider
        .map(|provider| packages.projects(&provider.domain_id).unwrap_or_default())
        .unwrap_or_default()
    {
        if workspace.global.project_removed(&project).unwrap_or(false) {
            continue;
        }
        let title = workspace
            .global
            .project(&project)
            .ok()
            .flatten()
            .map(|p| p.title)
            .filter(|t| !t.trim().is_empty())
            .unwrap_or_else(|| project.clone());
        let status =
            check_delegation_entry_status(workspace, packages, source, &project, entry_name);
        candidates.push(json!({
            "id": project,
            "title": title,
            "entry_ready": status.ready,
            "entry_expected_revision": status.expected_revision,
            "entry_existing_sources": status.existing_sources,
            "entry_type_ref": status.type_ref,
            "entry_workflow_ref": status.workflow_ref,
            "entry_conflict": status.conflict.map(|conflict| json!({
                "entry": conflict.entry, "selected": conflict.selected,
                "renewable": conflict.renewable})),
        }));
    }
    candidates
}

pub(super) fn delegation_authorization_block_reason(
    workspace: &Workspace,
    engine: &Engine,
    resources: &devdesk_core::extension_runtime::WorkflowResources,
) -> Option<String> {
    let h = WorkflowHeaderFacts {
        record: resources.record.clone(),
        instance: resources.instance.clone(),
        header: resources.header.clone(),
    };
    if !managed(&h) {
        return None;
    }
    let step_def = h
        .instance
        .plan
        .document
        .steps
        .iter()
        .find(|s| s.key == resources.execution.step)?;
    let requires_grant = step_def
        .tags
        .iter()
        .any(|t| t == "decision-source:current-definition")
        && step_def
            .tags
            .iter()
            .any(|t| t.starts_with("delegation-grant:"));
    if !requires_grant {
        return None;
    }
    let (confirmation_id, definition) = signed_output(engine, &h, decision_tag(true)).ok()?;
    let needs_delegation = if definition["verification"]["kind"] == "service" {
        definition["delivery_route"] == "delegated"
    } else {
        relevant(&definition, "domain")
    };
    if !needs_delegation {
        return None;
    }
    let entry_name = if definition["contract"].is_object() {
        super::super::handoff::SERVICE_ENTRY
    } else {
        super::super::handoff::ENTRY
    };
    let project = &h.instance.project_id;
    if delegation_binding_stale(
        workspace,
        project,
        &h.record.id,
        entry_name,
        &dependency_bindings(workspace, project),
    ) {
        return Some(
            "软件开发包或领域接入包已换版，且服务接口有变化，原服务绑定已失效，请在研发委托授权面板一键重新授权后继续"
                .into(),
        );
    }
    match authorization(engine, &h.record.id, &confirmation_id) {
        Ok(None) => Some(
            "等待项目负责人完成研发委托授权后继续（需先配置目标软件开发服务绑定、发布委托接单入口并签署独立研发授权）"
                .into(),
        ),
        Ok(Some(grant)) => {
            let destination = grant["destination"].as_str()?;
            let packages = workspace.domain_packages().ok()?;
            let entry_status = check_delegation_entry_status(
                workspace,
                packages,
                &h.instance.project_id,
                destination,
                entry_name,
            );
            if let Some(conflict) = &entry_status.conflict {
                Some(conflict.detail(entry_name))
            } else if !entry_status.ready {
                Some(format!(
                    "目标研发项目尚未发布委托接单入口（{entry_name}）或未授权当前项目，请先发布接单入口后再继续"
                ))
            } else {
                None
            }
        }
        Err(error) => Some(format!(
            "研发委托授权记录无效或与当前 H1 不匹配，请核对并重新签署研发委托授权（{}）",
            error.message
        )),
    }
}

pub(super) fn delegation_authorization_block_details(
    workspace: &Workspace,
    engine: &Engine,
    resources: &devdesk_core::extension_runtime::WorkflowResources,
) -> Option<Value> {
    let h = WorkflowHeaderFacts {
        record: resources.record.clone(),
        instance: resources.instance.clone(),
        header: resources.header.clone(),
    };
    if !managed(&h) {
        return None;
    }
    let step_def = h
        .instance
        .plan
        .document
        .steps
        .iter()
        .find(|s| s.key == resources.execution.step)?;
    if !step_def
        .tags
        .iter()
        .any(|t| t == "decision-source:current-definition")
    {
        return None;
    }
    let grant_type = step_def
        .tags
        .iter()
        .find_map(|t| t.strip_prefix("delegation-grant:"))?;
    let (confirmation_id, definition) = signed_output(engine, &h, decision_tag(true)).ok()?;
    let needs_delegation = if definition["verification"]["kind"] == "service" {
        definition["delivery_route"] == "delegated"
    } else {
        relevant(&definition, "domain")
    };
    if !needs_delegation {
        return None;
    }
    let entry_name = if definition["contract"].is_object() {
        super::super::handoff::SERVICE_ENTRY
    } else {
        super::super::handoff::ENTRY
    };
    let packages = workspace.domain_packages().ok()?;
    let dependencies = dependency_bindings(workspace, &h.instance.project_id);
    let bindings_stale = delegation_binding_stale(
        workspace,
        &h.instance.project_id,
        &h.record.id,
        entry_name,
        &dependencies,
    );
    let (authorization_exists, authorized_destination, authorized_environment, authorization_error) =
        match authorization(engine, &h.record.id, &confirmation_id) {
            Ok(None) => (false, None, None, None),
            Ok(Some(grant)) => {
                let dest = grant["destination"].as_str()?.to_owned();
                let env = grant["environment"].as_str().map(str::to_owned);
                let status = check_delegation_entry_status(
                    workspace,
                    packages,
                    &h.instance.project_id,
                    &dest,
                    entry_name,
                );
                if status.ready && !bindings_stale {
                    return None;
                }
                (true, Some(dest), env, None)
            }
            Err(error) => (false, None, None, Some(error.message)),
        };
    let (domain_id, domain_epoch) = packages.project_binding(&h.instance.project_id).ok()??;
    let locked_destination = authorized_destination.clone().or_else(|| {
        definition
            .get("extension")
            .and_then(|ext| ext.get("engineering"))
            .and_then(Value::as_str)
            .filter(|s| !s.trim().is_empty())
            .map(str::to_owned)
    });
    let provider = packages.delegation_provider(entry_name).ok().flatten();
    let candidate_projects =
        entry_candidates(workspace, packages, &h.instance.project_id, entry_name);
    let suggested_destination = locked_destination.clone().or_else(|| {
        candidate_projects
            .first()
            .and_then(|p| p["id"].as_str().map(str::to_owned))
    });
    let primary_entry = suggested_destination.as_deref().map(|dest| {
        check_delegation_entry_status(
            workspace,
            packages,
            &h.instance.project_id,
            dest,
            entry_name,
        )
    });
    let service_bindings: Vec<Value> = dependencies
        .into_iter()
        .map(|(service, version, deps)| {
            json!({"service": service, "version": version, "dependencies": deps})
        })
        .collect();
    Some(json!({
        "root": h.record.id,
        "confirmation_id": confirmation_id,
        "grant_type": grant_type,
        "domain_id": domain_id,
        "domain_epoch": domain_epoch,
        "scope": "synthetic_only",
        "environment": authorized_environment.unwrap_or_else(|| "managed".to_owned()),
        "authorization_exists": authorization_exists,
        "authorization_error": authorization_error,
        "entry_name": entry_name,
        "entry_ready": primary_entry.as_ref().is_some_and(|s| s.ready),
        "entry_expected_revision": primary_entry.as_ref().map_or(0, |s| s.expected_revision),
        "entry_existing_sources": primary_entry.as_ref().map(|s| s.existing_sources.clone()).unwrap_or_default(),
        "entry_type_ref": primary_entry.as_ref().map(|s| s.type_ref.clone()).unwrap_or_else(|| provider.as_ref().map(|p| p.type_ref.clone()).unwrap_or_default()),
        "entry_workflow_ref": primary_entry.as_ref().map(|s| s.workflow_ref.clone()).unwrap_or_else(|| package_default_workflow_ref(provider.as_ref())),
        "provider_domain": provider.as_ref().map(|p| p.domain_id.clone()),
        "suggested_destination": suggested_destination,
        "locked_destination": locked_destination,
        "candidate_projects": candidate_projects,
        "service_bindings": service_bindings,
        "bindings_stale": bindings_stale,
    }))
}

pub(in crate::domains) fn inspect(
    engine: &Engine,
    request: &PlatformToolRequest,
    result: &mut Value,
) -> Result<()> {
    let h = WorkflowHeaderFacts::read(engine, &request.instance_id)?;
    if managed(&h)
        && let Ok((id, _)) = approved(engine, &h.record.id, decision_tag(true))
    {
        result["authorization"] = authorization(engine, &h.record.id, &id)?.unwrap_or(Value::Null);
    }
    Ok(())
}

fn authorize_offer(grant: &Value, def: &Value, args: &Value) -> Result<()> {
    require(
        !relevant(def, "platform"),
        "平台依赖尚未就绪，请单独受理并重新复核",
    )?;
    require(
        grant["destination"] == args["destination"]
            && super::super::handoff::managed(&args["entry"])
            && (def["verification"]["kind"] != "service" || def["delivery_route"] == "delegated")
            && (args["entry"] == super::super::handoff::SERVICE_ENTRY)
                == def["contract"].is_object()
            && def
                .get("extension")
                .is_none_or(|ext| ext["engineering"] == grant["destination"]),
        "请按本次授权使用原目标项目和已签定义对应的研发入口",
    )?;
    require(
        args["request_key"] == def["blueprint"]["domain"],
        "request_key 必须使用本次已签 blueprint.domain 的实际值",
    )?;
    require(
        args["data"]["materials"] == json!([]),
        "data.materials 必须显式提供空数组 []，只允许公开合成说明，禁止转交原件和留样",
    )?;
    Ok(())
}

pub(super) fn offer(
    engine: &Engine,
    member: &WorkflowHeaderFacts,
    root: &WorkflowHeaderFacts,
    request: &PlatformToolRequest,
) -> Result<OfferBasis> {
    let run = &root.record.id;
    let execution = member
        .instance
        .steps
        .iter()
        .find(|s| s.id == request.step_execution_id())
        .ok_or_else(|| err("permission_denied", "缺少发起委托的工程操作"))?;
    require(
        member.record.id == *run
            && root.instance.plan.document.steps.iter().any(|s| {
                s.key == execution.step
                    && s.tags
                        .iter()
                        .any(|t| t == "decision-source:current-definition")
            }),
        "仅本次接入的工程操作可发起委托",
    )?;
    let (id, def) = approved(engine, run, decision_tag(true))?;
    let grant = authorization(engine, run, &id)?.ok_or_else(|| {
        err(
            "permission_denied",
            "请在当前事项的领域包定义中另行授权研发项目",
        )
    })?;
    let mut input = grant.clone();
    input["definition"] = execution
        .inputs
        .get("definition")
        .cloned()
        .unwrap_or(Value::Null);
    verify_definition_offer(&input, &request.arguments, &id, &def)?;
    authorize_offer(&grant, &def, &request.arguments)?;
    super::sealed::keep(&def, &request.arguments["data"])?;
    let value = signed_requirements_input(engine, run, &execution.id)?;
    require(
        value["authorization_digest"] == configuration_hash(&grant),
        "授权已变化，请重新核对",
    )?;
    if let Some(criteria) = value.get("acceptance_criteria") {
        super::acceptance_criteria::validate(criteria)?;
    }
    super::super::handoff::require_new_revision(engine, run, &request.arguments, &value)?;
    Ok(OfferBasis {
        value,
        guards: vec![
            decisions::active(engine, &id)?,
            ResourceVersion {
                resource: ResourceKey::new(
                    "governance",
                    domain_entity_key(&request.project_id, &id),
                ),
                revision: 1,
            },
        ],
    })
}

pub(super) fn check_baseline(
    workspace: &Workspace,
    definition: &Value,
    candidate: &Value,
) -> Result<()> {
    let current = fingerprint(
        workspace,
        text(candidate, "domain")?,
        text(candidate, "title")?,
    )?;
    require(
        current == candidate["baseline"]
            && current["active"]["digest"] == definition["extension"]["digest"],
        "上线目标、试点或原包基线已变化，须重新复核",
    )?;
    Ok(())
}
pub(super) fn check_decision(tag: &str, decision: &Value, candidate: &Value) -> Result<()> {
    Rule::E5.require(
        text(decision, "build_id")? == text(candidate, "build_id")?,
        "签署引用了其他构建，请按当前试装回执重新核实",
    )?;
    if tag == "acceptance" {
        require(
            decision["checks"].as_array().is_some_and(|v| {
                !v.is_empty()
                    && v.iter()
                        .all(|x| x.as_str().is_some_and(|s| !s.trim().is_empty()))
            }),
            "验收缺少独立核验依据",
        )?;
    } else {
        require(
            decision["requirements_confirmation"] == candidate["requirements"]
                && decision["open"] == json!([]),
            "上线依据已失效或仍有未决项",
        )?;
    }
    Ok(())
}
/// The list of returned counterexamples is the one the trial ran. H3 and the
/// publish loop compare this alone: H2 judged the trial itself, and the
/// candidate it signed is compared separately.
pub(super) fn check_retests(
    engine: &Engine,
    candidate: &Value,
    definition: &Value,
) -> Result<Value> {
    let (signed, refs) = retests::effective(engine, text(candidate, "requirements")?, definition)?;
    require(
        candidate["trial"]
            .get("retests")
            .cloned()
            .unwrap_or_else(|| json!([]))
            == refs,
        "复测清单已变化，请按原签条款和新增反例重新试装",
    )?;
    Ok(signed)
}

/// The H2 evidence list for a stored candidate.
pub(super) fn assess(
    engine: &Engine,
    candidate: &Value,
    definition: &Value,
) -> Result<super::evidence::Assessment> {
    let (signed, _) = retests::effective(engine, text(candidate, "requirements")?, definition)?;
    let plan = &deciding_cases(&signed, candidate.get("acceptance_criteria"))["verification"];
    Ok(super::evidence::acceptance(definition, candidate, plan))
}

pub(super) fn check_trial(engine: &Engine, candidate: &Value, definition: &Value) -> Result<()> {
    let trial = &candidate["trial"];
    let signed = check_retests(engine, candidate, definition)?;
    let effective = deciding_cases(&signed, candidate.get("acceptance_criteria"));
    let plan = &effective["verification"];
    let sample: MaterialRef =
        serde_json::from_value(candidate["sample"].clone()).map_err(storage)?;
    let bytes = engine.read_material(&sample)?;
    sample.verify(&bytes)?;
    if plan["kind"] == "service" {
        require(
            candidate["manifest"]["contract_sha256"] == configuration_hash(&definition["contract"])
                && candidate["manifest"]["permission_digest"] == candidate["review_digest"]
                && definition["delivery_route"] == candidate["implementation"]["route"],
            "试装契约、权限或研发路径与已签定义不符",
        )?;
        super::quality::require_met(plan, trial)?;
        super::service_trial::check(candidate, plan, trial)?;
        Rule::E4.require(
            trial["first_files"] == super::service_trial::first_files(&effective, trial)?,
            "首单文件摘要与实际试装证据不符",
        )?;
    }
    for row in trial["cases"].as_array().into_iter().flatten() {
        for (field, reference) in row["products"].as_object().into_iter().flatten() {
            let material: MaterialRef =
                serde_json::from_value(reference.clone()).map_err(storage)?;
            require(
                material.project_id == sample.project_id
                    && material.purpose == "trial"
                    && row["workbook_products"]
                        .get(field)
                        .unwrap_or(&row["actual"][field])["sha256"]
                        == material.sha256,
                "试装成品与验收回执不一致",
            )?;
            material.verify(&engine.read_material(&material)?)?;
        }
    }
    Rule::E2.require(
        trial["passed"] == true
            && trial["archive_sha256"] == candidate["archive"]["sha256"]
            && trial["definition_sha256"] == configuration_hash(definition)
            && candidate["plan"] == definition["verification"]
            && trial["workflow_ref"] == plan["workflow_ref"]
            && trial["trial_workflow_ref"]
                == plan.get("trial_entry").unwrap_or(plan)["workflow_ref"]
            && trial["cases"]
                .as_array()
                .zip(plan["cases"].as_array())
                .is_some_and(|(actual, expected)| {
                    actual.len() == expected.len()
                        && actual.iter().zip(expected).all(|(a, b)| {
                            (a["passed"] == true || super::quality::judged_by_policy(plan, b))
                                && a["kind"] == b["kind"]
                                && a["workflow_ref"]
                                    == b.get("entry")
                                        .or_else(|| plan.get("trial_entry"))
                                        .unwrap_or(plan)["workflow_ref"]
                        })
                })
            && serde_json::from_slice::<Value>(&bytes).ok().as_ref() == Some(trial),
        "隔离试装结果或候选与本次定义不一致",
    )
}

pub(in crate::domains) fn completion(
    engine: &Engine,
    root: &WorkflowHeaderFacts,
) -> Result<Vec<ResourceVersion>> {
    if !managed(root) {
        return Ok(vec![]);
    }
    let view =
        controller_status(engine, root)?.ok_or_else(|| err("blocked", "尚未取得发布回执"))?;
    require(
        view["state"] == "handed_over",
        if view["state"] == super::handover::REVIEW {
            "首单答复与签署不一致，待核对后才算交接"
        } else {
            "尚未核实目标激活和首单交接"
        },
    )?;
    let key = format!("job:{}", text(&view, "release_id")?);
    let job = engine
        .store
        .extension_state_get(NS, &key)?
        .ok_or_else(|| err("blocked", "缺少发布原件"))?;
    let mut reads = vec![ResourceVersion {
        resource: ResourceKey::extension_state(NS, &key),
        revision: job.revision,
    }];
    require(
        job.value["state"] == "handed_over"
            && verified(engine, &root.record.id, &job.value["candidate"])?
                == job.value["approvals"],
        "签署或首单凭证已变化",
    )?;
    for id in job.value["approvals"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
    {
        reads.push(decisions::active(engine, id)?);
    }
    super::handover::reviewed(engine, root, &view)?;
    Ok(reads)
}

fn compile(model: &Value, root: &std::path::Path, archive: &std::path::Path) -> Result<Vec<u8>> {
    let sdk = sdk_root()?;
    let source = root.join("source");
    let path = root.join("model.json");
    fs::write(&path, serde_json::to_vec(model).map_err(storage)?).map_err(storage)?;
    let mut cmd = Process::new("node");
    cmd.env_clear()
        .env("PATH", std::env::var_os("PATH").unwrap_or_default())
        .env("DEVDESK_PYTHON", python(&sdk))
        .env("HOME", root)
        .current_dir(root)
        .arg(sdk.join("cli/devdesk-domain.mjs"))
        .arg("compile-model")
        .arg(path);
    if model["kind"] != "service" {
        cmd.arg("--record-workbench");
    }
    cmd.arg("--out").arg(&source);
    execute(cmd, vec![], 128 * 1024)?;
    super::super::handoff::archive(
        &source,
        archive,
        std::env::var_os("DEVDESK_DOMAIN_SIGN_KEY").as_deref(),
    )
}

/// The cases that decide whether a delegated delivery is accepted: exactly the
/// tests stored in its delegation contract. Without a delegation, every signed
/// case decides.
fn deciding_cases(signed: &Value, criteria: Option<&Value>) -> Value {
    let mut out = signed.clone();
    if let Some(tests) = criteria
        .map(|c| &c["verification"])
        .filter(|t| t.is_object())
    {
        out["verification"] = tests.clone();
    }
    out
}

/// A reply carries the evidence of every case; the limit only keeps a runaway
/// runner from filling the Host's memory.
const TRIAL_REPLY_BYTES: u64 = 96 * 1024 * 1024;
/// Not a limit on a trial's length: the time counts from the last progress the
/// runner reported, so it only ends one that hangs.
const TRIAL_STALL: std::time::Duration = std::time::Duration::from_secs(300);

fn trial(archive: &std::path::Path, definition: &Value, capture: bool) -> Result<Value> {
    let sdk = sdk_root()?;
    let root = archive
        .parent()
        .ok_or_else(|| err("storage", "缺少试装目录"))?;
    let mut cmd = Process::new(python(&sdk));
    cmd.env_clear()
        .env("PATH", std::env::var_os("PATH").unwrap_or_default())
        .env("LANG", "en_US.UTF-8")
        .env("HOME", root)
        .env("DEVDESK_SDK", &sdk)
        .env("DEVDESK_PYTHON", python(&sdk))
        .args(["-E", "-B"])
        .arg(sdk.join("lib/materials/domain_trial.py"))
        .envs(devdesk_adapters::local_ocr::trial_env())
        .envs(crate::domains::trial_toolchain::browser_env())
        .current_dir(root);
    if let Some(endpoint) = crate::material_processor::docker_endpoint() {
        cmd.env("DOCKER_HOST", endpoint);
    }
    let mut verification = definition["verification"].clone();
    if let Some(sources) = verification
        .get_mut("first")
        .and_then(|first| first.get_mut("workbook_sources"))
        .and_then(Value::as_object_mut)
    {
        for source in sources.values_mut().filter_map(Value::as_object_mut) {
            source.retain(|key, _| {
                matches!(key.as_str(), "case_index" | "kind" | "service" | "version")
            });
        }
    }
    let request = json!({"archive":archive,"capture":capture,"host":std::env::current_exe().map_err(storage)?,
        "domain":definition["blueprint"]["domain"],"verification":verification});
    let reply: Value = serde_json::from_slice(&crate::material_processor::execute_with_timeout(
        cmd,
        serde_json::to_vec(&request).map_err(storage)?,
        TRIAL_REPLY_BYTES,
        TRIAL_STALL,
    )?)
    .map_err(storage)?;
    trial_reply(reply)
}

/// The runner's own refusal says something about the package. Any other code
/// means it could not finish (an engine that does not answer, a lost trial
/// Host): the step fails as technical and can be retried once that is fixed.
fn trial_reply(reply: Value) -> Result<Value> {
    if reply["ok"] == true {
        return Ok(reply["result"].clone());
    }
    let error = &reply["error"];
    match error["code"].as_str() {
        None | Some("invalid_material") => {
            Err(err("invalid_params", "隔离试装未通过").with_context("trial", error.clone()))
        }
        Some(code) => Err(err(
            code,
            format!(
                "隔离试装没有完成，未得出结论：{}。恢复后重试本步骤",
                error["message"].as_str().unwrap_or("试装环境不可用")
            ),
        )
        .technical_not_applied()),
    }
}

/// Whether a trial error is the runner's finding about the package.
pub(super) fn judged(error: &Error) -> bool {
    error.context.iter().any(|c| c.operation == "trial")
}

/// E3 as a defect of the delivery: the manager sends the implementing step back
/// for a repair delegation instead of retrying the build.
fn missed_holdout(candidate: &Value) -> Error {
    err(
        devdesk_core::UPSTREAM_DEFECT_CODE,
        super::quality::refusal(candidate),
    )
    .technical_not_applied()
}

/// Everything a finished build still lacks, in one answer. A missed hold-out
/// goes back to the implementing side together with whatever else is missing,
/// each item with who ends it. `listed` is false for a plan without an evidence
/// list, which is judged by its hold-out alone.
fn require_ready(candidate: &Value, gaps: &[super::evidence::Gap], listed: bool) -> Result<()> {
    let missed = !super::quality::met(candidate);
    let others: Vec<_> = gaps
        .iter()
        .filter(|gap| listed && !(missed && gap.id == "acceptance.holdout"))
        .cloned()
        .collect();
    let rest = super::evidence::require_complete(&others);
    if !missed {
        return rest;
    }
    let mut refused = missed_holdout(candidate);
    if let Err(other) = rest {
        refused.message = format!("{}同一次构建还有：{}", refused.message, other.message);
    }
    Err(refused)
}

pub(super) fn prepare(
    workspace: &Workspace,
    engine: &Engine,
    request: &PlatformToolRequest,
) -> Result<Value> {
    let p = &request.arguments;
    let run_id = &request.instance_id;
    let project = &request.project_id;
    let (proof, definition) = approved(engine, run_id, decision_tag(true))?;
    let workflow = WorkflowHeaderFacts::read(engine, run_id)?;
    let basis = signed_requirements_input(engine, run_id, request.step_execution_id())?;
    require(
        devdesk_core::tool_selected("package.prepare.managed", request.definition_ref.as_deref())?
            && p["definition"] == definition
            && proof == basis["confirmation_id"]
            && p["review"]["passed"] == true
            && (definition["verification"]["kind"] != "service"
                || definition["delivery_route"] == p["implementation"]["route"])
            && !relevant(&definition, "platform"),
        "请复核已签定义、平台依赖和工程交付",
    )?;
    if p["review"].get("criteria").is_some() {
        let wanted = super::verdicts::wanted(
            engine,
            &definition,
            &p["implementation"],
            super::acceptance_criteria::requested_naming(workflow.instance.inputs.get("request")),
        )?;
        super::verdicts::check(&p["review"], &wanted, true)?;
    }
    let domain = text(&definition["blueprint"], "domain")?;
    let extend = definition.get("extension").is_some();
    validate_cases(&definition["verification"], extend)?;
    let title = text(p, "title")?;
    let key = build_key(request);
    if let Some(record) = engine.store.extension_state_get(NS, &key)? {
        require(
            record.value["requirements"] == proof
                && record.value["implementation"] == p["implementation"],
            "原构建依据已变化",
        )?;
        super::super::handoff::require_current(engine, run_id, &record.value["implementation"])?;
        check_trial(engine, &record.value, &definition)?;
        return Ok(record.value);
    }
    let mut baseline = fingerprint(workspace, domain, title)?;
    let target = if definition["verification"]["kind"] == "service" {
        impact::service_target(&baseline, title)?.to_owned()
    } else {
        title.to_owned()
    };
    // The candidate carries the project's own title: every later check of the
    // baseline finds the pilot by it.
    let title = target.as_str();
    if baseline["pilot"].is_null() {
        baseline = fingerprint(workspace, domain, title)?;
    }
    require(
        baseline["active"]["digest"] == definition["extension"]["digest"]
            && extend == baseline["active"].is_object(),
        "新建不能覆盖既有领域，扩展必须使用已复核的活动基线",
    )?;
    let scratch = crate::materials::scratch(engine)?;
    let archive = scratch.path().join("candidate.zip");
    let packages = workspace.domain_packages()?;
    let artifact = implementation(engine, request)?;
    let bytes = if let Some(package) = &artifact {
        let reference: MaterialRef =
            serde_json::from_value(package["archive"].clone()).map_err(storage)?;
        require(reference.project_id == *project, "受托制品不属于本项目")?;
        let bytes = engine.read_material(&reference)?;
        reference.verify(&bytes)?;
        fs::write(&archive, &bytes).map_err(storage)?;
        bytes
    } else {
        let model = &p["implementation"]["model"];
        require(
            !extend
                && (definition["verification"]["kind"] == "service")
                    == (model["kind"] == "service")
                && !relevant(&definition, "domain")
                && model["domain"]["id"] == domain
                && model["domain"]["revision"] == definition["blueprint"]["revision"],
            "直接装配需要完整且匹配的 SDK 声明，已有工程或代码变更须委托研发",
        )?;
        compile(model, scratch.path(), &archive)?
    };
    let digest = MaterialRef::digest(&bytes);
    let review = super::review_cache::review(workspace, &digest, || Ok(bytes.clone()))?;
    let judged_here = definition["verification"]["kind"] == "service"
        && super::dispatch::listed(&workflow.instance.plan.document.steps, "acceptance");
    if judged_here {
        // Known before the trial, so an unsigned archive does not cost one.
        super::evidence::require_trusted(&review["signature"]["status"])?;
    }
    if let Some(prior) = baseline["active"]["digest"].as_str() {
        packages.check_release_successor(domain, prior, &bytes)?;
    }
    let plan = &definition["verification"];
    let restoring_pilot = plan["kind"] == "service" && !extend && baseline["projects"] != json!([]);
    let mut criteria: Option<Value> = None;
    // The services this switch leaves exactly as they are may keep working
    // through it; every other service of the package has to drain first.
    let steady = match baseline["active"]["digest"].as_str() {
        Some(active) if plan["kind"] == "service" => {
            json!(packages.steady_services(domain, active, &bytes)?)
        }
        _ => json!([]),
    };
    if plan["kind"] == "service" {
        crate::services::release::preflight(
            &baseline,
            plan,
            &crate::services::release::in_flight(workspace, &baseline)?,
            &steady,
        )?;
        criteria = Some(
            super::acceptance_for(engine, request, &definition)?
                .ok_or_else(|| err("blocked", "已签定义没有可验收的服务契约"))?,
        );
        if restoring_pilot {
            require(
                impact::restored_pilot(
                    decisions::jobs(engine)?.iter().map(|row| &row.value),
                    &baseline,
                    run_id,
                    &proof,
                    &MaterialRef::digest(&bytes),
                    plan,
                ),
                "仅能恢复本流程、同一签署与同一制品回退后留存的唯一试点",
            )?;
            crate::services::release::require_inactive_pilot(workspace, &baseline, plan)?;
        }
        if let Some(change) = definition.get("extension") {
            packages.check_business_successor(change, &bytes)?;
        }
    }
    let sources = plan["first"]["workbook_sources"].as_object();
    let pinned_manifest = if let (Some(sources), Some(criteria)) = (sources, criteria.as_ref()) {
        let manifest = packages.service_manifest_against(&bytes, criteria)?;
        for (field, source) in sources
            .iter()
            .filter(|(_, source)| source["kind"] == "generated")
        {
            let id = format!("{}:{}", text(source, "service")?, source["version"]);
            let digest = &manifest["service_digests"][&id];
            Rule::E4.require(
                digest["code_sha256"] == source["basis"]["service_source"]
                    && digest["entry"] == source["basis"]["output_path"]
                    && source["basis"]["generator"] == MaterialRef::digest(&bytes),
                format!("H2 工作簿 {field} 的候选生成路径与已签版本不同，请重新绑定并签署"),
            )?;
        }
        Some(manifest)
    } else {
        None
    };
    let compare = || match (&criteria, &pinned_manifest) {
        (Some(criteria), Some(manifest)) => super::service_trial::contract(manifest, criteria),
        (Some(criteria), None) => super::service_trial::contract(
            &packages.service_manifest_against(&bytes, criteria)?,
            criteria,
        ),
        (None, _) => Ok(()),
    };
    let delegated_criteria = criteria.as_ref().filter(|_| artifact.is_some());
    let (signed, retests) = retests::effective(engine, &proof, &definition)?;
    let mut effective = deciding_cases(&signed, delegated_criteria);
    if super::evidence::needs_page(&definition) {
        effective["verification"]["page"] = json!("platform");
    }
    // The trial submits each case's files: read them from the sealed materials.
    effective["verification"] =
        super::case_files::resolve(engine, project, &effective["verification"])?;
    let toolchain = crate::domains::trial_toolchain::current()?;
    let sealed = super::kept_holdout::identity(&bytes, &signed, &toolchain)?;
    // The same delivery missed its hold-out before: nothing it is judged by
    // changed, so the answer is the recorded one.
    let missed_key = super::kept_holdout::missed_key(run_id, &sealed);
    if let Some(missed) = engine.store.extension_state_get(NS, &missed_key)?
        && missed.value["requirements"] == proof
        && missed.value["implementation"] == p["implementation"]
    {
        let gaps = assess(engine, &missed.value, &definition)?.gaps;
        require_ready(&missed.value, &gaps, judged_here)?;
    }
    let mut signed = signed;
    signed["verification"] = super::case_files::resolve(engine, project, &signed["verification"])?;
    let plan_run = &effective["verification"];
    let run = || {
        super::evidence::page_ready(&definition)?;
        trial(&archive, &effective, true)
    };
    let (mut build, acceptance) = match artifact.as_ref().zip(delegated_criteria) {
        None => {
            compare()?;
            (run()?, None)
        }
        Some((package, criteria)) => {
            let route = &p["implementation"];
            let ticket = devdesk_core::workflow_delegation::item(
                engine,
                &format!("out:{}", text(route, "delegation_id")?),
            )?;
            let products = scratch.path().join("products");
            let (build, record) = super::delivered::settle(
                &super::delivered::Delivery {
                    package,
                    ticket: &ticket.value,
                    criteria,
                    trust: super::delegated_trust(engine, request)?,
                },
                &bytes,
                &toolchain,
                &super::delivered::Local {
                    compare: &compare,
                    run: &run,
                    gaps: &|trial| super::evidence::trial_gaps(&definition, plan_run, trial),
                    materialize: &|package| {
                        super::receipt::materialize(engine, project, package, &products)
                    },
                },
            )?;
            (build, Some(record))
        }
    };
    // Hold-out cases stay with the delegating side and never refuse a delivery
    // that meets its contract. The signed policy decides whether the candidate
    // may go live; a miss goes back as a repair with a scenario. The run
    // captures no products: the main trial owns that directory.
    let holdout = delegated_criteria
        .map(|_| {
            super::kept_holdout::settle(engine, &sealed, || {
                super::quality::holdout_run(&signed, |only| trial(&archive, only, false))
            })
        })
        .transpose()?;
    require(
        build["archive_sha256"] == MaterialRef::digest(&bytes) && build["domain"]["id"] == domain,
        "实际试装归档与候选不符",
    )?;
    if plan["kind"] == "service" {
        build["permissions"] = review["service_permissions"].clone();
        build["permission_digest"] = review["review_digest"].clone();
        build["contract_sha256"] = json!(configuration_hash(&definition["contract"]));
    }
    if let Some(package) = &artifact {
        bind_delegated_archive(&mut build, package, &bytes, &review)?;
    }
    build["domain"]["revision"] = definition["blueprint"]["revision"].clone();
    build["source"] = artifact.unwrap_or_else(
        || json!({"model_sha256":configuration_hash(&p["implementation"]["model"])}),
    );
    build["previous"] =
        json!({"archive_sha256":baseline["active"]["digest"],"retained":build["retained"]});
    if !restoring_pilot {
        impact::validate_preflight(&baseline, &build)?;
    }
    if plan["kind"] != "service" {
        impact::check_pilot_driver(workspace, &baseline)?;
    }
    let mut result = build["trial"].take();
    if let Some(acceptance) = acceptance {
        result["acceptance"] = acceptance;
    }
    // The trial project is disposable. Preserve verified file bytes as
    // new immutable material in the originating intake project.
    for (row, case) in result["cases"].as_array_mut().into_iter().flatten().zip(
        effective["verification"]["cases"]
            .as_array()
            .into_iter()
            .flatten(),
    ) {
        let expected = if plan["kind"] == "service" {
            super::service_trial::case_fields(plan, case, row)?
        } else {
            case["expected"].as_object().cloned().unwrap_or_default()
        };
        let signed: Vec<_> = expected
            .iter()
            .filter_map(|(key, value)| {
                let workbooks = super::service_trial::workbook_product(row, key);
                if value.get("$workbook").is_some() && workbooks.is_object() {
                    Some((key.clone(), workbooks.clone(), workbooks["sha256"].clone()))
                } else {
                    value
                        .get("$sha256")
                        .map(|sha| (key.clone(), row["actual"][key].clone(), sha.clone()))
                }
            })
            .collect();
        for (key, product, value) in signed {
            let sha = value
                .as_str()
                .ok_or_else(|| err("invalid_params", "试装文件摘要无效"))?;
            require(
                is_digest(sha) && product["sha256"] == sha,
                "试装成品摘要与签署不同",
            )?;
            let source = scratch.path().join("products").join(sha);
            let data = fs::read(source).map_err(storage)?;
            require(MaterialRef::digest(&data) == sha, "试装文件与签署摘要不同")?;
            let name = text(&product, "name")?;
            let reference = engine.seal_material(project, name, "trial", &data)?;
            row["products"][key] = json!(reference);
        }
    }
    if retests != json!([]) {
        result["retests"] = retests;
    }
    result["definition_sha256"] = json!(configuration_hash(&definition));
    if plan["kind"] == "service" {
        let files = super::service_trial::first_files(&effective, &result)?;
        if files.is_object() {
            result["first_files"] = files;
        }
    }
    let sample = engine.seal_material(
        project,
        "trial.json",
        "trial",
        &serde_json::to_vec(&result).map_err(storage)?,
    )?;
    let package = candidate_archive(
        engine,
        project,
        build["source"].get("archive").map(|_| &build["source"]),
        &bytes,
    )?;
    let mut prepared = json!({"build_id":key,"requirements":proof,"domain":domain,"title":title,"archive":package,
        "manifest":build,"review_digest":review["review_digest"],"signature":review["signature"]["status"],
        "baseline":baseline,"trial":result,"sample":sample,"plan":definition["verification"],"implementation":p["implementation"]});
    if let Some(criteria) = delegated_criteria {
        // The candidate is read by agents (verify, hand-over): it names the
        // case files, it does not embed them.
        prepared["acceptance_criteria"] = super::case_files::named(criteria);
    }
    if let Some((mut outcome, scenario)) = holdout {
        if let Some(scenario) = scenario {
            let number = super::addenda::record(engine, run_id, &proof, &sealed, scenario)?;
            outcome["addendum"] = json!(number);
        }
        prepared["holdout_cases"] = outcome;
    }
    prepared["steady_services"] = steady;
    let tests = super::opinion::delivery::required_cases(workspace, engine, &p["implementation"])?;
    if !tests.is_null() {
        prepared["required_cases"] = tests;
    }
    let found = assess(engine, &prepared, &definition)?;
    if !super::quality::met(&prepared) {
        // The examiner never sees it. The record keeps the measured quality and
        // answers a retry without another run.
        engine
            .store
            .extension_state_put(NS, &missed_key, None, &prepared)?;
    }
    require_ready(&prepared, &found.gaps, judged_here)?;
    // What the implementing side's product role left open can only be settled
    // here, so the examiner has to answer it.
    let mut open = super::evidence::open_items(&definition, plan_run);
    open.extend(super::opinion::delivery::deferred(
        workspace,
        engine,
        &p["implementation"],
    )?);
    prepared["evidence"] = json!({"receipts":found.receipts,"open":open});
    check_baseline(workspace, &definition, &prepared)?;
    let _guard = decisions::guard(run_id)?;
    check_trial(engine, &prepared, &definition)?;
    decisions::active(engine, &proof)?;
    Ok(engine
        .store
        .extension_state_put(NS, &key, Some(0), &prepared)?
        .value)
}

pub(super) fn first(target: &Engine, job: &Value, result: &Value) -> Result<Option<Value>> {
    let plan = &job["candidate"]["plan"];
    let Some(root) = result["origin"]["root_id"].as_str() else {
        return Ok(None);
    };
    let flow = WorkflowHeaderFacts::read(target, root)?;
    let source = &flow.instance;
    if flow.record.created_at < job["opened_at"].as_u64().unwrap_or(u64::MAX)
        || source.status != StepExecutionStatus::Completed
        || source.workflow_ref != plan["workflow_ref"]
    {
        return Ok(None);
    }
    let chosen = source
        .plan
        .work_configuration_ref
        .as_deref()
        .ok_or_else(|| err("blocked", "首单缺少冻结的项目配置"))?;
    if chosen != text(&job["adopted"], "id")? {
        let snapshot = target.store.configuration_snapshot()?;
        let work = snapshot.state.configuration(chosen)?;
        require(
            work.r#type == "work_configuration"
                && work.definition_id == source.owner_id
                && work.data["source_configuration_ref"] == job["adopted"]["id"],
            "首单未按已批准的项目配置启动",
        )?;
    }
    let id = text(result, "id")?;
    let stored = target.read_domain_entity(id)?;
    let owner = target.read_domain_entity(&source.owner_id)?;
    require(
        source.root_instance_id == root
            && source.project_id == job["project"]
            && owner["type_ref"] == plan["input_type"]
            && stored["origin"]["root_id"] == root
            && stored["type_ref"] == plan["output_type"]
            && stored["data"] == result["data"]
            && json!(source.plan.standard_ref) == job["configuration"]["standard_ref"]
            && source.workflow_ref == job["configuration"]["workflow_ref"],
        "首单来源、项目、实际流程或结果不同",
    )?;
    let mut files = Vec::new();
    for name in plan["result_fields"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
    {
        let value = &stored["data"][name];
        require(!value.is_null(), "首单缺少约定字段")?;
        if value.get("material_id").is_some() {
            let reference: MaterialRef = serde_json::from_value(value.clone()).map_err(storage)?;
            require(
                reference.project_id == source.project_id,
                "首单文件超出试点范围",
            )?;
            reference.verify(&target.read_material(&reference)?)?;
            let Some(receipt) = target
                .store
                .extension_state_get("devdesk.material.received.v1", &reference.material_id)?
            else {
                return Ok(None);
            };
            require(
                receipt.value["sha256"] == reference.sha256
                    && receipt.value["revision"] == reference.revision
                    && receipt.value["size"] == reference.size
                    && text(&receipt.value, "subject").is_ok()
                    && text(&receipt.value, "transfer_id").is_ok()
                    && receipt.value["project_id"] == source.project_id
                    && receipt.value["material_id"] == reference.material_id
                    && receipt.value["received_at"]
                        .as_u64()
                        .is_some_and(|t| t >= flow.record.created_at),
                "首单文件未按本版取件",
            )?;
            files.push(reference.sha256);
        }
    }
    Ok(Some(
        json!({"root":root,"batch":source.owner_id,"entity":id,"standard_ref":source.plan.standard_ref,
        "workflow_ref":source.workflow_ref,"work_configuration_ref":source.plan.work_configuration_ref,
        "project_configuration_id":job["adopted"]["id"],"sha256":configuration_hash(&stored["data"]),"files":files,
        "received_at":now(),"verified_at":now()}),
    ))
}

pub(super) fn progress(h: &WorkflowHeaderFacts, driver: &Value) -> Value {
    let plan = &h.instance.plan;
    let doc = &plan.document;
    let mut current = None;
    let mut stages = vec![];
    // A plan the manager composed has one stage for everything. What each step delivers is
    // what a page needs to show where such a plan stands.
    let steps = doc
        .steps
        .iter()
        .map(|def| {
            let status = h.instance.steps.iter().find(|s| s.step == def.key);
            let delivers = def.outputs.values().map(|port| &port.delivery_ref);
            json!({"name":def.name,"status":status.map(|s| &s.status),"delivers":delivers.collect::<Vec<_>>()})
        })
        .collect::<Vec<_>>();
    for stage in &doc.stages {
        let mut done = true;
        let mut active = false;
        for def in doc.steps.iter().filter(|s| s.stage == stage.key) {
            let Some(step) = h.instance.steps.iter().find(|s| s.step == def.key) else {
                done = false;
                continue;
            };
            if matches!(
                step.status,
                StepExecutionStatus::Completed | StepExecutionStatus::Skipped
            ) {
                continue;
            }
            done = false;
            if current.is_none() {
                active = true;
                current = Some(
                    json!({"operation":def.name,"role":doc.responsible_role(def),"status":step.status}),
                );
            }
        }
        stages.push(json!({"name":stage.name,"current":active,"done":done}));
    }
    json!({"current":current,"stages":stages,"steps":steps,"mode":driver["data"]["mode"],"coordinator":doc.orchestrator_role_ref,
        "standard_ref":plan.standard_ref,"workflow_ref":h.instance.workflow_ref,"status":h.instance.status,"paused":h.instance.paused})
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The signing step stopped the run: the Spec asks for a verbatim copy and forbids
    /// private answers, and nothing said which text the second rule is about.
    #[test]
    fn a_step_that_copies_the_design_keeps_its_private_cases() {
        let design = |kind: &str| json!({"blueprint":{"items":[]},"verification":{"kind":"service","cases":[{"kind":kind}]}});
        let inputs = |draft: Value| {
            std::collections::BTreeMap::from([
                ("brief".to_owned(), json!({"intent":"revise"})),
                ("draft".to_owned(), draft),
            ])
        };
        let facts = private_inputs(&inputs(design("holdout"))).unwrap();
        assert_eq!(facts["inputs"], json!(["draft"]));
        assert!(facts["belongs_here"].as_str().unwrap().contains("逐字一致"));
        assert!(private_inputs(&inputs(design("positive"))).is_none());
    }

    /// A manager refused a correct design over and over because it carries the private cases.
    #[test]
    fn a_design_says_that_its_private_cases_belong_there() {
        let design = |kinds: &[&str]| {
            let cases = kinds
                .iter()
                .map(|kind| json!({"kind":kind}))
                .collect::<Vec<_>>();
            json!({"verification":{"cases":cases}})
        };
        let facts = design_facts(&design(&["positive", "holdout"]), &[]);
        assert!(facts["rules"].as_str().unwrap().contains("全部通过"));
        assert!(facts["belongs_here"].as_str().unwrap().contains("S13"));
        assert!(design_facts(&design(&["positive"]), &[])["belongs_here"].is_null());
        let broken = design_facts(&design(&["holdout"]), &["[S5] 版本不一致".to_owned()]);
        assert_eq!(broken["rules"], json!(["[S5] 版本不一致"]));
    }

    #[test]
    #[ignore = "requires the standalone domain SDK and Node"]
    fn compile_public_sdk_record_package() {
        let root = tempfile::tempdir().unwrap();
        let model: Value = serde_json::from_slice(
            &fs::read(
                std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                    .join("../../tests/fixtures/domain-models/intake-register.json"),
            )
            .unwrap(),
        )
        .unwrap();
        let bytes = compile(&model, root.path(), &root.path().join("candidate.zip")).unwrap();
        assert!(bytes.starts_with(b"PK"));
    }

    #[test]
    fn a_release_plan_is_compared_with_the_candidate_while_it_is_written() {
        let step = |key: &str, tags: Value, executor: Value| -> devdesk_domain::StepDefinition {
            serde_json::from_value(
                json!({"key":key,"name":key,"stage":"work","executor":executor,"tags":tags}),
            )
            .unwrap()
        };
        let agent = json!({"type":"agent","role_ref":"role:1"});
        let steps = [
            step(
                "build",
                json!([]),
                json!({"type":"tool","tool_ref":"builtin-tool-package-prepare:2",
                "arguments":{"definition":{"type":"constant","value":{}}}}),
            ),
            step(
                "release",
                json!(["required-decision:release"]),
                agent.clone(),
            ),
            step("other", json!([]), agent),
        ];
        let candidate = json!({"title":"业务试点","archive":{"sha256":"abc"},"review_digest":"review","requirements":"h1",
            "domain":"domain","baseline":{},"build_id":"b"});
        let mut plan = json!({"title":"业务试点","archive_sha256":"abc","review_digest":"review","requirements_confirmation":"h1",
            "domain":"domain","baseline":{},"build_id":"b"});
        check_release_plan(&steps, "release", &candidate, &plan).unwrap();
        plan["title"] = json!("业务试点上线方案");
        let refused = check_release_plan(&steps, "release", &candidate, &plan).unwrap_err();
        assert!(refused.message.contains("candidate.title"), "{refused}");
        // Other steps, and plans that hand over no candidate, keep their own rules.
        check_release_plan(&steps, "other", &candidate, &plan).unwrap();
        check_release_plan(&steps, "release", &Value::Null, &plan).unwrap();
    }

    #[test]
    fn only_the_runners_own_refusal_is_a_finding_about_the_package() {
        let reply =
            |code: Value| json!({"ok":false,"error":{"message":"识别引擎没有应答","code":code}});
        for code in [json!("invalid_material"), Value::Null] {
            assert!(judged(&trial_reply(reply(code)).unwrap_err()));
        }
        let down = trial_reply(reply(json!("dependency_unavailable"))).unwrap_err();
        assert!(!judged(&down));
        assert_eq!(down.code, "dependency_unavailable");
        assert!(down.message.contains("识别引擎没有应答") && down.message.contains("重试"));
        let done = trial_reply(json!({"ok":true,"result":{"trial":{}}})).unwrap();
        assert_eq!(done, json!({"trial":{}}));
    }

    #[test]
    fn engineering_authorization_is_scoped_to_project_key_and_synthetic_data() {
        let grant = json!({"destination":"software"});
        let mut definition =
            json!({"blueprint":{"domain":"incoming","items":[{"id":"D01","method":"domain"}]}});
        let request = json!({"entry":"sdk.domain-package.v1","destination":"software","request_key":"incoming","data":{"materials":[]}});
        authorize_offer(&grant, &definition, &request).unwrap();
        for (key, value) in [
            ("entry", json!("other")),
            ("request_key", json!("another")),
            ("destination", json!("new")),
            ("data", json!({"materials":["real"]})),
        ] {
            let mut wrong = request.clone();
            wrong[key] = value;
            assert!(authorize_offer(&grant, &definition, &wrong).is_err());
        }
        for (field, bad) in [
            ("data.materials", json!({})),
            ("data.materials", json!({"materials":["private-case"]})),
            ("request_key", json!("private-case")),
        ] {
            let mut wrong = request.clone();
            wrong[if field == "request_key" {
                field
            } else {
                "data"
            }] = bad;
            let diagnostic = authorize_offer(&grant, &definition, &wrong)
                .unwrap_err()
                .message;
            assert!(diagnostic.contains(field) && !diagnostic.contains("private-case"));
        }
        definition["blueprint"]["items"][0]["method"] = json!("platform");
        assert!(authorize_offer(&grant, &definition, &request).is_err());
    }

    #[test]
    fn identical_zip_does_not_carry_approvals_to_another_build() {
        let mut approval = json!({"archive_sha256":"same","build_id":"old","checks":["record"],"requirements_confirmation":"original","open":[]});
        let candidate = json!({"archive_sha256":"same","build_id":"new","requirements":"original"});
        for tag in ["acceptance", "release"] {
            assert!(check_decision(tag, &approval, &candidate).is_err());
        }
        approval["build_id"] = json!("new");
        check_decision("acceptance", &approval, &candidate).unwrap();
        check_decision("release", &approval, &candidate).unwrap();
        approval["requirements_confirmation"] = json!("withdrawn");
        assert!(check_decision("release", &approval, &candidate).is_err());
    }
}

#[cfg(test)]
mod acceptance_tests {
    use super::*;

    #[test]
    fn a_delegated_delivery_is_decided_by_its_contract_tests_only() {
        let signed = json!({"verification":{"kind":"service","cases":[
            {"kind":"positive"},{"kind":"holdout"}]}});
        let criteria = json!({"verification":{"kind":"service","cases":[{"kind":"positive"}]}});
        assert_eq!(
            deciding_cases(&signed, Some(&criteria))["verification"],
            criteria["verification"]
        );
        // Without a delegation every signed case still decides.
        assert_eq!(deciding_cases(&signed, None), signed);
    }

    #[test]
    fn a_missed_hold_out_ends_the_build_as_the_deliverys_defect() {
        let missed = json!({"plan":{"cases":[{"kind":"holdout"}]},"acceptance_criteria":{},
            "holdout_cases":{"passed":false,"cases":1,"addendum":2}});
        assert!(!crate::domains::release::quality::met(&missed));
        let error = missed_holdout(&missed);
        // Core sends the implementing step back for this code; a retry of the
        // build gives the same answer.
        assert_eq!(error.code, devdesk_core::UPSTREAM_DEFECT_CODE);
        assert!(error.message.starts_with("[E3]") && error.message.contains("附录第 2 条"));
    }

    /// N6: the build knew about the other gap and reported the hold-out alone, so
    /// the second one surfaced only after the repair.
    #[test]
    fn a_missed_holdout_is_reported_with_the_other_gaps() {
        let missed = json!({"plan":{"cases":[{"kind":"holdout"}]},"acceptance_criteria":{},
            "holdout_cases":{"passed":false,"cases":1,"addendum":2}});
        let gaps: Vec<_> = [
            "acceptance.holdout",
            "acceptance.recognition",
            "acceptance.page",
        ]
        .into_iter()
        .filter_map(|id| super::super::evidence::Gap::stated("acceptance", id, String::new()))
        .collect();
        let error = require_ready(&missed, &gaps, true).unwrap_err();
        assert_eq!(error.code, devdesk_core::UPSTREAM_DEFECT_CODE);
        assert!(error.message.starts_with("[E3]") && error.message.contains("附录第 2 条"));
        assert!(error.message.contains("缺少 2 项凭据"), "{}", error.message);
        assert!(!error.message.contains("acceptance.holdout"), "said once");
        for owner in ["责任方：研发交付", "责任方：平台"] {
            assert!(error.message.contains(owner), "{owner}");
        }
        // An older plan has no evidence list and is judged by its hold-out alone.
        let older = require_ready(&missed, &gaps, false).unwrap_err();
        assert_eq!(older.message, missed_holdout(&missed).message);
        let mut met = missed.clone();
        met["holdout_cases"]["passed"] = json!(true);
        assert!(
            require_ready(&met, &gaps[2..], true).unwrap_err().code == "configuration_required"
        );
        require_ready(&met, &gaps, false).unwrap();
        require_ready(&met, &[], true).unwrap();
    }
}
