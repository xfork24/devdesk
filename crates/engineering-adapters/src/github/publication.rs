//! Rule and actor verification for remote GitHub publication writes.
use super::*;
use std::collections::{BTreeMap, BTreeSet};

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Policy {
    targets: Vec<Target>,
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Target {
    repository: String,
    branch: String,
    actor_id: u64,
    policy: Mode,
}

#[derive(serde::Deserialize)]
#[serde(tag = "mode", rename_all = "snake_case", deny_unknown_fields)]
enum Mode {
    Protected {
        required_checks: BTreeMap<String, u64>,
        minimum_approvals: u64,
    },
    LocalUnprotected,
}

impl Policy {
    fn read(root: &Path) -> Result<Self> {
        let path = root.join("github-publication-policy.json");
        reject_symlink(&path).map_err(|_| blocked("发布策略文件不能是符号链接"))?;
        let bytes = std::fs::read(path).map_err(|_| {
            blocked("请在 Host 的 core 目录配置 github-publication-policy.json 并登记仓库、目标分支和发布账号 ID")
        })?;
        serde_json::from_slice(&bytes)
            .map_err(|_| blocked("github-publication-policy.json 格式无效，请核对发布策略"))
    }
}

/// Whether a project can publish to `repository` at all: to its mainline, and to the
/// branches of its own features. Publishing asks the same at the end of the work.
/// `mainline`: `None` while the repository is not connected and the branch is not known.
pub(crate) fn registered(root: &Path, repository: &str, mainline: Option<&str>) -> Result<()> {
    let policy = Policy::read(root)?;
    let has = |wanted: &dyn Fn(&str) -> bool| {
        policy.targets.iter().any(|target| {
            target.repository.eq_ignore_ascii_case(repository) && wanted(&target.branch)
        })
    };
    let features = |branch: &str| branch.ends_with("features/*");
    if !has(&|branch| mainline.map_or(!features(branch), |name| branch == name)) {
        return Err(blocked(&format!(
            "发布策略没有登记 {repository} 的{}",
            mainline.map_or("主干分支".into(), |name| format!("目标分支 {name}"))
        )));
    }
    if !has(&features) {
        return Err(blocked(&format!(
            "发布策略没有登记 {repository} 的研发分支 devdesk/features/*"
        )));
    }
    Ok(())
}

pub(crate) fn actor(row: &Value) -> Option<GitHubActor> {
    let id = row["id"].as_u64().filter(|id| *id > 0)?;
    let login = row["login"].as_str().filter(|login| {
        !login.is_empty()
            && login.len() <= 100
            && login
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || b"-_[]".contains(&byte))
    })?;
    Some(GitHubActor {
        id,
        login: login.into(),
    })
}

pub(crate) fn blocked(message: &str) -> Error {
    err("github_publication_blocked", message).technical_not_applied()
}

pub(crate) const PRIVATE_RULES_UNAVAILABLE: &str = "github_private_rules_plan_unavailable";

impl GitHubPullRequests {
    pub(crate) fn authorize_publication(
        &self,
        repository: &str,
        branch: &str,
        source: &str,
        actor: &GitHubActor,
        read: impl Fn(&str) -> Result<Value>,
    ) -> Result<(String, Vec<u64>)> {
        Self::validate_repository_branch(repository, branch)?;
        let root = self
            .root
            .as_ref()
            .ok_or_else(|| blocked("指定 GitHub 发布策略前不能写入"))?;
        let policy = Policy::read(root)?;
        let feature_branch = DeliveryBranch::is(branch, WorkspaceSlotKind::Primary);
        let has_exact = policy.targets.iter().any(|target| {
            target.repository.eq_ignore_ascii_case(repository) && target.branch == branch
        });
        let mut targets = policy.targets.iter().filter(|target| {
            target.repository.eq_ignore_ascii_case(repository)
                && if has_exact {
                    target.branch == branch
                } else {
                    feature_branch
                        && target.branch.strip_suffix("/*")
                            == branch.rsplit_once('/').map(|(stem, _)| stem)
                        && matches!(target.policy, Mode::LocalUnprotected)
                }
        });
        let target = targets
            .next()
            .filter(|_| targets.next().is_none())
            .ok_or_else(|| blocked("发布策略未登记唯一的 GitHub 仓库和目标分支"))?;
        if target.actor_id != actor.id {
            return Err(blocked(
                "实际 GitHub 账号与目标登记的发布账号 ID 不一致，请更新 DevDesk 凭据",
            ));
        }
        authorize_rules(&target.policy, repository, branch, source, actor.id, &read)
    }
}

