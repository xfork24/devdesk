//! Check the reviewed plan against the exact tested tree. Reading a tree
//! here never runs a command from the author's prose.
use super::*;
use devdesk_core::extension_runtime::WorkflowResources;
use std::collections::{BTreeMap, BTreeSet};

fn strings<'a>(obj: &'a Value, key: &str) -> Result<Vec<&'a str>> {
    obj[key]
        .as_array()
        .ok_or_else(|| err("invalid_params", format!("计划须提供 {key}")))?
        .iter()
        .map(|s| {
            s.as_str()
                .filter(|s| !s.is_empty())
                .ok_or_else(|| err("invalid_params", "计划文件或依赖无效"))
        })
        .collect()
}
fn checked(path: &str) -> Result<&str> {
    require(
        !path.contains(['\\', ':', '*'])
            && !path.chars().any(char::is_control)
            && path
                .split('/')
                .all(|p| !matches!(p, "" | "." | "..") && !p.eq_ignore_ascii_case(".git")),
        "计划文件必须是仓库内的确切相对路径",
    )?;
    Ok(path)
}
/// `regression` is the recipe that ran on the baseline, `None` when the project configured none.
fn validate(tree: &BTreeSet<String>, plan: &Value, regression: Option<&Value>) -> Result<()> {
    let items = plan["tasks"]
        .as_array()
        .filter(|a| !a.is_empty())
        .ok_or_else(|| err("invalid_params", "缺少任务计划"))?;
    let mut dependencies = BTreeMap::new();
    let mut creates = BTreeMap::new();
    let mut nodes = vec![];
    for task in items {
        let key = task["key"]
            .as_str()
            .ok_or_else(|| err("invalid_params", "缺少任务键"))?;
        let deps = strings(task, "dependencies")?;
        require(dependencies.insert(key, deps).is_none(), "任务键重复")?;
        for file in strings(task, "creates_files")? {
            let file = checked(file)?;
            let prefix = format!("{file}/");
            let occupied = tree.contains(file)
                || tree
                    .range(prefix.clone()..)
                    .next()
                    .is_some_and(|path| path.starts_with(&prefix))
                || file
                    .match_indices('/')
                    .any(|(index, _)| tree.contains(&file[..index]));
            require(
                !occupied && creates.insert(file, key).is_none(),
                format!("{key} 声明新增的 {file} 在基线中已存在或被多个任务认领"),
            )?;
        }
        nodes.push((key, task));
    }
    for (key, task) in nodes {
        let mut allowed = BTreeSet::new();
        let mut pending = dependencies[key].clone();
        while let Some(dep) = pending.pop() {
            require(dep != key, "任务不能循环依赖")?;
            if allowed.insert(dep) {
                pending.extend(
                    dependencies
                        .get(dep)
                        .ok_or_else(|| err("invalid_params", "前驱任务不存在"))?,
                );
            }
        }
        for file in strings(task, "requires_files")? {
            require(
                tree.contains(checked(file)?)
                    || creates
                        .get(file)
                        .is_some_and(|owner| *owner == key || allowed.contains(owner)),
                format!("{key} 所需 {file} 未在基线、本任务或已声明前驱中提供，请修订任务计划"),
            )?;
        }
    }
    let Some(regression) = regression else {
        return Ok(());
    };
    let files = regression["files"].as_array().ok_or_else(|| {
        err(
            "invalid_params",
            "基线回归的测试配方没有列出测试文件，请核对项目的回归配置",
        )
    })?;
    for file in files.iter().filter_map(Value::as_str) {
        require(
            tree.contains(checked(file)?),
            format!("已执行的回归文件 {file} 不在当前基线"),
        )?;
    }
    Ok(())
}

pub(in crate::domains) fn preconfirm(
    w: &Workspace,
    engine: &Engine,
    resources: &WorkflowResources,
) -> Result<()> {
    let inputs = &resources.execution.inputs;
    let test = inputs
        .get("baseline_regression")
        .ok_or_else(|| err("invalid_params", "缺少开发起点回归凭据"))?;
    let workspace = inputs
        .get("workspace")
        .ok_or_else(|| err("invalid_params", "缺少原工作区"))?;
    let revision = workspace["revision"]
        .as_str()
        .ok_or_else(|| err("invalid_params", "缺少开发起点"))?;
    let project = engine
        .store
        .project_id()
        .ok_or_else(|| err("storage", "缺少研发项目"))?;
    let owner = &resources.instance.owner_id;
    require(
        workspace["owner_id"] == *owner && test["candidate"] == revision,
        "计划、工作区与回归基线不同",
    )?;
    if let Some(parent) = ledger::get(engine, &format!("parent:{owner}"))? {
        let id = parent.value["id"]
            .as_str()
            .ok_or_else(|| err("storage", "缺少父委托"))?;
        let ticket = ledger::item(engine, &format!("in:{id}"))?.value;
        let basis = &ticket["source_basis"]["contract"]["baseline_commit"];
        let expected_baseline = ticket
            .get("service_baseline")
            .filter(|v| !v.is_null())
            .or_else(|| (!basis.is_null()).then_some(basis));
        require(
            ticket["request"]["entry"] == SERVICE_ENTRY
                && ticket["target_owner"] == *owner
                && ticket["request"]["destination"] == project
                && expected_baseline.is_none_or(|expected| expected == revision),
            "本轮开发起点与受托交付提交不符，请核对修复基线",
        )?;
    }
    let provider = provider(&json!(SERVICE_ENTRY))?;
    provider.verify_baseline(test, revision)?;
    let root = std::path::PathBuf::from(w.global.root());
    let tree = provider.candidate_files(&root, &project, revision)?;
    validate(
        &tree,
        inputs
            .get("plan")
            .ok_or_else(|| err("invalid_params", "缺少计划"))?,
        // `verify_baseline` has accepted the receipt, so a skipped one is the platform's own.
        (test["skipped"] != true).then(|| &test["recipe"]),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn planned_files_require_actual_or_reachable_prior_production() {
        let tree = BTreeSet::from(["tested".into(), "dir/entry".into()]);
        let regression = json!({"files":["tested"]});
        let mut plan = json!({"tasks":[
            {"key":"first","dependencies":[],"creates_files":["source"],"requires_files":["tested","source"]},
            {"key":"later","dependencies":["first"],"creates_files":["report"],"requires_files":["source"]}]});
        validate(&tree, &plan, Some(&regression)).unwrap();
        for file in ["report", "absent", "../outside", "a/../tested"] {
            plan["tasks"][0]["requires_files"] = json!([file]);
            assert!(validate(&tree, &plan, Some(&regression)).is_err());
        }
        plan["tasks"][0]["requires_files"] = json!(["tested", "source"]);
        validate(&tree, &plan, None).unwrap();
        let named = validate(&tree, &plan, Some(&Value::Null)).unwrap_err();
        assert!(named.message.contains("基线回归"), "{}", named.message);
        plan["tasks"][0]["requires_files"] = json!([]);
        plan["tasks"][1]["dependencies"] = json!([]);
        assert!(validate(&tree, &plan, Some(&regression)).is_err());
        for occupied in ["tested", "tested/child", "dir", "dir/entry"] {
            plan["tasks"][0]["creates_files"] = json!([occupied]);
            assert!(validate(&tree, &plan, Some(&regression)).is_err());
        }
    }
}
