//! Bind an additive package change to the public baseline seen by the
//! interviewer, architect, independent reviewer, signer and receiving project.
use super::*;
use std::collections::{BTreeMap, BTreeSet};

fn fields<'a>(value: &'a Value, key: &str) -> Result<BTreeSet<&'a str>> {
    let values = value[key]
        .as_array()
        .ok_or_else(|| err("invalid_params", format!("缺少变更清单 {key}")))?;
    let names = values
        .iter()
        .filter_map(Value::as_str)
        .filter(|s| !s.trim().is_empty())
        .collect::<BTreeSet<_>>();
    require(
        names.len() == values.len(),
        format!("变更清单重复或不完整 {key}"),
    )?;
    Ok(names)
}

/// The change lists against the baseline: the same rule for `spec.lint` on a
/// design or definition and for the H1 gate, so a producer sees the refusal first.
pub(super) fn check_merge(baseline: &Value, proposal: &Value) -> Result<()> {
    let change = &proposal["extension"];
    let plan = &proposal["blueprint"];
    let source = &baseline["source"];
    let business = text(change, "business")?;
    require(
        baseline["active"] == true && baseline["signature"] == "trusted" && source.is_object(),
        "请原工程负责人补齐可信发布来源，激活基线后重新复核",
    )?;
    require(
        baseline["id"] == change["domain"]
            && plan["domain"] == change["domain"]
            && ["engineering", "repository", "commit", "package_path"]
                .iter()
                .all(|k| source[k].is_string() && source[k] == change[k]),
        "目标包、工程项目或源码基线已变化，请重新合并、复核与签署",
    )?;
    let modify = change["intent"] == "modify";
    let service = proposal["verification"]["kind"] == "service";
    require(
        (!modify || service)
            && (!service
                || (matches!(change["intent"].as_str(), Some("extend" | "modify"))
                    && proposal["verification"]["business_id"] == business))
            // The manifest's business id: ^[a-z][a-z0-9._-]{0,127}$.
            && business.starts_with(|c: char| c.is_ascii_lowercase())
            && business.len() <= 128
            && business
                .bytes()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || b"._-".contains(&c))
            && modify
                == baseline["businesses"]
                    .as_array()
                    .is_some_and(|items| items.iter().any(|x| x["id"] == business)),
        "增设业务须使用新标识，修改业务须命中原标识",
    )?;
    require(
        fields(change, "conflicts")?.is_empty()
            && !fields(change, "regression")?.is_empty()
            && text(change, "sharing").is_ok(),
        "请解决共享冲突，列明共享范围和原业务回归条件",
    )?;
    let added = fields(change, "added")?;
    let changed = fields(change, "changed")?;
    let kept = fields(change, "retained")?;
    let old = &source["blueprint"];
    let previous = old["items"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|r| Some((r["id"].as_str()?, r)))
        .collect::<BTreeMap<_, _>>();
    let merged = plan["items"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|r| Some((r["id"].as_str()?, r)))
        .collect::<BTreeMap<_, _>>();
    let listed: Vec<&str> = added.iter().chain(&changed).chain(&kept).copied().collect();
    let uncovered: Vec<&str> = merged
        .keys()
        .filter(|id| !listed.contains(id))
        .copied()
        .collect();
    let unknown: Vec<&str> = listed
        .iter()
        .filter(|id| !merged.contains_key(*id))
        .copied()
        .collect();
    let twice: BTreeSet<&str> = listed
        .iter()
        .filter(|id| listed.iter().filter(|other| other == id).count() > 1)
        .copied()
        .collect();
    require(
        (if modify {
            !changed.is_empty()
        } else {
            !added.is_empty()
        }) && uncovered.is_empty()
            && unknown.is_empty()
            && twice.is_empty(),
        format!(
            "新增、修改和沿用清单须完整且互不重复：extension.added、changed、retained 只写蓝图条目编号，\
             合起来恰好覆盖 blueprint.items 的每个 id 各一次{}{}{}{}",
            if uncovered.is_empty() {
                String::new()
            } else {
                format!("；未列入：{}", uncovered.join("、"))
            },
            if unknown.is_empty() {
                String::new()
            } else {
                format!("；不是蓝图条目编号：{}", unknown.join("、"))
            },
            if twice.is_empty() {
                String::new()
            } else {
                format!(
                    "；重复列入：{}",
                    twice.into_iter().collect::<Vec<_>>().join("、")
                )
            },
            if (modify && changed.is_empty()) || (!modify && added.is_empty()) {
                if modify {
                    "；修改须至少列一项 changed"
                } else {
                    "；增设须至少列一项 added"
                }
            } else {
                ""
            },
        ),
    )?;
    if !old.is_null() {
        require(
            plan["revision"].as_u64() > old["revision"].as_u64()
                && previous.len() == kept.len() + changed.len(),
            "定义修订须递增并保留全部既有条目",
        )?;
        for (key, row) in previous {
            let Some(after) = merged.get(key) else {
                return Err(err("invalid_params", format!("未保留原条目 {key}")));
            };
            require(
                (kept.contains(key) && *after == row)
                    || (changed.contains(key)
                        && fields(row, "refs")?.is_subset(&fields(after, "refs")?)),
                format!("请保留原引用并明确说明修改 {key}"),
            )?;
        }
    }
    let flows = fields(change, "workflows")?;
    require(
        (service || !flows.is_empty())
            && flows.iter().all(|flow| {
                devdesk_domain::parse_source_reference(flow).is_ok()
                    && merged.iter().any(|(id, row)| {
                        id.starts_with("D08.")
                            && row["refs"]
                                .as_array()
                                .is_some_and(|a| a.iter().any(|r| r == flow))
                    })
            }),
        "新增业务入口必须关联已复核的精确流程修订",
    )
}

