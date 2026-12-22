//! How a request's approvals are decided. The mode is chosen once, when the
//! request is submitted; choosing `silent` is the only authorisation a person
//! gives for the manager to decide in their place, so only a person at a Host
//! session can choose it.
use super::*;

/// Whether the kernel can record a manager's decision under a grant. The kernel
/// half of the silent path (work item E2) removes this constant together with
/// its only use in [`admit`]; nothing else depends on it.
const KERNEL_DECIDES_UNDER_A_GRANT: bool = false;

pub(crate) fn silent(input: &Value) -> bool {
    input["approval_mode"] == "silent"
}

/// Called before a request is saved, so a refused mode starts nothing.
pub(super) fn admit(a: &Access, input: &Value) -> Result<()> {
    if !silent(input) {
        return Ok(());
    }
    require(
        KERNEL_DECIDES_UNDER_A_GRANT,
        "静默审批尚未开放：主管还不能代为记录决定。请改用交互审批后重新提交",
    )?;
    human(a)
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
    (silent(&request["input"]) && request["source"] == release::LOCAL_SOURCE).then(|| {
        json!({"mode":"silent",
            "granted_by":{"subject_id":request["subject"],"source":"domain_service"},
            "granted_at":request["created_at"],"request_id":request["id"],
            "covers_delegations":true,"revoked_at":null})
    })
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
    fn silent_is_refused_with_its_reason_until_the_kernel_can_decide_under_a_grant() {
        admit(&access(false), &json!({})).unwrap();
        admit(&access(false), &json!({"approval_mode":"interactive"})).unwrap();
        let refused = admit(&access(true), &json!({"approval_mode":"silent"})).unwrap_err();
        assert!(
            refused.message.contains("静默审批尚未开放"),
            "{}",
            refused.message
        );
    }

    #[test]
    fn only_a_person_at_the_host_can_grant_silence() {
        human(&access(true)).unwrap();
        assert_eq!(human(&access(false)).unwrap_err().code, "permission_denied");
        let mut request = json!({"id":"r","source":"host","subject":"p","created_at":5,
            "input":{"approval_mode":"silent"}});
        let given = grant(&request).unwrap();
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
        assert!(grant(&request).is_none());
        assert!(grant(&json!({"input":{}})).is_none());
    }
}