fn authorize_rules(
    mode: &Mode,
    repository: &str,
    branch: &str,
    source: &str,
    actor_id: u64,
    read: &impl Fn(&str) -> Result<Value>,
) -> Result<(String, Vec<u64>)> {
    let remote = read(&format!(
        "repos/{repository}/branches/{}",
        crate::github_delivery::segment(branch)
    ))?;
    if remote["name"] != branch {
        return Err(blocked("GitHub 未确认发布策略所指定的确切分支"));
    }
    let repo = read(&format!("repos/{repository}"))?;
    if !repo["full_name"]
        .as_str()
        .is_some_and(|name| name.eq_ignore_ascii_case(repository))
    {
        return Err(blocked(
            "GitHub 未确认发布策略指定的仓库身份，请核对仓库是否已迁移",
        ));
    }
    let branch_rules = format!(
        "repos/{repository}/rules/branches/{}?per_page=100",
        crate::github_delivery::segment(branch)
    );
    match mode {
        Mode::LocalUnprotected => {
            if remote["protected"] != false {
                return Err(blocked(
                    "本地发布策略只允许无分支保护和无生效规则的隔离分支",
                ));
            }
            match read(&branch_rules) {
                Ok(rules) if rules.as_array().is_some_and(Vec::is_empty) => {}
                Err(error)
                    if error.code == PRIVATE_RULES_UNAVAILABLE
                        && repo["private"] == true
                        && repo["visibility"] == "private"
                        && repo["fork"] == false
                        && repo["owner"]["type"] == "User"
                        && repo["owner"]["id"].as_u64() == Some(actor_id) => {}
                Err(error) => return Err(error),
                Ok(_) => {
                    return Err(blocked(
                        "隔离分支存在生效规则，或 GitHub 未返回可核验的规则列表",
                    ));
                }
            }
            Ok(("local_unprotected".into(), vec![]))
        }
        Mode::Protected {
            required_checks,
            minimum_approvals,
        } => {
            if source != "devdesk" || remote["protected"] != true {
                return Err(blocked(
                    "受保护发布需要 DevDesk 保存的专用凭据和已生效的 GitHub 分支规则",
                ));
            }
            if repo["permissions"]["push"] != true
                || repo["permissions"]["admin"] != false
                || repo["permissions"]["maintain"] != false
            {
                return Err(blocked(
                    "GitHub 未确认专用账号为非管理员的仓库写入者，请检查账号权限",
                ));
            }
            let rules = read(&branch_rules)?;
            let rule_ids = required_rules(&rules, required_checks, *minimum_approvals)?;
            for id in &rule_ids {
                let details = read(&format!(
                    "repos/{repository}/rulesets/{id}?includes_parents=true"
                ))?;
                if details["id"] != *id
                    || details["enforcement"] != "active"
                    || !details["bypass_actors"]
                        .as_array()
                        .is_some_and(Vec::is_empty)
                {
                    return Err(blocked(
                        "GitHub 规则存在旁路或账号无法读取旁路状态，请管理员移除旁路并提供可核对的规则读取权限",
                    ));
                }
            }
            Ok(("protected".into(), rule_ids))
        }
    }
}

