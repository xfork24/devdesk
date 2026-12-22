//! Read-only checks of the GitHub side before a request is accepted. They ask the
//! questions `repositories::prepare` asks later, so a request that would stop
//! there is refused with a reason while nothing has been started yet.
use super::*;
use repositories::RepositoryApi;

pub(crate) fn item(id: &str, title: &str, status: &str, detail: String, fix: &str) -> Value {
    let mut row = json!({"id":id,"title":title,"status":status,"detail":detail});
    if !fix.is_empty() {
        row["fix"] = json!(fix);
    }
    row
}

const CONNECTION: &str = "在平台设置的 GitHub 连接中检查账号和权限后重新提交";
const TARGET: (&str, &str) = ("repository.target", "目标仓库");
const TEMPLATE: (&str, &str) = ("repository.template", "模板基线");

/// `requested` is the `repository_request` of the submitted form, `None` when the
/// submitter left the choice to the later conversation.
pub(crate) fn check(api: &impl RepositoryApi, requested: Option<&Value>) -> Vec<Value> {
    let (id, title) = ("github.identity", "GitHub 身份");
    let login = match api.call("GET", "user", None) {
        Ok(Some(user)) if user["login"].as_str().is_some_and(|l| !l.is_empty()) => {
            user["login"].as_str().unwrap_or_default().to_owned()
        }
        Ok(_) => {
            let reason = "GitHub 没有返回当前账号".into();
            return vec![
                item(id, title, "missing", reason, CONNECTION),
                unread(TARGET),
            ];
        }
        Err(error) => {
            return vec![
                item(id, title, "missing", error.message, CONNECTION),
                unread(TARGET),
            ];
        }
    };
    let mut rows = vec![item(
        id,
        title,
        "passed",
        format!("以 {login} 的身份执行"),
        "",
    )];
    let Some(requested) = requested.filter(|value| !value.is_null()) else {
        rows.push(json!({"id":TARGET.0,"title":TARGET.1,"status":"deferred",
            "detail":"申请没有选择仓库","when":"需求分析时向提交人核实仓库，准备仓库的步骤据此检查"}));
        return rows;
    };
    let request = serde_json::from_value::<RepositoryRequest>(requested.clone())
        .map_err(|_| err("invalid_params", "仓库选择不完整"))
        .and_then(|request| request.validate().map(|()| request));
    match request {
        Err(error) => rows.push(item(
            TARGET.0,
            TARGET.1,
            "missing",
            error.message,
            "填写新建或复用，以及 owner/repository 形式的仓库名",
        )),
        Ok(request) => {
            rows.push(target(api, &request, &login));
            if request.mode == RepositoryMode::Create {
                rows.push(match repositories::template_revision() {
                    Ok(digest) => item(
                        TEMPLATE.0,
                        TEMPLATE.1,
                        "passed",
                        format!("模板构建包 {}", &digest[..12]),
                        "",
                    ),
                    Err(error) => item(
                        TEMPLATE.0,
                        TEMPLATE.1,
                        "missing",
                        error.message,
                        "使用完整的发行版 Host",
                    ),
                });
            }
        }
    }
    rows
}

fn unread((id, title): (&str, &str)) -> Value {
    item(
        id,
        title,
        "unchecked",
        "没有可用的 GitHub 身份，无法核对".into(),
        "",
    )
}

