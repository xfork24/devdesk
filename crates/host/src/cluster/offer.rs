//! What a production deployment offers to a package. Everything a package declares is compared
//! with it before the package is admitted, and one answer names all that is missing. What only
//! shows while a request runs, for example which effect a handler returns, is refused then, with
//! the same code.
use super::*;
use devdesk_adapters::domain_packages::required_extensions;
use devdesk_core::service_binding as transactions;
use kernel::capability::{declaration, inventory};

const REFUSED: &str = "package_unsupported";

struct Lack {
    service: String,
    code: String,
    name: String,
    why: &'static str,
}

/// Refuses a package that needs more than this deployment offers.
pub(super) fn complete(cfg: &Value, package: &[u8]) -> Outcome<()> {
    let lacks = missing(cfg, package)?;
    if lacks.is_empty() {
        return Ok(());
    }
    Err(format!(
        "{REFUSED}: 本部署不能运行 {}@{}，缺少：{}",
        cfg["service"].as_str().unwrap_or_default(),
        cfg["version"],
        listed(&lacks)
    ))
}

/// The same for the offline check, which also prints the list as data: a line of the log has
/// no room for a long one.
pub(super) fn report(cfg: &Value, package: &[u8]) -> Outcome<()> {
    let told = complete(cfg, package);
    if told.is_err() {
        let rows: Vec<_> = missing(cfg, package)?
            .chunk_by(alike)
            .map(|group| {
                let names: Vec<_> = group.iter().map(|lack| &lack.name).collect();
                json!({"service":group[0].service,"code":group[0].code,"names":names,"reason":group[0].why})
            })
            .collect();
        if !rows.is_empty() {
            println!("{}", json!({"checked":false,"missing":rows}));
        }
    }
    told
}

fn missing(cfg: &Value, package: &[u8]) -> Outcome<Vec<Lack>> {
    let manifest = ServiceBundle::manifest(package).map_err(|e| e.message)?;
    let services: Vec<_> = names(&manifest["services"]).cloned().collect();
    let asked = |s: &&Value| {
        s["id"] == cfg["service"] && s["version"] == cfg["version"] && s["internal"] != true
    };
    // Without the service there is nothing to compare: opening the package says so.
    Ok(services.iter().find(asked).map_or_else(Vec::new, |root| {
        lacking(cfg, &required_extensions(&manifest), &services, root)
    }))
}

fn alike(a: &Lack, b: &Lack) -> bool {
    a.service == b.service && a.code == b.code
}

/// The missing abilities, those of one kind and one service together.
fn listed(lacks: &[Lack]) -> String {
    lacks
        .chunk_by(alike)
        .map(|group| {
            let names: Vec<_> = group.iter().map(|lack| lack.name.as_str()).collect();
            let Lack {
                service, code, why, ..
            } = &group[0];
            format!("{service} {code} {}（{why}）", names.join("、"))
        })
        .collect::<Vec<_>>()
        .join("；")
}

fn lacking(cfg: &Value, extensions: &[String], services: &[Value], root: &Value) -> Vec<Lack> {
    let mut found: Vec<_> = extensions
        .iter()
        .map(|name| {
            lack(
                root,
                "missing_extension",
                name,
                "生产运行时不提供宿主扩展，依赖它的领域包由开发 Host 运行",
            )
        })
        .collect();
    if !root["handler"].is_string() {
        found.push(lack(
            root,
            "handler_unsupported",
            "handler",
            "服务没有处理器，不能在生产中受理",
        ));
    }
    let mut seen = std::collections::BTreeSet::new();
    let mut open = vec![(root, false)];
    while let Some((service, private)) = open.pop() {
        if !seen.insert(format!("{}@{}", service["id"], service["version"])) {
            continue;
        }
        own(cfg, service, private, &mut found);
        for dep in names(&service["dependencies"]) {
            let child = services.iter().find(|s| {
                s["id"] == dep["service"] && s["version"] == dep["version"] && s["internal"] == true
            });
            if let Some(why) = refused(cfg, service, dep, child.is_some(), private) {
                found.push(why);
            }
            if let Some(child) = child {
                open.push((child, true));
            }
        }
    }
    if found.is_empty()
        && !declaration(root).is_null()
        && let Err(error) = inventory(services, root)
    {
        let mut why = lack(root, &error.code, "execution_v1", "执行声明与契约不一致");
        why.name = error.message;
        found.push(why);
    }
    found
}