fn required_rules(
    response: &Value,
    expected_checks: &BTreeMap<String, u64>,
    minimum_approvals: u64,
) -> Result<Vec<u64>> {
    let rules = response
        .as_array()
        .filter(|rules| !rules.is_empty() && rules.len() < 100)
        .ok_or_else(|| blocked("GitHub 未返回完整的目标分支生效规则"))?;
    let mut ids = BTreeSet::new();
    let mut checks = BTreeSet::new();
    let mut approvals = 0;
    for rule in rules {
        ids.insert(
            rule["ruleset_id"]
                .as_u64()
                .filter(|id| *id > 0)
                .ok_or_else(|| blocked("GitHub 未提供生效规则的 ruleset ID"))?,
        );
        let params = &rule["parameters"];
        match rule["type"].as_str() {
            Some("pull_request") if params["dismiss_stale_reviews_on_push"] == true => {
                approvals = approvals.max(
                    params["required_approving_review_count"]
                        .as_u64()
                        .unwrap_or(0),
                );
            }
            Some("required_status_checks")
                if params["strict_required_status_checks_policy"] == true =>
            {
                for check in params["required_status_checks"]
                    .as_array()
                    .into_iter()
                    .flatten()
                {
                    if let (Some(context), Some(integration)) =
                        (check["context"].as_str(), check["integration_id"].as_u64())
                        && expected_checks.get(context) == Some(&integration)
                        && integration > 0
                    {
                        checks.insert(context);
                    }
                }
            }
            _ => {}
        }
    }
    if expected_checks.is_empty() || checks.len() != expected_checks.len() {
        return Err(blocked(
            "配置预期的 required checks、来源 GitHub App，并启用目标更新后的重新检查",
        ));
    }
    if minimum_approvals == 0 || approvals < minimum_approvals {
        return Err(blocked(
            "配置足够的 required reviews，并在新提交后撤销陈旧审批",
        ));
    }
    Ok(ids.into_iter().collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn checks_rule() -> Value {
        json!({
            "type": "required_status_checks", "ruleset_id": 10,
            "parameters": {
                "strict_required_status_checks_policy": true,
                "required_status_checks": [{"context": "ci", "integration_id": 42}],
            }
        })
    }

    fn review_rule() -> Value {
        json!({
            "type": "pull_request", "ruleset_id": 11,
            "parameters": {
                "required_approving_review_count": 1,
                "dismiss_stale_reviews_on_push": true,
            }
        })
    }

    #[test]
    fn protected_publication_requires_checked_rules_without_bypass() {
        let policy = serde_json::from_value::<Policy>(json!({
            "targets": [{"repository": "owner/repo", "branch": "release/qa", "actor_id": 17,
                "policy": {"mode": "protected", "required_checks": {"ci": 42}, "minimum_approvals": 1}}]
        })).unwrap();
        let mode = &policy.targets[0].policy;
        let authorize =
            |source, rules, permissions, bypass| {
                authorize_rules(mode, "owner/repo", "release/qa", source, 17, &|endpoint| {
                    match endpoint {
                        "repos/owner/repo/branches/release%2Fqa" => {
                            Ok(json!({"name":"release/qa","protected":true}))
                        }
                        "repos/owner/repo" => {
                            Ok(json!({"full_name":"owner/repo","permissions":permissions}))
                        }
                        "repos/owner/repo/rules/branches/release%2Fqa?per_page=100" => {
                            Ok(Value::clone(&rules))
                        }
                        "repos/owner/repo/rulesets/10?includes_parents=true" => {
                            Ok(json!({"id":10,"enforcement":"active","bypass_actors":bypass}))
                        }
                        "repos/owner/repo/rulesets/11?includes_parents=true" => {
                            Ok(json!({"id":11,"enforcement":"active","bypass_actors":[]}))
                        }
                        _ => panic!("unexpected endpoint {endpoint}"),
                    }
                })
            };
        let member = json!({"push":true,"admin":false,"maintain":false});
        let complete = json!([checks_rule(), review_rule()]);
        assert_eq!(
            authorize("devdesk", complete.clone(), member.clone(), json!([])).unwrap(),
            ("protected".into(), vec![10, 11]),
        );
        let mut wrong_source = checks_rule();
        wrong_source["parameters"]["required_status_checks"][0]["integration_id"] = json!(43);
        for (source, rules, permissions, bypass) in [
            ("environment", complete.clone(), member.clone(), json!([])),
            (
                "devdesk",
                json!([wrong_source, review_rule()]),
                member.clone(),
                json!([]),
            ),
            ("devdesk", json!([checks_rule()]), member.clone(), json!([])),
            ("devdesk", json!([review_rule()]), member.clone(), json!([])),
            (
                "devdesk",
                complete.clone(),
                json!({"push":true,"admin":true,"maintain":false}),
                json!([]),
            ),
            ("devdesk", complete.clone(), member.clone(), Value::Null),
            (
                "devdesk",
                complete,
                member,
                json!([{"actor_type":"Team","actor_id":18}]),
            ),
        ] {
            assert_eq!(
                authorize(source, rules, permissions, bypass)
                    .unwrap_err()
                    .code,
                "github_publication_blocked"
            );
        }
    }

    #[test]
    fn private_free_rules_response_is_only_accepted_for_owned_unprotected_repositories() {
        let private = json!({"full_name":"owner/repo","private":true,"visibility":"private",
            "fork":false,"owner":{"type":"User","id":17}});
        let authorize = |repository: Value, protected, rules: Result<Value>| {
            authorize_rules(
                &Mode::LocalUnprotected,
                "owner/repo",
                "main",
                "devdesk",
                17,
                &|endpoint| match endpoint {
                    "repos/owner/repo/branches/main" => {
                        Ok(json!({"name":"main","protected":protected}))
                    }
                    "repos/owner/repo" => Ok(repository.clone()),
                    "repos/owner/repo/rules/branches/main?per_page=100" => rules.clone(),
                    _ => panic!("unexpected endpoint {endpoint}"),
                },
            )
        };
        let plan = || Err(err(PRIVATE_RULES_UNAVAILABLE, "Private Free"));
        assert_eq!(
            authorize(private.clone(), false, plan()).unwrap().0,
            "local_unprotected"
        );
        assert!(authorize(private.clone(), false, Ok(json!([]))).is_ok());
        assert!(authorize(private.clone(), true, plan()).is_err());
        assert!(authorize(private.clone(), false, Err(blocked("Forbidden"))).is_err());
        assert!(authorize(private.clone(), false, Ok(json!([review_rule()]))).is_err());
        for (path, value) in [
            ("/private", json!(false)),
            ("/visibility", json!("public")),
            ("/fork", json!(true)),
            ("/owner/type", json!("Organization")),
            ("/owner/id", json!(42)),
        ] {
            let mut unavailable = private.clone();
            *unavailable.pointer_mut(path).unwrap() = value;
            assert!(authorize(unavailable, false, plan()).is_err(), "{path}");
        }
    }

    #[test]
    fn a_repository_is_registered_with_its_mainline_and_its_feature_branches() {
        let dir = tempfile::tempdir().unwrap();
        let save = |branches: &[&str]| {
            let targets = branches
                .iter()
                .map(|branch| {
                    json!({"repository":"Owner/Repo","branch":branch,"actor_id":1,
                        "policy":{"mode":"local_unprotected"}})
                })
                .collect::<Vec<_>>();
            let file = dir.path().join("github-publication-policy.json");
            std::fs::write(file, json!({"targets":targets}).to_string()).unwrap();
        };
        let ask = |repository: &str, mainline| registered(dir.path(), repository, mainline);
        assert!(ask("owner/repo", None).is_err(), "no policy at all");
        save(&["main", "devdesk/features/*"]);
        ask("owner/repo", None).unwrap();
        ask("owner/repo", Some("main")).unwrap();
        let other = ask("owner/repo", Some("next")).unwrap_err().message;
        assert!(other.contains("next"), "{other}");
        assert!(ask("owner/other", None).is_err());
        save(&["main"]);
        assert!(
            ask("owner/repo", None).is_err(),
            "features have nowhere to go"
        );
        save(&["devdesk/features/*"]);
        assert!(ask("owner/repo", None).is_err(), "the mainline is missing");
    }
}