fn target(api: &impl RepositoryApi, request: &RepositoryRequest, login: &str) -> Value {
    let missing = |detail: String, fix: &str| item(TARGET.0, TARGET.1, "missing", detail, fix);
    let passed = |detail: String| item(TARGET.0, TARGET.1, "passed", detail, "");
    let name = &request.repository;
    let found = match api.call("GET", &format!("repos/{name}"), None) {
        Ok(found) => found,
        Err(error) => return missing(error.message, CONNECTION),
    };
    // GitHub answers a renamed repository's old name with the repository it became.
    let actual = found
        .as_ref()
        .and_then(|repo| repo["full_name"].as_str())
        .unwrap_or_default()
        .to_owned();
    let same = actual.eq_ignore_ascii_case(name);
    match (request.mode, found) {
        (RepositoryMode::Create, Some(_)) if same || actual.is_empty() => missing(
            format!("{name} 已经存在"),
            "选择“复用已有仓库”，或填写其他仓库名称",
        ),
        (RepositoryMode::Create, found) => {
            let (owner, _) = name.split_once('/').unwrap_or_default();
            if !owner.eq_ignore_ascii_case(login) {
                match api.call("GET", &format!("orgs/{owner}"), None) {
                    Ok(Some(_)) => {}
                    Ok(None) => {
                        return missing(
                            format!("{owner} 不是账号 {login}，也不是它可访问的组织"),
                            "改用该账号自己的名称，或改用有建仓权限的组织",
                        );
                    }
                    Err(error) => return missing(error.message, CONNECTION),
                }
            }
            passed(if found.is_some() {
                format!("{name} 可以新建。旧名目前跳转到 {actual}，不占用这个名称")
            } else {
                format!("{name} 可以新建")
            })
        }
        (RepositoryMode::Reuse, None) => missing(
            format!("找不到 {name}，或账号 {login} 无权访问"),
            "检查仓库名称和账号的访问权限",
        ),
        (RepositoryMode::Reuse, Some(_)) if !same => missing(
            format!("{name} 已改名为 {actual}"),
            "在申请中填写仓库现在的名称",
        ),
        (RepositoryMode::Reuse, Some(repo)) => {
            if repo["archived"] == true {
                return missing(format!("{name} 已归档，不能写入"), "解除归档或换用其他仓库");
            }
            if repo["permissions"]["push"] == false {
                return missing(
                    format!("账号 {login} 对 {name} 没有写权限"),
                    "为该账号授予写权限",
                );
            }
            let branch = repo["default_branch"].as_str().unwrap_or_default();
            let head = (!branch.is_empty()).then(|| {
                api.call(
                    "GET",
                    &format!(
                        "repos/{name}/commits/{}",
                        crate::github_delivery::segment(branch)
                    ),
                    None,
                )
            });
            match head {
                Some(Ok(Some(commit))) if commit["sha"].is_string() => passed(format!(
                    "{name} 的 {branch} 位于 {}",
                    commit["sha"]
                        .as_str()
                        .unwrap_or_default()
                        .chars()
                        .take(12)
                        .collect::<String>()
                )),
                Some(Err(error)) if error.code != "github_unavailable" => {
                    missing(error.message, CONNECTION)
                }
                _ => missing(
                    format!("{name} 还没有可读的初始提交"),
                    "先在默认分支创建一个提交，再重新提交申请",
                ),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    /// Answers by endpoint; an endpoint that is not listed does not exist.
    struct Fake(BTreeMap<&'static str, Value>);
    impl RepositoryApi for Fake {
        fn call(&self, method: &str, endpoint: &str, _: Option<Value>) -> Result<Option<Value>> {
            assert_eq!(method, "GET", "a check never writes");
            match self.0.get(endpoint) {
                Some(value) if value["error"].is_string() => {
                    Err(err("github_auth_invalid", "GitHub Token 无效"))
                }
                found => Ok(found.cloned()),
            }
        }
    }
    fn fake(rows: &[(&'static str, Value)]) -> Fake {
        let mut all = BTreeMap::from([("user", json!({"login":"Ada"}))]);
        all.extend(rows.iter().cloned());
        Fake(all)
    }
    fn status(api: &Fake, request: Value) -> Vec<(String, String)> {
        check(api, Some(&request))
            .iter()
            .map(|row| {
                (
                    row["id"].as_str().unwrap().into(),
                    row["status"].as_str().unwrap().into(),
                )
            })
            .collect()
    }
    fn wants(mode: &str, repository: &str) -> Value {
        json!({"mode":mode,"repository":repository,"private":true})
    }
    fn target_row(api: &Fake, request: Value) -> Value {
        check(api, Some(&request))
            .into_iter()
            .find(|row| row["id"] == "repository.target")
            .unwrap()
    }

    #[test]
    fn a_new_repository_needs_a_free_name_and_the_embedded_template() {
        let api = fake(&[("orgs/acme", json!({"login":"acme"}))]);
        for name in ["ada/orders", "acme/orders"] {
            assert_eq!(
                status(&api, wants("create", name)),
                [
                    ("github.identity".into(), "passed".into()),
                    ("repository.target".into(), "passed".into()),
                    ("repository.template".into(), "passed".into())
                ]
            );
        }
        let foreign = target_row(&api, wants("create", "nobody/orders"));
        assert_eq!(foreign["status"], "missing");
        assert!(foreign["fix"].is_string());
        let taken = fake(&[("repos/ada/orders", json!({"full_name":"ada/orders"}))]);
        assert_eq!(
            target_row(&taken, wants("create", "ada/orders"))["status"],
            "missing"
        );
        // The old name of a renamed repository is free.
        let moved = fake(&[("repos/ada/orders", json!({"full_name":"ada/orders-old"}))]);
        let row = target_row(&moved, wants("create", "ada/orders"));
        assert_eq!(row["status"], "passed");
        assert!(row["detail"].as_str().unwrap().contains("ada/orders-old"));
    }

    #[test]
    fn a_reused_repository_must_be_the_named_one_writable_and_not_empty() {
        let repo =
            json!({"full_name":"ada/orders","default_branch":"trunk","permissions":{"push":true}});
        let head = (
            "repos/ada/orders/commits/trunk",
            json!({"sha":"a".repeat(40)}),
        );
        let ready = fake(&[("repos/ada/orders", repo.clone()), head.clone()]);
        assert_eq!(
            target_row(&ready, wants("reuse", "ada/orders"))["status"],
            "passed"
        );
        let mut renamed = repo.clone();
        renamed["full_name"] = json!("ada/sales");
        let mut read_only = repo.clone();
        read_only["permissions"]["push"] = json!(false);
        let mut archived = repo.clone();
        archived["archived"] = json!(true);
        for (repo, reason) in [
            (renamed, "ada/sales"),
            (read_only, "写权限"),
            (archived, "归档"),
        ] {
            let api = fake(&[("repos/ada/orders", repo), head.clone()]);
            let row = target_row(&api, wants("reuse", "ada/orders"));
            assert_eq!(row["status"], "missing");
            assert!(row["detail"].as_str().unwrap().contains(reason), "{row}");
        }
        let empty = fake(&[("repos/ada/orders", repo)]);
        for api in [empty, fake(&[])] {
            assert_eq!(
                target_row(&api, wants("reuse", "ada/orders"))["status"],
                "missing"
            );
        }
    }

    #[test]
    fn an_unusable_identity_leaves_the_repository_unchecked_and_an_open_choice_waits() {
        let api = Fake(BTreeMap::from([("user", json!({"error":"401"}))]));
        assert_eq!(
            status(&api, wants("create", "ada/orders")),
            [
                ("github.identity".into(), "missing".into()),
                ("repository.target".into(), "unchecked".into())
            ]
        );
        let open = check(&fake(&[]), None);
        assert_eq!(open[1]["status"], "deferred");
        assert!(open[1]["when"].is_string());
        assert_eq!(
            target_row(&fake(&[]), wants("create", "https://example.com/x"))["status"],
            "missing"
        );
    }
}