fn names(list: &Value) -> impl Iterator<Item = &Value> {
    list.as_array().into_iter().flatten()
}

fn lack(service: &Value, code: &str, name: &str, why: &'static str) -> Lack {
    Lack {
        service: service["id"].as_str().unwrap_or_default().into(),
        code: code.into(),
        name: name.into(),
        why,
    }
}

/// A dependency is a private service of the package that the deployment has granted, or a
/// service it is connected to.
fn refused(cfg: &Value, by: &Value, dep: &Value, inside: bool, private: bool) -> Option<Lack> {
    let name = dep["service"].as_str().unwrap_or_default();
    let (code, why) = if inside {
        if cfg["internal_services"][name]["version"] == dep["version"] {
            return None;
        }
        (
            "nested_denied",
            "部署的 internal_services 没有授权这个版本的内部服务",
        )
    } else {
        let known = declaration(by)["external_services"][name] == dep["version"]
            && cfg["dependencies"][name]["version"] == dep["version"];
        if known && !private {
            return None;
        }
        (
            "external_dependency_denied",
            "既不是本包的内部服务，也不是契约声明且部署已连接的外部服务",
        )
    };
    Some(lack(by, code, name, why))
}

/// What the contract of one service names.
fn own(cfg: &Value, s: &Value, private: bool, found: &mut Vec<Lack>) {
    let mut add = |code: &str, name: &str, why| found.push(lack(s, code, name, why));
    const INSIDE: &str = "内部服务只能交互、等待、计算和调用本包的其他内部服务";
    let declared = declaration(s);
    let allows = |effect: &str| {
        declared.is_null() || names(&declared["effects"]).any(|allowed| allowed == effect)
    };
    let mut undeclared = std::collections::BTreeSet::new();
    let mut unknown = std::collections::BTreeSet::new();
    let mut needs = |effect: &'static str| {
        if !allows(effect) {
            undeclared.insert(effect);
        }
    };
    for op in names(&s["materials"]).filter_map(Value::as_str) {
        needs("material");
        if private {
            add("nested_effect_denied", op, INSIDE);
        } else if !matches!(op, "sheet_write" | "recognize") {
            add(
                "unsupported_material",
                op,
                "生产运行时只提供 recognize 和 sheet_write",
            );
        }
    }
    for (name, op) in s["operations"].as_object().into_iter().flatten() {
        let target = op["target"].as_str().unwrap_or_default();
        let effect = op["effect"].as_str().unwrap_or_default();
        needs(if effect == "workflow" {
            "workflow"
        } else {
            "business"
        });
        let known = matches!(
            (target, effect),
            ("workflow.step.dispatch", "workflow")
                | ("domain.entity.put", "state_put")
                | ("query.domain.entity", "state_get")
        );
        if private {
            add("nested_effect_denied", name, INSIDE);
        } else if !known {
            unknown.insert(target);
        } else if effect == "workflow" {
            let role = op["fixed"]["role"].as_str().unwrap_or_default();
            if !cfg["agents"][role].is_object() {
                add("invalid_principal", role, "部署的 agents 没有绑定这个岗位");
            }
        }
    }
    // Many operations of a workbench share one target.
    for target in unknown {
        add(
            "unsupported_operation",
            target,
            "生产运行时只提供 state_get、state_put 和 workflow.step.dispatch",
        );
    }
    let roles: Vec<_> = names(&s["interactions"])
        .map(|gate| gate["role"].as_str().unwrap_or_default())
        .collect();
    let relay = &cfg["internal_services"][s["id"].as_str().unwrap_or_default()]["relay"];
    // A private service may allow itself more roles than it asks. One it can reach is enough.
    let heard = names(relay).any(|role| roles.iter().any(|asked| role == asked));
    for role in roles {
        needs("interaction");
        if private && !heard {
            add(
                "relay_denied",
                role,
                "部署的 internal_services 没有允许把这个角色的问题转交出去",
            );
        } else if !private
            && !matches!(role, "requester" | "reviewer")
            && (role != "approver" || declared.is_null())
        {
            add(
                "unsupported_gate",
                role,
                "生产运行时支持 requester 和 reviewer，声明 execution_v1 后还支持 approver",
            );
        }
    }
    for name in s["transactions"]
        .as_object()
        .into_iter()
        .flatten()
        .map(|t| t.0)
    {
        needs("transaction");
        if private {
            add("nested_effect_denied", name, INSIDE);
        } else if transactions::authorize(s, &cfg["transaction_targets"], name).is_err() {
            add(
                "transaction_target_incompatible",
                name,
                "部署的 transaction_targets 没有满足契约要求的目标",
            );
        }
    }
    if names(&s["dependencies"]).next().is_some() {
        needs("call");
    }
    for effect in names(&declared["effects"]).filter_map(Value::as_str) {
        if effect == "answer" {
            add(
                "unsupported_cluster_effect",
                effect,
                "生产运行时不支持代答内部服务的问题",
            );
        }
    }
    for effect in undeclared {
        add(
            "capability_denied",
            effect,
            "契约用到这个效果，execution_v1.effects 没有声明它",
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn said(cfg: &Value, extensions: &[&str], services: &[Value]) -> Vec<String> {
        let extensions: Vec<_> = extensions.iter().map(|e| e.to_string()).collect();
        lacking(cfg, &extensions, services, &services[0])
            .into_iter()
            .map(|l| format!("{} {} {}", l.service, l.code, l.name))
            .collect()
    }

    #[test]
    fn everything_a_package_lacks_is_in_one_answer() {
        let root = json!({"id":"p.open","version":1,"handler":"h","materials":["sheet_write","pdf_merge"],
            "operations":{"save":{"target":"domain.entity.put","effect":"state_put"},
                "start":{"target":"domain.workflow.start","effect":"start"},
                "again":{"target":"domain.workflow.start","effect":"start"}},
            "interactions":[{"role":"reviewer"},{"role":"approver"},{"role":"release_approver"}],
            "dependencies":[{"service":"p.inner","version":1},{"service":"q.other","version":2}]});
        let inner = json!({"id":"p.inner","version":1,"internal":true,"handler":"i","materials":["recognize"],
            "interactions":[{"role":"requester"}],"dependencies":[{"service":"p.open","version":1}]});
        let cfg = json!({"internal_services":{"p.inner":{"version":2}}});
        let found = said(
            &cfg,
            &["engineering.git/1", "engineering.tests/1"],
            &[root, inner],
        );
        assert_eq!(
            found,
            [
                "p.open missing_extension engineering.git/1",
                "p.open missing_extension engineering.tests/1",
                "p.open unsupported_material pdf_merge",
                "p.open unsupported_operation domain.workflow.start",
                "p.open unsupported_gate approver",
                "p.open unsupported_gate release_approver",
                "p.open nested_denied p.inner",
                "p.open external_dependency_denied q.other",
                "p.inner nested_effect_denied recognize",
                "p.inner relay_denied requester",
                "p.inner external_dependency_denied p.open",
            ]
        );
    }

    #[test]
    fn abilities_of_one_kind_are_named_together() {
        let root = json!({"id":"p.open","version":1});
        let lacks = lacking(&json!({}), &["a/1".into(), "b/1".into()], &[], &root);
        let said = listed(&lacks);
        assert!(
            said.starts_with("p.open missing_extension a/1、b/1（"),
            "{said}"
        );
        assert!(
            said.contains("；p.open handler_unsupported handler（"),
            "{said}"
        );
    }

    #[test]
    fn a_package_that_finds_what_it_needs_is_not_held_up() {
        let root = json!({"id":"p.open","version":1,"handler":"h","materials":["recognize"],
            "dependencies":[{"service":"p.inner","version":1}]});
        let inner = json!({"id":"p.inner","version":1,"internal":true,"handler":"i",
            "interactions":[{"role":"reviewer"},{"role":"approver"}]});
        let cfg = json!({"internal_services":{"p.inner":{"version":1,"relay":["reviewer"]}}});
        assert!(said(&cfg, &[], &[root, inner]).is_empty());
    }

    #[test]
    fn a_declared_effect_that_the_allowlist_forgets_is_named() {
        let root = json!({"id":"p.open","version":1,"handler":"h","materials":["recognize"],
            "dependencies":[{"service":"p.inner","version":1}],
            "resources":{"execution_v1":{"version":1,"effects":["complete","answer"]}}});
        let inner = json!({"id":"p.inner","version":1,"internal":true,"handler":"i",
            "resources":{"execution_v1":{"version":1,"effects":["complete"]}}});
        let cfg = json!({"internal_services":{"p.inner":{"version":1}}});
        assert_eq!(
            said(&cfg, &[], &[root, inner]),
            [
                "p.open unsupported_cluster_effect answer",
                "p.open capability_denied call",
                "p.open capability_denied material",
            ]
        );
    }
}
