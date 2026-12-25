use super::*;

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, serde::Serialize, serde::Deserialize)]
pub(super) enum Owner {
    Workflow(String),
    Material(String),
}
impl Owner {
    pub(super) fn file(&self) -> String {
        let (prefix, id) = match self {
            Self::Workflow(id) => ("workflow", id),
            Self::Material(id) => ("context", id),
        };
        format!("{prefix}-{:x}", Sha256::digest(id.as_bytes()))
    }
}

// A command may use the local redo protocol only if its implicit writes
// are known. Shared predicates and all structural changes keep the existing
// atomic SQL path. Never trust a path or an owner supplied in a command.
pub(super) fn route(p: &PreparedChangeSet) -> Option<Owner> {
    if p.read_set.versions().iter().any(|v| {
        matches!(
            v.resource.kind.as_str(),
            "owner_context"
                | "workflow_root_event"
                | "workflow_root_decisions"
                | "workflow_step_decisions"
                | "workflow_step_rejected_decision"
                | "workflow_plan_decisions"
                | "workflow_tree_waits"
                | "workflow_pause_intervals"
        ) || (v.resource.kind == "selected_record"
            && !serde_json::from_str::<(String, String, String)>(&v.resource.id).is_ok_and(
                |(kind, _, _)| {
                    matches!(
                        kind.as_str(),
                        "workflow_active_wait"
                            | "workflow_driver_root"
                            | "workflow_dispatch_source"
                            | "workflow_active_pause"
                            | "workflow_change_pending"
                    )
                },
            ))
            || (v.resource.kind == "collection" && v.resource.id.starts_with("workflow-"))
    }) {
        return None;
    }
    let step = p
        .changes
        .iter()
        .find(|c| c.resource.kind == "workflow_step")
        .and_then(|c| serde_json::from_str::<(String, String)>(&c.resource.id).ok());
    let mut owner = None;
    let mut wait = false;
    for c in &p.changes {
        let k = &c.resource;
        let old = p.read_set.require(k).ok()?;
        let next = match k.kind.as_str() {
            "workflow_step" if old > 0 => {
                let (instance, execution): (String, String) = serde_json::from_str(&k.id).ok()?;
                if c.value["id"] != execution
                    || c.value["workflow_instance_id"] != instance
                    || !c.value["status"].is_string()
                    || !c.value["step"].is_string()
                {
                    return None;
                }
                Owner::Workflow(instance)
            }
            "context"
                if old > 0
                    && c.value["id"] == k.id
                    && c.value["owner_id"].is_string()
                    && c.value["content"].is_string() =>
            {
                Owner::Material(k.id.clone())
            }
            "event_entry"
                if old == 0
                    && c.value["kind"].is_string()
                    && c.value["target"].is_string()
                    && c.value["detail"].is_string()
                    && c.value["time"].is_i64() =>
            {
                continue;
            }
            "governance" if c.value["id"] == k.id => {
                let r = ConfigurationRecord::from_storage(c.value.clone()).ok()?;
                if r.version == 0
                    || r.version > i64::MAX as u64
                    || r.created_at > i64::MAX as u64
                    || r.revision != old + 1
                    || c.value.get("refs").is_none()
                {
                    return None;
                }
                if r.r#type == "command_context" && r.definition_id == p.command_id && old == 0 {
                    continue;
                }
                let (instance, execution) = step.as_ref()?;
                match r.r#type.as_str() {
                    "workflow_decision"
                        if old == 0
                            && r.definition_id == *instance
                            && r.data["execution_id"] == *execution
                            && r.data["instance_id"] == *instance => {}
                    "workflow_dispatch" | "workflow_input_manifest"
                        if old == 0 && r.definition_id == *execution => {}
                    "workflow_wait_interval"
                        if !wait && r.definition_id == *execution && !r.immutable =>
                    {
                        wait = true
                    }
                    _ => return None,
                }
                continue;
            }
            _ => return None,
        };
        if owner.is_some() {
            return None;
        }
        owner = Some(next);
    }
    owner
}

