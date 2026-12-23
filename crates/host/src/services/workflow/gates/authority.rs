//! What an accepted H1 authorises besides the definition. The default
//! development scope is the internal team, the managed environment and
//! synthetic data only; accepting H1 grants it. Anything wider is asked for
//! separately.
use super::*;

const SCOPE: &str = "synthetic_only";
const ENVIRONMENT: &str = "managed";

/// The operation through which this service writes the development grant.
fn operation(r: &Value) -> Option<&Value> {
    r["contract"]["operations"]
        .as_object()?
        .values()
        .find(|op| op["effect"] == "workflow" && op["fixed"]["binding"] == "authorize")
}

/// The service through which the request that owns this workflow delegates the
/// development, with the consumer its binding belongs to. `None` for a workflow
/// no request owns.
pub(crate) fn delegated_service(w: &Workspace, project: &str, root: &str) -> Result<Option<Value>> {
    let db = Ledger::open(w)?;
    let tx = db.read();
    let Some(owner) = tx.get("workflow_owner", &hash(&(project, root)))? else {
        return Ok(None);
    };
    let r = tx.load(owner.as_str().ok_or_else(denied)?)?;
    Ok(operation(&r)
        .and_then(|op| {
            op["fixed"]["services"][r["input"]["intent"].as_str().unwrap_or_default()].as_str()
        })
        .map(|service| {
            json!({"consumer":r["service"],"consumer_version":r["version"],"service":service})
        }))
}

/// The scope the development of this definition needs, and whether accepting H1
/// includes it.
pub(super) fn development(w: &Workspace, r: &Value, d: &Value) -> Result<Value> {
    let Some(service) = operation(r).and_then(|op| {
        op["fixed"]["services"][r["input"]["intent"].as_str().unwrap_or_default()].as_str()
    }) else {
        return Ok(Value::Null);
    };
    let destination = super::super::super::registry::destination(w, r, service, 1).ok();
    let project = text(r, "project_id")?;
    let team = destination
        .as_deref()
        .map(|to| domains::release::lifecycle::internal_team(w, project, to))
        .transpose()?;
    let locked = d["data"]["extension"]["engineering"]
        .as_str()
        .filter(|s| !s.trim().is_empty());
    let elsewhere = locked.is_some() && destination.is_some() && locked != destination.as_deref();
    // Before the operator bound a team the scope can only be the default one;
    // the grant checks the team again when it is written.
    let included = team != Some(false) && !elsewhere;
    Ok(json!({"scope":SCOPE,"environment":ENVIRONMENT,
        "team":if team == Some(false) {"external"} else {"internal"},
        "destination":destination,"included":included}))
}

/// Remembers that the person who accepted this H1 was shown the scope.
pub(super) fn record(r: &mut Value, gate: &Value, subject: &str) {
    if gate["kind"] == "definition" && gate["development"]["included"] == true {
        r["development_grant"] = json!({"execution_id":gate["execution_id"],
            "outputs":gate["outputs"],"subject":subject});
    }
}

pub(super) fn granted(r: &Value, d: &Value) -> bool {
    let grant = &r["development_grant"];
    d["kind"] == "definition"
        && d["signed"] == true
        && d["development"]["included"] == true
        && ((grant["execution_id"].is_string()
            && grant["execution_id"] == d["execution_id"]
            && grant["outputs"] == d["outputs"])
            || d["decided_by"]["kind"] == "delegate")
}

/// Whose authority the grant carries: the signer of H1, or the person the
/// manager decided for.
pub(super) fn signer(r: &Value, gate: &Value) -> Result<String> {
    let subject = if gate["decided_by"]["kind"] == "delegate" {
        &gate["decided_by"]["on_behalf_of"]
    } else {
        &r["development_grant"]["subject"]
    };
    subject.as_str().map(str::to_owned).ok_or_else(denied)
}

/// The opinion on a separate authorisation, which nothing but its scope decides.
pub(super) fn opinion(d: &Value) -> Value {
    let development = &d["development"];
    let internal = development["team"] == "internal";
    let row = |id: &str, title: &str, evidence: &str| json!({"id":id,"title":title,"verdict":"passed","evidence":[evidence]});
    json!({"schema_version":1,"decision_point":"authorization",
        "subject":{"root_instance_id":d["instance_id"],"execution_id":d["execution_id"],
            "output_id":d["output"],"revision":1},
        "criteria":[row("development_scope_basis","H1 签署有效","授权绑定本次已签定义"),
            row("development_scope_data","只共享公开说明和合成样例","原件、留验和私有材料不出本项目")],
        "blocking":[],"deferred":[],"conclusion":"accept",
        "reasons":[if internal {
            "研发范围需要单独确认"
        } else {
            "研发项目不是本机内部团队，超出 H1 默认范围，须单独授权"
        }],
        "reviewers":[],"computed_at":now()})
}

/// What the service may know about the manager of its workflow: the same list the
/// manager works from, so that both agree on who moves next.
pub(super) fn controller(w: &Workspace, r: &Value) -> Result<Value> {
    let Some(root) = r["workflows"].as_array().and_then(|v| v.first()?.as_str()) else {
        return Ok(Value::Null);
    };
    let engine = w.project_engine(Some(text(r, "project_id")?))?;
    engine.manager_outlook(root)
}