/// The signed cases of the services a request builds on. Not part of the package.
const SIGNED_CASES: &str = "signed_cases";

/// Hands the request the cases its regression has to repeat: a new run cannot read the
/// records of the run that signed them. Holdouts stay sealed.
pub(crate) fn with_signed_cases(engine: &Engine, mut baseline: Value) -> Result<Value> {
    let Some(id) = baseline["source"]["confirmation"].as_str() else {
        return Ok(baseline);
    };
    let read = |id: &str, kind: &str| -> Result<Option<Value>> {
        let row = one(engine.store.as_ref(), "governance", id)?;
        if row.value.is_none() {
            return Ok(None);
        }
        let row = restored(engine, &row)?;
        Ok((row.r#type == kind && row.immutable).then_some(row.data))
    };
    // Signed on another Host, or in another project: there is nothing to read here.
    let Some(signature) = read(id, "workflow_confirmation")? else {
        return Ok(baseline);
    };
    let Some(output) = signature["outputs"]["result"].as_str() else {
        return Ok(baseline);
    };
    let Some(signed) = read(output, "workflow_output")? else {
        return Ok(baseline);
    };
    let cases = public_cases(&signed["value"]["verification"]);
    if !cases.is_empty() {
        baseline[SIGNED_CASES] = json!([{
            "business_id": signed["value"]["verification"]["business_id"],
            "definition": output, "cases": cases}]);
    }
    Ok(baseline)
}

fn public_cases(verification: &Value) -> Vec<Value> {
    verification["cases"]
        .as_array()
        .into_iter()
        .flatten()
        .enumerate()
        .filter(|(_, case)| {
            matches!(
                case["kind"].as_str(),
                Some("positive" | "negative" | "regression")
            )
        })
        .map(|(at, case)| {
            let mut case = case.clone();
            case["path"] = json!(format!("/verification/cases/{at}"));
            case
        })
        .collect()
}

pub(super) fn preconfirm(
    workspace: &Workspace,
    engine: &Engine,
    step: &devdesk_domain::StepExecution,
    decision: &Value,
) -> Result<()> {
    let brief = step
        .inputs
        .get("brief")
        .ok_or_else(|| err("invalid_params", "找不到原包申请"))?;
    let baseline = &brief["baseline"];
    let change = &decision["extension"];
    require(
        step.inputs
            .get("draft")
            .is_some_and(|d| d["extension"] == *change)
            && brief["business"] == change["business"],
        "变更与原申请或独立复核的草案不一致",
    )?;
    let current = workspace
        .domain_packages()?
        .extension_targets("", Some(text(baseline, "digest")?))?;
    let original = if let Some(reference) = baseline.get("inventory") {
        let reference: MaterialRef = serde_json::from_value(reference.clone()).map_err(storage)?;
        require(
            reference.purpose == "package-baseline"
                && engine.store.project_id().as_ref() == Some(&reference.project_id)
                && reference.size <= 8 * 1024 * 1024,
            "原包目录材料缺少授权",
        )?;
        let bytes = engine.read_material(&reference)?;
        reference.verify(&bytes)?;
        let snapshot: Value = serde_json::from_slice(&bytes).map_err(storage)?;
        require(
            ["id", "version", "digest", "active", "signature"]
                .iter()
                .all(|k| snapshot[k] == baseline[k]),
            "原包材料与基线不匹配",
        )?;
        snapshot
    } else {
        baseline.clone()
    };
    // A historical interview snapshot predates the optional L2 catalogue.
    let mut comparable = current.clone();
    if original.get("services").is_none() && decision["verification"]["kind"] != "service" {
        comparable.as_object_mut().unwrap().remove("services");
    }
    let mut original = original;
    if let Some(fields) = original.as_object_mut() {
        fields.remove(SIGNED_CASES);
    }
    require(
        original == comparable,
        "目标包基线已更改，请保留申请，重新核对目录及独立复核",
    )?;
    check_merge(&current, decision)
}

pub(in crate::domains) fn recheck(workspace: &Workspace, ticket: &Value) -> Result<()> {
    let change = &ticket["source_basis"]["extension"];
    if change.is_null() {
        return Ok(());
    }
    let current = workspace
        .domain_packages()?
        .extension_targets("", Some(text(change, "digest")?))?;
    let target = text(&ticket["request"], "destination")?;
    let connection =
        crate::domains::handoff::delivery_connection(&*workspace.project_engine(Some(target))?)?;
    // The connection may have moved while the package record has not.
    let held = json!({"engineering":target,"repository":connection["repository"]});
    let changed = drift(&current, change, &held);
    require(
        changed.is_empty(),
        format!(
            "签署后有变化，不能按原签署委托：{}。请返回接入团队重新比对并签署",
            changed.join("；")
        ),
    )
}

const BASIS: [(&str, &str); 4] = [
    ("engineering", "接收项目"),
    ("repository", "源码位置"),
    ("commit", "源码提交"),
    ("package_path", "包目录"),
];

/// What no longer is as it was signed, each with both values.
fn drift(current: &Value, change: &Value, held: &Value) -> Vec<String> {
    let mut out = vec![];
    if current["active"] != true || current["id"] != change["domain"] {
        out.push("签署时的领域包已不是运行中的版本".to_owned());
    }
    for (key, name) in BASIS {
        let signed = &change[key];
        for (place, now) in [
            ("领域包登记的", Some(&current["source"][key])),
            ("接收方现在的", held.get(key)),
        ] {
            if let Some(now) = now.filter(|now| *now != signed) {
                out.push(format!("{name}签署时为 {signed}，{place}为 {now}"));
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_request_gets_the_public_signed_cases_and_no_holdout() {
        let cases = public_cases(&json!({"cases":[
            {"kind":"positive","expected":{"sequence":1}},
            {"kind":"holdout","expected":{"sequence":9}},
            {"kind":"regression","expected":{"sequence":2}},
            {"expected":{"sequence":8}}]}));
        assert_eq!(
            json!(cases),
            json!([
                {"kind":"positive","expected":{"sequence":1},"path":"/verification/cases/0"},
                {"kind":"regression","expected":{"sequence":2},"path":"/verification/cases/2"}])
        );
        assert!(public_cases(&Value::Null).is_empty());
    }

    #[test]
    fn a_refused_delegation_names_what_changed() {
        let basis = json!({"repository":"a/b","engineering":"p","package_path":".","commit":"c1"});
        let mut change = basis.clone();
        change["domain"] = json!("production");
        let mut current = json!({"active":true,"id":"production","source":basis});
        let mut held = json!({"engineering":"p"});
        assert!(drift(&current, &change, &held).is_empty());
        // Another version runs by now, for instance the one this change released.
        current["active"] = json!(false);
        assert_eq!(
            drift(&current, &change, &held),
            ["签署时的领域包已不是运行中的版本"]
        );
        current["active"] = json!(true);
        current["source"]["commit"] = json!("c2");
        held["engineering"] = json!("q");
        let named = drift(&current, &change, &held);
        assert_eq!(named.len(), 2, "{named:?}");
        assert!(named[0].contains("接收项目") && named[0].contains("接收方现在的为 \"q\""));
        assert!(named[1].contains("源码提交") && named[1].contains("c2"));
    }
    #[test]
    fn extension_keeps_old_definitions_and_refuses_drift_and_implicit_removal() {
        let old = json!({"id":"D08.old","refs":["production.old:1"]});
        let base = json!({"active":true,"signature":"trusted","id":"production","version":"1.2.3","digest":"abc","businesses":[{"id":"old"}],"source":{"repository":"a/b","engineering":"p","package_path":".","commit":"c","blueprint":{"revision":1,"items":[old]}}});
        let candidate = json!({"blueprint":{"domain":"production","revision":2,"items":[old,{"id":"D08.more","refs":["production.more:1"]}]},"extension":{"domain":"production","version":"1.2.3","digest":"abc","business":"next","repository":"a/b","engineering":"p","package_path":".","commit":"c","regression":["旧记录"],"sharing":"不共享材料","conflicts":[],"workflows":["production.more:1"],"added":["D08.more"],"changed":[],"retained":["D08.old"]}});
        check_merge(&base, &candidate).unwrap();
        // Business ids follow the manifest pattern, dots included.
        let mut dotted = candidate.clone();
        dotted["extension"]["business"] = json!("production.next_daily");
        check_merge(&base, &dotted).unwrap();
        // The refusal names the items the lists leave out, so a producer can fix them.
        let mut partial = candidate.clone();
        partial["extension"]["retained"] = json!(["沿用其余条目"]);
        let message = check_merge(&base, &partial).unwrap_err().message;
        assert!(
            message.contains("未列入：D08.old")
                && message.contains("不是蓝图条目编号：沿用其余条目"),
            "{message}"
        );
        for (pointer, bad) in [
            ("/extension/business", json!("old")),
            ("/extension/commit", json!("other")),
            ("/extension/retained", json!([])),
            ("/extension/conflicts", json!(["change"])),
            ("/extension/regression", json!([])),
            ("/blueprint/items/0/refs", json!([])),
            ("/extension/workflows", json!(["missing:1"])),
        ] {
            let mut changed = candidate.clone();
            *changed.pointer_mut(pointer).unwrap() = bad;
            assert!(check_merge(&base, &changed).is_err(), "{pointer}");
        }
    }
}
