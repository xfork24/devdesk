//! An approval names the full affected set, the old choices and the one
//! project that may adopt a different Standard. No secrets or file paths
//! leave their project in the impact report.
use super::*;

pub(super) fn selection(engine: &Engine, id: &str) -> Result<Value> {
    let snapshot = engine.store.configuration_snapshot()?;
    let record = snapshot
        .state
        .governance
        .iter()
        .filter(|r| r.r#type == "project_configuration" && r.definition_id == id)
        .max_by_key(|r| r.version);
    let Some(record) = record else {
        return Ok(Value::Null);
    };
    let data = &record.data;
    Ok(
        json!({"id":record.id,"digest":configuration_hash(data),"workflow_ref":data["workflow_ref"],"standard_ref":data["standard_ref"],"mode":data["orchestration"]["mode"],"bindings":configuration_hash(&(&data["role_agent_bindings"], &data["role_runtime_bindings"],&data["harness_permission_ref"]))}),
    )
}

pub(super) fn fingerprint(workspace: &Workspace, domain: &str, title: &str) -> Result<Value> {
    let packages = workspace.domain_packages()?;
    let snapshot = packages.events_snapshot()?;
    let active = snapshot["domains"]
        .as_array()
        .and_then(|l| l.iter().find(|v| v["id"] == domain));
    let projects = packages.projects(domain)?;
    let mut impacts = vec![];
    let mut pilot = None;
    for id in &projects {
        workspace.require_listed_project(id)?;
        let target = workspace.project_engine(Some(id))?;
        let project = target.store.project_metadata()?;
        let selected = selection(&target, id)?;
        let blocked = workspace.domain_project_package_change_blocked(id)?;
        if title == project.title {
            require(pilot.is_none(), "同名项目不唯一，请指定唯一试点项目名称")?;
            pilot = Some(id);
        }
        let mut impact = json!({"project":id,"title":project.title,"revision":project.revision,
            "selection":selected,"in_flight":blocked});
        if active.is_some() {
            let services = crate::services::release::snapshot(workspace, id)?;
            if services.as_array().is_some_and(|s| !s.is_empty()) {
                impact["services"] = services;
            }
        }
        impacts.push(impact);
    }
    Ok(json!({"active":active,"projects":projects,"impacts":impacts,"pilot":pilot}))
}

/// The project a new version of a running service is switched in. The switch
/// replaces the package for every project of the domain, so it is only allowed
/// where one project runs it: the platform names that project. The title of a
/// change request ("add a field") is not its name.
pub(super) fn service_target<'a>(baseline: &'a Value, title: &'a str) -> Result<&'a str> {
    let rows = baseline["impacts"]
        .as_array()
        .map_or(&[][..], Vec::as_slice);
    if baseline["active"].is_null() || rows.is_empty() {
        return Ok(title);
    }
    let titles: Vec<&str> = rows.iter().filter_map(|r| r["title"].as_str()).collect();
    match titles[..] {
        [only] => Ok(only),
        _ => Err(err(
            "blocked",
            format!(
                "同一领域包有多个项目，切换会同时影响它们，不能按本次范围切换：{}",
                titles.join("、")
            ),
        )),
    }
}

pub(super) fn check_scope(
    current: &Value,
    baseline: &Value,
    target: &str,
    expected: &Value,
) -> Result<()> {
    let mut members: Vec<String> =
        serde_json::from_value(baseline["projects"].clone()).map_err(storage)?;
    members.push(target.into());
    members.sort();
    members.dedup();
    require(
        current["projects"] == json!(members),
        "上线后项目集合已变化",
    )?;
    for row in current["impacts"].as_array().into_iter().flatten() {
        if row["project"] == target {
            require(
                expected.is_null() || row["selection"] == *expected,
                "试点项目当前配置已变化，请核对原选择",
            )?;
        } else {
            require(
                baseline["impacts"]
                    .as_array()
                    .is_some_and(|items| items.contains(row)),
                "其他项目已更换配置或仍有在途工作",
            )?;
        }
    }
    Ok(())
}

pub(super) fn pilot(baseline: &Value) -> Option<&Value> {
    let id = baseline["pilot"].as_str()?;
    baseline["impacts"]
        .as_array()?
        .iter()
        .find(|r| r["project"] == id)
}

// A valid Harness profile for a reader can still lack orchestration rights.
// Preserving it blindly would leave the first order queued forever.
pub(super) fn check_pilot_driver(workspace: &Workspace, baseline: &Value) -> Result<()> {
    if let Some(row) = pilot(baseline) {
        let project = workspace.project_engine(Some(text(row, "project")?))?;
        let snapshot = project.store.configuration_snapshot()?;
        let control = devdesk_domain::selected_harness_profile(&snapshot.state)
            .ok_or_else(|| err("permission_unconfigured", "试点项目未选择调度权限"))?;
        let policy = devdesk_domain::profile_control_policy(&snapshot.state, &control.id, None)?;
        for operation in ["dispatch", "accept", "complete"] {
            require(
                policy.allowed_operations.contains(operation)
                    && !policy.human_operations.contains(operation),
                format!(
                    "试点项目当前权限不允许工作流自动 {operation}，请先调整项目调度权限并重新预演"
                ),
            )?;
        }
    }
    Ok(())
}

pub(super) fn validate_preflight(baseline: &Value, build: &Value) -> Result<()> {
    if let Some(prior) = baseline["active"]["digest"].as_str() {
        require(
            build["previous"]["archive_sha256"] == prior,
            "候选未绑定正在运行的旧包",
        )?;
        for row in baseline["impacts"].as_array().into_iter().flatten() {
            let choice = &row["selection"];
            require(row["in_flight"] == false, "目标域存在在途工作，请先排空")?;
            if build["trial"]["kind"] == "service" {
                continue;
            }
            require(
                (choice.is_null() && row["project"] != baseline["pilot"])
                    || ((choice["mode"] == "rust"
                        || (build.get("retained").is_some()
                            && choice["mode"] == build["defaults"]["orchestration"]["mode"]
                            && matches!(choice["mode"].as_str(), Some("agent_auto" | "manual"))))
                        && build["previous"]["retained"]
                            .as_array()
                            .is_some_and(|items| {
                                items.iter().any(|old| {
                                    old["standard_ref"] == choice["standard_ref"]
                                        && old["workflow_ref"] == choice["workflow_ref"]
                                })
                            })),
                "目标包未保留已有项目的规范和工作流，需单独迁移",
            )?;
        }
        require(
            pilot(baseline).is_some(),
            "升级请填写需要采用新规范的现有试点项目名称",
        )?;
    } else {
        require(
            baseline["projects"] == json!([]),
            "目标域已有停用项目，请先恢复原包并核对配置",
        )?;
    }
    Ok(())
}

// A failed first deployment leaves its project for audit. Reusing that
// project requires the exact restoration receipt, not a matching title.
pub(super) fn restored_pilot<'a>(
    jobs: impl IntoIterator<Item = &'a Value>,
    baseline: &Value,
    root: &str,
    confirmation: &str,
    archive: &str,
    plan: &Value,
) -> bool {
    let Some(project) = baseline["pilot"].as_str().filter(|id| !id.is_empty()) else {
        return false;
    };
    // A historical rollback cannot override a subsequent handover or
    // another deployment that is still using the same project.
    let mut related = jobs
        .into_iter()
        .filter(|job| job["project"] == project || job["candidate"]["baseline"]["pilot"] == project)
        .peekable();
    plan["kind"] == "service"
        && baseline["active"].is_null()
        && baseline["projects"] == json!([project])
        && baseline["impacts"]
            .as_array()
            .is_some_and(|items| items.len() == 1)
        && pilot(baseline).is_some_and(|m| m["in_flight"] == false && m["selection"].is_null())
        && related.peek().is_some()
        && related.all(|job| {
            let candidate = &job["candidate"];
            job["state"] == "rolled_back"
                && job["root"] == root
                && job["project"] == project
                && job["restored"] == *baseline
                && job["installed_digest"] == archive
                && job["first"].is_null()
                && job["approvals"][0] == confirmation
                && candidate["requirements"] == confirmation
                && candidate["archive"]["sha256"] == archive
                && candidate["signature"] == "trusted"
                && candidate["plan"] == *plan
                && candidate["baseline"]["active"].is_null()
        })
}

