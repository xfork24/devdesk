//! Whether every Agent a project would use carries what its role must have. The
//! list is the one the package build is checked against.
use super::{images::Selected, *};
use std::sync::LazyLock;

static ROLES: LazyLock<Value> = LazyLock::new(|| {
    serde_json::from_str(include_str!(
        "../../../../../scripts/check/role-coverage.json"
    ))
    .expect("role-coverage.json is valid")
});

fn split(reference: &str) -> Option<(String, u64)> {
    let (identity, revision) = reference.rsplit_once(':')?;
    Some((identity.to_owned(), revision.parse().ok()?))
}

/// The list describes the newest revision of a role. A package keeps the Agent of an earlier
/// one bound for the older workflows that still name it, and that one is no gap.
fn superseded(roles: &[&str], role: &str) -> bool {
    split(role).is_some_and(|(identity, revision)| {
        roles
            .iter()
            .filter_map(|other| split(other))
            .any(|(other, later)| other == identity && later > revision)
    })
}

/// `required` is met by the same identity at that revision or a later one.
fn carries(held: &[String], required: &str) -> bool {
    let Some((identity, least)) = split(required) else {
        return false;
    };
    held.iter()
        .filter_map(|reference| split(reference))
        .any(|(held, revision)| held == identity && revision >= least)
}

fn required<'a>(roles: &'a Value, role: &str, agent: &str) -> &'a Value {
    let specialist = roles["specialists"]
        .as_object()
        .into_iter()
        .flatten()
        .find(|(prefix, _)| agent.starts_with(prefix.as_str()));
    match specialist {
        Some((_, rule)) => rule,
        None => &roles["roles"][role.rsplit_once(':').map_or(role, |(identity, _)| identity)],
    }
}

pub(super) fn check(selected: &Selected) -> Value {
    let (id, title) = ("agents", "岗位技能");
    let roles: Vec<&str> = selected.agents.iter().map(|b| b.role.as_str()).collect();
    let gaps: Vec<String> = selected
        .agents
        .iter()
        .filter(|bound| !superseded(&roles, &bound.role))
        .filter_map(|bound| {
            let composition = match &bound.composition {
                Ok(composition) => composition,
                Err(reason) => return Some(format!("{} 无法使用（{reason}）", bound.agent)),
            };
            let rule = required(&ROLES, &bound.role, &bound.agent);
            let lacks = |key: &str, held: &[String]| {
                rule[key]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_str)
                    .filter(|reference| !carries(held, reference))
                    .map(str::to_owned)
                    .collect::<Vec<_>>()
            };
            let mut absent = lacks("skills", &composition.skills);
            absent.extend(lacks("tools", &composition.tools));
            (!absent.is_empty()).then(|| format!("{} 缺少 {}", bound.agent, absent.join("、")))
        })
        .collect();
    let mut item = if selected.agents.is_empty() {
        missing(
            id,
            title,
            format!("{} 没有绑定任何岗位 Agent", selected.title),
            "在项目设置中选择规范并保存岗位绑定",
        )
    } else if gaps.is_empty() {
        row(
            id,
            title,
            "passed",
            format!("{} 的 {} 个岗位齐备", selected.title, selected.agents.len()),
        )
    } else {
        missing(
            id,
            title,
            format!("{}：{}", selected.title, gaps.join("；")),
            "在项目设置中采用领域包当前的默认岗位绑定，或换用满足要求的组合",
        )
    };
    item["project"] = json!(selected.title);
    item
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_later_revision_counts_and_an_earlier_or_other_one_does_not() {
        let held = ["demo.skill-a:3".to_owned(), "demo.skill-b:10".to_owned()];
        assert!(carries(&held, "demo.skill-a:3"));
        assert!(carries(&held, "demo.skill-b:9"));
        assert!(!carries(&held, "demo.skill-a:4"));
        assert!(!carries(&held, "demo.skill:1"));
    }

    #[test]
    fn only_the_newest_revision_of_a_role_is_held_to_the_list() {
        let roles = ["demo.lead:2", "demo.lead:10", "demo.dev:1"];
        assert!(superseded(&roles, "demo.lead:2"));
        assert!(!superseded(&roles, "demo.lead:10"));
        assert!(!superseded(&roles, "demo.dev:1"));
    }

    #[test]
    fn a_specialist_is_held_to_its_own_list() {
        let roles = json!({"roles":{"demo.role":{"skills":["demo.wide:1"]}},
            "specialists":{"demo.agent-special-":{"skills":["demo.narrow:1"]}}});
        assert_eq!(
            required(&roles, "demo.role:2", "demo.agent-special-x:1")["skills"][0],
            "demo.narrow:1"
        );
        assert_eq!(
            required(&roles, "demo.role:2", "demo.agent-x:1")["skills"][0],
            "demo.wide:1"
        );
        assert!(required(&roles, "demo.other:1", "demo.agent-x:1").is_null());
    }
}