pub(super) fn trace(p: &PreparedChangeSet, owner: Option<&Owner>) {
    if !performance::trace_active() {
        return;
    }
    let keys = |k: &ResourceKey| match k.kind.as_str() {
        "workflow_header" | "workflow_run_authority" => Some(Owner::Workflow(k.id.clone())),
        "workflow_step"
        | "workflow_step_replace"
        | "workflow_step_delete"
        | "workflow_step_restore"
        | "workflow_step_create"
        | "workflow_step_authority" => serde_json::from_str::<(String, String)>(&k.id)
            .ok()
            .map(|(i, _)| Owner::Workflow(i)),
        "context" => Some(Owner::Material(k.id.clone())),
        _ => None,
    };
    let reads = p
        .read_set
        .versions()
        .iter()
        .filter_map(|v| keys(&v.resource))
        .collect::<BTreeSet<_>>();
    let writes = p
        .changes
        .iter()
        .filter_map(|c| keys(&c.resource))
        .collect::<BTreeSet<_>>();
    let kinds = p
        .changes
        .iter()
        .map(|c| {
            if c.resource.kind == "governance" {
                c.value["type"].as_str().unwrap_or("unknown")
            } else {
                &c.resource.kind
            }
        })
        .collect::<Vec<_>>();
    eprintln!(
        "{}",
        json!({"type":"owner_route","command_sha256":format!("{:x}",Sha256::digest(p.command_id.as_bytes())),
        "writes":kinds,"read_owners":reads.len(),"write_owners":writes.len(),
        "other_reads":p.read_set.versions().iter().filter(|v|keys(&v.resource).is_none()).map(|v|&v.resource.kind).collect::<BTreeSet<_>>(),
        "route":owner.map(Owner::file).unwrap_or_else(||"project".into())})
    );
}

pub(super) fn dependencies(p: &PreparedChangeSet) -> BTreeSet<ResourceKey> {
    p.read_set
        .versions()
        .iter()
        .map(|v| {
            let key = &v.resource;
            match key.kind.as_str() {
                "selected_record" => {
                    let (kind, id, selected) =
                        serde_json::from_str::<(String, String, String)>(&key.id)
                            .expect("validated selection");
                    match kind.as_str() {
                        "workflow_active_wait" => ResourceKey::new("@wait", id),
                        "workflow_dispatch_source" => ResourceKey::new("@dispatch", id),
                        _ => ResourceKey::new("governance", selected),
                    }
                }
                "workflow_dispatch_source" => ResourceKey::new("@dispatch", &key.id),
                "workflow_step_authority" => ResourceKey::new("workflow_step", &key.id),
                "workflow_active_wait" | "workflow_wait_intervals" => {
                    ResourceKey::new("@wait", &key.id)
                }
                _ => key.clone(),
            }
        })
        .collect()
}

pub(super) fn writes(p: &PreparedChangeSet, owner: &Owner) -> BTreeSet<ResourceKey> {
    let mut keys = BTreeSet::from([
        ResourceKey::new("@command", &p.command_id),
        ResourceKey::new("@owner", owner.file()),
    ]);
    for c in &p.changes {
        keys.insert(c.resource.clone());
        if c.value["type"] == "workflow_dispatch" {
            keys.insert(ResourceKey::new(
                "@dispatch",
                c.value["definition_id"].as_str().unwrap_or(""),
            ));
        }
        if c.value["type"] == "workflow_wait_interval" {
            keys.insert(ResourceKey::new(
                "@wait",
                c.value["definition_id"].as_str().unwrap_or(""),
            ));
        }
    }
    if let Owner::Workflow(id) = owner {
        keys.insert(ResourceKey::new("governance", id));
    }
    keys
}

pub(super) fn verify_wait(source: &Connection, p: &PreparedChangeSet) -> Result<()> {
    for c in &p.changes {
        if c.resource.kind != "governance" || c.value["type"] != "workflow_wait_interval" {
            continue;
        }
        let execution = c.value["definition_id"].as_str().unwrap_or("");
        if p.read_set.require(&c.resource)? > 0 {
            let valid=source.query_row("SELECT EXISTS(SELECT 1 FROM governance_records WHERE id=? AND type='workflow_wait_interval' AND definition_id=? AND immutable=0 AND scope=? AND version=?)",params![c.resource.id,execution,c.value["scope"].to_string(),c.value["version"].as_u64()],|r|r.get::<_,bool>(0)).map_err(storage)?;
            require(valid, "等待记录身份已变化")?;
        }
        if c.value["data"]["finished"].is_null() {
            let exists=source.query_row("SELECT EXISTS(SELECT 1 FROM governance_records WHERE type='workflow_wait_interval' AND definition_id=? AND json_extract(data,'$.finished') IS NULL AND id!=?)",params![execution,c.resource.id],|r|r.get::<_,bool>(0)).map_err(storage)?;
            if exists {
                return Err(err("revision_conflict", "执行已有活动等待"));
            }
        }
    }
    Ok(())
}