pub(super) fn adopt(
    workspace: &Workspace,
    engine: &Engine,
    job: &Value,
    config: &Value,
    revision: u64,
    restoring: bool,
) -> Result<Value> {
    let target = text(job, "project")?;
    let release = text(job, "release_id")?;
    let prefix = if restoring { "restore" } else { "configure" };
    let project = workspace.project_engine(Some(target))?;
    let mut payload = config.clone();
    if let Some(prior) = pilot(&job["candidate"]["baseline"]) {
        // Retrieve only the configuration that the operator saw. Never copy
        // credentials or extension settings into the cross-project approval.
        let source = &prior["selection"];
        let snapshot = project.store.configuration_snapshot()?;
        let old = snapshot.state.configuration(text(source, "id")?)?;
        require(
            old.r#type == "project_configuration"
                && old.definition_id == target
                && configuration_hash(&old.data) == source["digest"],
            "试点原选择已失效",
        )?;
        for key in [
            "orchestration",
            "orchestrator_role_ref",
            "manager_turn_timeout_minutes",
            "role_agent_bindings",
            "role_runtime_bindings",
            "harness_permission_ref",
            "sandbox_permission_ref",
            "extension_configurations",
        ] {
            if let Some(v) = old.data.get(key) {
                if !restoring
                    && key == "role_agent_bindings"
                    && job["candidate"]["trial"]["definition_sha256"].is_string()
                {
                    // Preserve customized bindings and take defaults only for new roles.
                    if let (Some(bindings), Some(existing)) =
                        (payload[key].as_object_mut(), v.as_object())
                    {
                        bindings.extend(existing.clone());
                        continue;
                    }
                }
                payload[key] = v.clone();
            }
        }
        payload["source_configuration_id"] = if restoring {
            job["adopted"]["id"].clone()
        } else {
            source["id"].clone()
        };
    }
    let args = json!({"target":target,"project_id":target,"domain_epoch":job["epoch"],
        "command_id":format!("{prefix}-{release}"),"expected_revision":revision,"payload":payload});
    let h3 = job["approvals"][2]
        .as_str()
        .ok_or_else(|| err("storage", "缺少上线签署凭证"))?;
    let approval = restored(engine, &one(engine.store.as_ref(), "governance", h3)?)?;
    let signer = crate::sessions::Principal {
        channel: None,
        subject: text(&approval.data["operator"], "subject_id")?.to_owned(),
        source: "approved_release",
        operator: true,
        grant: None,
        membership: None,
        reviewers: None,
    };
    workspace.dispatch_http_rpc(
        "project.configuration.update",
        args,
        workspace::RequestOrigin::Operator(&signer),
    )?;
    let adopted = selection(&project, target)?;
    require(
        adopted["standard_ref"] == config["standard_ref"]
            && adopted["workflow_ref"] == config["workflow_ref"]
            && project.project_configuration_status()?["ready"] == true,
        "试点配置未生效或无法启动",
    )?;
    Ok(adopted)
}

