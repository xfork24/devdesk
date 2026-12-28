//! How a request's approvals are decided. The mode is chosen once, when the
//! request is submitted; choosing `silent` is the only authorisation a person
//! gives for the manager to decide in their place, so only a person at a Host
//! session can choose it.
use super::*;

pub(crate) fn rehearsal() -> bool {
    std::env::var("DEVDESK_APPROVAL_REHEARSAL").as_deref() == Ok("1")
}

pub(crate) fn silent(input: &Value) -> bool {
    input["approval_mode"] == "silent"
}

/// The applicant must not sign their own definition, acceptance or release.
/// Compare the canonical identity and the external subject when one is supplied.
/// A separate development authorization is intentionally not a formal gate.
pub(super) fn independent(r: &Value, subject: &str, asserted: &Value) -> Result<()> {
    if grant(r).is_none()
        && (r["subject"] == subject || asserted.as_str().is_some_and(|s| r["subject"] == s))
    {
        return Err(err(
            "permission_denied",
            "申请人不能签署自己的正式关卡，请由独立授权人通过 Host 会话或登记的身份提供方签署",
        ));
    }
    Ok(())
}

/// Called before a request is saved, so a refused mode starts nothing.
pub(super) fn admit(a: &Access, input: &Value) -> Result<()> {
    admit_in(a, input, rehearsal())
}

fn admit_in(a: &Access, input: &Value, trial: bool) -> Result<()> {
    check_mode(input, trial)?;
    if silent(input) {
        human(a)?;
    }
    Ok(())
}

pub(crate) fn check_mode(input: &Value, trial: bool) -> Result<()> {
    if silent(input) && !trial {
        return Err(err(
            "permission_denied",
            "静默审批仅限隔离演练，正式申请请选择 interactive 并由授权人逐项签署",
        ));
    }
    Ok(())
}

fn human(a: &Access) -> Result<()> {
    if a.local {
        return Ok(());
    }
    Err(err(
        "permission_denied",
        "静默审批须由操作员在本机工作台提交，服务令牌不能授权主管代为决定",
    ))
}

/// The grant a silent request puts on its root workflow. `None` for every other
/// request, including all that predate the mode.
pub(crate) fn grant(request: &Value) -> Option<Value> {
    grant_in(request, rehearsal())
}

fn grant_in(request: &Value, trial: bool) -> Option<Value> {
    (trial && silent(&request["input"]) && request["source"] == release::LOCAL_SOURCE).then(|| {
        json!({"mode":"silent",
            "granted_by":{"subject_id":request["subject"],"source":"domain_service"},
            "granted_at":request["created_at"],"request_id":request["id"],
            "covers_delegations":true,"revoked_at":null})
    })
}

/// Puts the grant on the root workflow as soon as that exists. A self-planned
/// run reserves its root before it starts, so this is asked again on each look.
/// It never changes a grant that is there, revoked or not.
pub(super) fn ensure(w: &Workspace, r: &Value, root: &str) -> Result<()> {
    use devdesk_core::{InvocationContext, extension_runtime::WorkflowHeaderFacts};
    let Some(grant) = grant(r) else {
        return Ok(());
    };
    let project = text(r, "project_id")?;
    let engine = w.project_engine(Some(project))?;
    let facts = match WorkflowHeaderFacts::read(&engine, root) {
        Err(error) if error.code == "not_found" => return Ok(()),
        other => other?,
    };
    if facts.instance.approval_grant.is_some() || facts.active().is_err() {
        return Ok(());
    }
    let grant = serde_json::from_value(grant).map_err(|_| invalid())?;
    let context = InvocationContext::operator(
        Some(project.into()),
        text(r, "subject")?.into(),
        "domain_service",
    );
    let command = format!("approval-grant:{}", text(r, "id")?);
    engine
        .grant_approval(root, grant, &command, &context)
        .map(|_| ())
}

/// Whether the manager of this request's workflow decides in the person's place.
pub(super) fn unattended(w: &Workspace, r: &Value, root: &str) -> Result<bool> {
    let engine = w.project_engine(Some(text(r, "project_id")?))?;
    match engine.silent_run(root) {
        Err(error) if error.code == "not_found" => Ok(false),
        other => other,
    }
}

/// The workflow whose manager called the service that owns `request`. A chain of
/// calls leads back to the one that started it.
pub(crate) fn caller(w: &Workspace, request: &str) -> Result<Option<devdesk_domain::GrantOrigin>> {
    let db = Ledger::open(w)?;
    let tx = db.read();
    let row = |id: &str| match tx.load(id) {
        Err(error) if error.code == "permission_denied" => Ok(None),
        other => other.map(Some),
    };
    let Some(own) = row(request)? else {
        return Ok(None);
    };
    let Some(first) = own["root_request_id"]
        .as_str()
        .map(row)
        .transpose()?
        .flatten()
    else {
        return Ok(None);
    };
    Ok((first["source"] == "workflow")
        .then(|| first["subject"].as_str()?.strip_prefix("workflow:"))
        .flatten()
        .zip(first["project_id"].as_str())
        .map(|(root, project)| devdesk_domain::GrantOrigin {
            project_id: project.into(),
            root_instance_id: root.into(),
        }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn access(local: bool) -> Access {
        Access {
            organization: None,
            subject: "someone".into(),
            owner: "o".into(),
            role: "requester".into(),
            scope: "s".into(),
            source: "site".into(),
            local,
        }
    }

    #[test]
    fn a_token_may_submit_but_never_in_silent_mode() {
        admit(&access(false), &json!({})).unwrap();
        admit(&access(false), &json!({"approval_mode":"interactive"})).unwrap();
        let input = json!({"approval_mode":"silent"});
        admit_in(&access(true), &input, true).unwrap();
        assert_eq!(
            admit_in(&access(true), &input, false).unwrap_err().code,
            "permission_denied"
        );
        assert_eq!(
            admit_in(&access(false), &input, true).unwrap_err().code,
            "permission_denied"
        );
    }

    #[test]
    fn only_a_person_at_the_host_can_grant_silence() {
        human(&access(true)).unwrap();
        assert_eq!(human(&access(false)).unwrap_err().code, "permission_denied");
        let mut request = json!({"id":"r","source":"host","subject":"p","created_at":5,
            "input":{"approval_mode":"silent"}});
        assert!(grant_in(&request, false).is_none());
        let given = grant_in(&request, true).unwrap();
        assert_eq!(given["granted_by"]["subject_id"], "p");
        assert_eq!(
            (
                &given["request_id"],
                &given["granted_at"],
                &given["revoked_at"]
            ),
            (&json!("r"), &json!(5), &Value::Null)
        );
        request["source"] = json!("site");
        assert!(grant_in(&request, true).is_none());
        assert!(grant(&json!({"input":{}})).is_none());
    }
}