/// Writes the development grant once and tells the workflow about it.
pub(super) fn authorize(
    app: &App,
    r: &mut Value,
    target: &str,
    fixed: &Value,
    p: &Value,
    gate: &Value,
    subject: &str,
) -> Result<Value> {
    let w = app.workspace()?;
    let project = text(r, "project_id")?;
    let root = r["workflows"][0].clone();
    let mut actor = principal(app, r, subject)?;
    if gate["decided_by"]["kind"] == "delegate" {
        // The audit record says the platform wrote this for the person after their
        // manager's decision, not that they were at the workbench.
        actor.channel = Some("silent-delegate".into());
    }
    let command = super::super::super::runner::command(r, target)?;
    let (domain, epoch) = w
        .domain_packages()?
        .project_binding(project)?
        .ok_or_else(denied)?;
    require(
        gate["signed"] == true
            && gate["authorization"].is_null()
            && gate["data"]["delivery_route"] == "delegated"
            && fixed["services"][text(&r["input"], "intent")?] == p["service"],
        "未签署或已有授权",
    )?;
    let dest = super::super::super::registry::destination(&w, r, text(p, "service")?, 1)?;
    let id = text(gate, "confirmation_id")?;
    domains::dispatch(
        app,
        target,
        json!({"project_id":project,"domain_id":domain,"epoch":epoch,
        "entity_id":id,"expected_revision":0,"command_id":command,"type_ref":text(fixed,"type_ref")?,
        "data":{"root":root,"confirmation":id,"destination":dest,"environment":ENVIRONMENT,
        "scope":SCOPE,"kind":"workflow.delegation.authorization"}}),
        RequestOrigin::Operator(&actor),
    )?;
    announce(&w, project, &root, id, &dest)?;
    Ok(json!({"applied":true}))
}

fn announce(w: &Workspace, project: &str, root: &Value, id: &str, dest: &str) -> Result<()> {
    let engine = w.project_engine(Some(project))?;
    let event_command = format!("delegation-authorized:{id}");
    let detail = json!({
        "root_instance_id": root,
        "instance_id": root,
        "change": {
            "kind": "delegation.authorized",
            "confirmation": id,
            "destination": dest,
            "environment": ENVIRONMENT,
            "scope": SCOPE
        }
    });
    let fingerprint = hash(&(&event_command, &detail));
    if engine
        .store
        .replay_commit(&event_command, &fingerprint)?
        .is_some()
    {
        return Ok(());
    }
    let event = devdesk_core::concurrency::ResourceKey::new("event_entry", event_command.clone());
    let now_ms = now();
    engine
        .store
        .commit_changes(&devdesk_core::concurrency::PreparedChangeSet {
            command_id: event_command,
            fingerprint,
            read_set: devdesk_core::concurrency::ReadSet::new(vec![
                devdesk_core::concurrency::ResourceVersion {
                    resource: event.clone(),
                    revision: 0,
                },
            ])?,
            changes: vec![devdesk_core::concurrency::ResourceChange {
                resource: event,
                value: json!({
                    "target": root,
                    "kind": "workflow.runtime",
                    "time": now_ms,
                    "detail": detail.to_string(),
                }),
            }],
            result: json!({"authorized": true, "confirmation": id, "destination": dest}),
            time: now_ms as i64,
        })?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn h1(included: bool) -> Value {
        json!({"kind":"definition","signed":true,"execution_id":"run","outputs":{"result":"o"},
            "instance_id":"root","output":"o","decided_by":{"kind":"human","subject":"p"},
            "development":{"included":included,"team":if included {"internal"} else {"external"}}})
    }

    #[test]
    fn accepting_h1_grants_the_default_scope_and_nothing_wider() {
        let mut r = json!({});
        record(&mut r, &h1(true), "p");
        assert!(granted(&r, &h1(true)));
        assert_eq!(signer(&r, &h1(true)).unwrap(), "p");
        assert!(
            !granted(&r, &h1(false)),
            "the team changed to an external one"
        );
        let mut later = h1(true);
        later["execution_id"] = json!("another round");
        assert!(!granted(&r, &later), "a new H1 needs its own acceptance");
        let mut wide = json!({});
        record(&mut wide, &h1(false), "p");
        assert!(
            !granted(&wide, &h1(true)),
            "nobody was shown the default scope"
        );
        // An H1 signed before this rule grants nothing by itself.
        assert!(!granted(&json!({}), &h1(true)));
    }

    #[test]
    fn a_delegated_h1_carries_the_authority_of_the_person_behind_it() {
        let mut d = h1(true);
        d["decided_by"] = json!({"kind":"delegate","on_behalf_of":"keeper"});
        assert!(granted(&json!({}), &d));
        assert_eq!(signer(&json!({}), &d).unwrap(), "keeper");
    }

    #[test]
    fn a_separate_authorisation_shows_the_same_opinion_structure() {
        let schema: Value = serde_json::from_str(include_str!(
            "../../../../../../schemas/acceptance-opinion.schema.json"
        ))
        .unwrap();
        for included in [true, false] {
            DomainPackages::validate_service(&schema, &opinion(&h1(included))).unwrap();
        }
    }
}