pub(super) fn report_config(selection: &Value) -> Value {
    let mut config = json!({"workflow_ref":selection["workflow_ref"],"standard_ref":selection["standard_ref"],
        "orchestration":selection.get("orchestration").cloned().unwrap_or(json!({"mode":"rust"})),
        "role_agent_bindings":selection.get("role_agent_bindings").cloned().unwrap_or(json!({}))});
    if let Some(role) = selection.get("orchestrator_role_ref") {
        config["orchestrator_role_ref"] = role.clone();
    }
    config
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_service_change_targets_the_project_that_runs_it_not_the_request_title() {
        let row = |id: &str, title: &str| json!({"project":id,"title":title});
        let with = |rows: Vec<Value>| json!({"active":{"digest":"old"},"impacts":rows});
        let one = with(vec![row("p", "设备点检日报")]);
        assert_eq!(
            service_target(&one, "点检日报增加油位").unwrap(),
            "设备点检日报"
        );
        // A first delivery, or a package no project uses, creates the project
        // under the requested name.
        for fresh in [
            json!({"active":null,"impacts":[row("p", "旧项目")]}),
            with(vec![]),
        ] {
            assert_eq!(service_target(&fresh, "新服务").unwrap(), "新服务");
        }
        let two = with(vec![row("p", "一厂点检"), row("q", "二厂点检")]);
        let refused = service_target(&two, "一厂点检").unwrap_err();
        assert_eq!(refused.code, "blocked");
        assert!(
            refused.message.contains("一厂点检、二厂点检"),
            "{}",
            refused.message
        );
    }
    #[test]
    fn reusing_an_inactive_pilot_requires_the_same_reverted_deployment() {
        let baseline = json!({"active":null,"pilot":"p","projects":["p"],"impacts":[
            {"project":"p","selection":null,"in_flight":false,"revision":1}]});
        let plan = json!({"kind":"service","service":"demo.run","version":1});
        let job = json!({"root":"r","project":"p","installed_digest":"sha","approvals":["h1"],
            "candidate":{"requirements":"h1","archive":{"sha256":"sha"},"plan":plan,"signature":"trusted",
                         "baseline":{"active":null}},"state":"rolled_back","restored":baseline});
        let ok = |old: &Value, now: &Value| restored_pilot([old], now, "r", "h1", "sha", &plan);
        assert!(ok(&job, &baseline));
        assert!(!restored_pilot([], &baseline, "r", "h1", "sha", &plan));
        let mut newer = job.clone();
        newer["state"] = json!("handed_over");
        assert!(!restored_pilot(
            [&job, &newer],
            &baseline,
            "r",
            "h1",
            "sha",
            &plan
        ));
        for (path, value) in [
            ("/candidate/plan/version", json!(2)),
            ("/candidate/signature", json!("untrusted")),
            ("/candidate/archive/sha256", json!("other")),
            ("/candidate/requirements", json!("other")),
            ("/candidate/baseline/active", json!({"digest":"old"})),
            ("/restored/impacts/0/revision", json!(2)),
        ] {
            let mut changed = job.clone();
            *changed.pointer_mut(path).unwrap() = value;
            assert!(!ok(&changed, &baseline), "{path}");
        }
        for (field, v) in [
            ("root", json!("other")),
            ("project", json!("other")),
            ("approvals", json!(["other"])),
            ("installed_digest", json!("other")),
            ("first", json!({"root":"used"})),
            ("state", json!("blocked")),
        ] {
            let mut old = job.clone();
            old[field] = v;
            assert!(!ok(&old, &baseline));
        }
        for (path, v) in [
            ("/projects", json!(["p", "other"])),
            ("/impacts/0/in_flight", json!(true)),
            ("/impacts/0/selection", json!({"id":"other"})),
            ("/active", json!({"digest":"other"})),
        ] {
            let mut changed = baseline.clone();
            *changed.pointer_mut(path).unwrap() = v;
            assert!(!ok(&job, &changed));
            let mut old = job.clone();
            old["restored"] = changed.clone();
            assert!(!ok(&old, &changed));
        }
    }
}
