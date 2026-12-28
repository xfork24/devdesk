//! Preserve the public trial's RPC records before its temporary Host disappears.
//! The isolated project is not an authority that the receiving role may access.
use super::*;

const CASES: [&str; 3] = ["wrong_day", "corrected", "resubmitted"];

// Date mismatch is a negative test only for a report contract that actually
// requires dated source records. Other kinds of trial need their own cases.
pub(super) fn supported(plan: &Value) -> bool {
    plan["version"] == 1
        && plan["sources"]
            .as_array()
            .is_some_and(|s| s.len() == 2 && s.iter().all(|source| text(source, "date").is_ok()))
}

fn check(result: &Value) -> Result<()> {
    let trial = &result["trial"];
    let rows = &result["batch_evidence"];
    let day = text(&trial["audit"], "day")?;
    let mut roots = std::collections::HashSet::new();
    let mut owners = std::collections::HashSet::new();
    for case in CASES {
        let row = &rows[case];
        let root = text(row, "execution_id")?;
        let wrong = case == "wrong_day";
        require(
            row["source"] == "isolated_host_rpc"
                && row["case"] == case
                && row["plan_digest"] == result["plan_digest"]
                && [
                    "archive_sha256",
                    "project_id",
                    "input_digests",
                    "workflow_ref",
                    "standard_ref",
                ]
                .iter()
                .all(|k| row[*k] == trial[*k])
                && roots.insert(root.to_owned())
                && owners.insert(text(row, "owner_id")?)
                && (text(row, "day")? != day) == wrong
                && row["revision"] == if case == "resubmitted" { 2 } else { 1 },
            "试装批次来源、实际执行或修订不符",
        )?;
        require(
            row["starts"].as_array().is_some_and(|starts| {
                starts.len() == 2
                    && starts.iter().all(|start| {
                        start["execution_id"] == root
                            && start["owner_id"] == row["owner_id"]
                            && start["project_id"] == trial["project_id"]
                    })
            }) && row["history"].as_array().is_some_and(|history| {
                !history.is_empty() && history.iter().all(|r| r["instance_id"] == root)
            }),
            "重放回执与工单历史未指向同一执行",
        )?;
        let books = row["workbooks"]
            .as_array()
            .ok_or_else(|| err("invalid_response", "缺少批次成品记录"))?;
        let steps = row["steps"]
            .as_array()
            .filter(|s| !s.is_empty())
            .ok_or_else(|| err("invalid_response", "缺少批次执行记录"))?;
        if wrong {
            require(
                books.is_empty()
                    && row["status"] != "completed"
                    && steps
                        .iter()
                        .all(|s| s["outputs"].as_object().is_some_and(|m| m.is_empty()))
                    && steps.iter().any(|s| {
                        s["reason"]
                            .as_str()
                            .is_some_and(|r| r.contains("业务日期与报表日不一致"))
                    }),
                "错日批次缺少拒收依据或出现交付",
            )?;
        } else {
            require(
                row["status"] == "completed"
                    && books.len() == 1
                    && books[0]["origin"]["root_id"] == root
                    && books[0]["origin"]["owner_id"] == row["owner_id"]
                    && books[0]["sha256"] == result["sha256"]
                    && steps.iter().any(|s| {
                        s["status"] == "completed"
                            && s["id"] == books[0]["origin"]["execution_id"]
                            && s["outputs"]["result"] == books[0]["origin"]["output_id"]
                    }),
                "有效批次未交付唯一、可追溯的成品",
            )?;
        }
    }
    let first = &rows["corrected"];
    let next = &rows["resubmitted"];
    require(
        first["execution_id"] == trial["execution_id"]
            && first["workbooks"][0]["origin"] == trial["origin"]
            && first["workbooks"][0]["id"] != next["workbooks"][0]["id"],
        "批次证据与受验原件不符",
    )?;
    for (record, receipt) in [
        (first, &next["previous_download"]),
        (next, &next["current_download"]),
    ] {
        let book = &record["workbooks"][0];
        require(
            text(book, "id")? == receipt["workbook_id"]
                && text(book, "material_id")? == receipt["material_id"]
                && book["sha256"] == receipt["sha256"],
            "批次修订后未核对原版及后继成品",
        )?;
    }
    if let Some(web) = next.get("web") {
        check_web(web, trial, roots)?;
    }
    Ok(())
}

fn check_web(
    web: &Value,
    trial: &Value,
    mut roots: std::collections::HashSet<String>,
) -> Result<()> {
    let size = web["rows"]
        .as_u64()
        .filter(|n| (1..=2000).contains(n))
        .ok_or_else(|| err("invalid_response", "网页试装行数错误"))?;
    let events = web["results"]
        .as_array()
        .filter(|a| a.len() == 3)
        .ok_or_else(|| err("invalid_response", "网页试装缺少更正或错误批次"))?;
    require(
        web["source"] == "isolated_host_browser"
            && web["original_download"] == trial["artifact_sha256"]
            && web["retained_revisions"] == json!([1, 3, 4])
            && web["current_after_rejection"] == 4
            && events[0]["totals"] != events[1]["totals"]
            && events[0]["sha256"] != events[1]["sha256"],
        "网页原件、更正或失败后留存不符",
    )?;
    for (i, event) in events.iter().enumerate() {
        require(
            event["revision"] == 3 + i
                && roots.insert(text(event, "execution_id")?.to_owned())
                && event["inputs"].as_array().is_some_and(|files| {
                    files.len() == 2
                        && files
                            .iter()
                            .all(|file| file.as_str().is_some_and(is_digest))
                })
                && event["counts"] == json!([size + u64::from(i > 0), size]),
            "网页试装批次、行数或输入摘要不符",
        )?;
        if i < 2 {
            require(
                event["verified"] == true
                    && is_digest(text(event, "sha256")?)
                    && event["totals"].as_array().is_some_and(|a| a.len() == 2)
                    && event.get("rejected").is_none(),
                "网页成品未通过独立复算",
            )?;
        } else {
            require(
                event["rejected"] == "业务日期与报表日不一致" && event.get("sha256").is_none(),
                "缺少网页异常拒收证据",
            )?;
        }
    }
    let mut names = std::collections::HashSet::new();
    for row in web["rpc_rejections"]
        .as_array()
        .ok_or_else(|| err("invalid_response", "缺少异常试装"))?
    {
        require(
            roots.insert(text(row, "execution_id")?.to_owned())
                && names.insert(text(row, "case")?)
                && is_digest(text(row, "input")?)
                && row["outputs"] == 0
                && text(row, "reason").is_ok(),
            "异常试装有成品、重复或缺少回执",
        )?;
    }
    require(
        ["missing", "formula", "empty", "unpaired"]
            .iter()
            .all(|name| names.contains(name)),
        "缺少必测异常",
    )
}

pub(super) fn seal(
    engine: &Engine,
    project: &str,
    build: &str,
    h1: &str,
    result: &mut Value,
) -> Result<()> {
    check(result)?;
    let mut rows = result["batch_evidence"].take();
    let mut references = json!({});
    for case in CASES {
        let row = &mut rows[case];
        row["build_id"] = json!(build);
        row["requirements"] = json!(h1);
        let data = serde_json::to_vec(row).map_err(storage)?;
        // material.process inspect exposes up to 8192 characters of JSON.
        references[case] = json!(engine.seal_material(
            project,
            &format!("trial-{case}.json"),
            "trial-batch",
            &data
        )?);
    }
    result["batch_evidence"] = references;
    Ok(())
}
#[test]
fn only_dated_report_contracts_enable_the_date_probe() {
    assert!(supported(
        &json!({"version":1,"sources":[{"date":"Day"},{"date":"Date"}]})
    ));
    assert!(!supported(
        &json!({"version":1,"sources":[{"date":"Day"},{}]})
    ));
    assert!(!supported(
        &json!({"version":2,"sources":[{"date":"Day"},{"date":"Date"}]})
    ));
    assert!(!supported(&json!({})));
}

#[test]
#[ignore = "set DEVDESK_TEST_BATCH_RECEIPTS to report_trial.py --batch-output JSON"]
fn managed_report_batch_evidence() {
    use devdesk_core::id;
    let source = PathBuf::from(std::env::var_os("DEVDESK_TEST_BATCH_RECEIPTS").unwrap());
    let mut fixture: Value = serde_json::from_slice(&fs::read(&source).unwrap()).unwrap();
    let request = fixture["request"].take();
    let mut result = fixture["result"].take();
    assert!(supported(&request["plan"]));
    verify_audit(
        &result,
        &fixture["manifest"],
        &request["materials"],
        &request["day"],
    )
    .unwrap();
    check(&result).unwrap();
    let mut rejected = json!({});
    for pointer in [
        "/wrong_day/steps/0/reason",
        "/wrong_day/workbooks",
        "/corrected/archive_sha256",
        "/corrected/project_id",
        "/corrected/input_digests/0",
        "/corrected/starts/1/execution_id",
        "/corrected/history/0/instance_id",
        "/corrected/workbooks/0/origin/owner_id",
        "/resubmitted/revision",
        "/resubmitted/previous_download/workbook_id",
        "/resubmitted/current_download/sha256",
    ] {
        let mut invalid = result.clone();
        *invalid["batch_evidence"].pointer_mut(pointer).unwrap() = json!("tampered");
        rejected[pointer] = json!(check(&invalid).unwrap_err().message);
    }

    if result["batch_evidence"]["resubmitted"].get("web").is_some() {
        for pointer in [
            "/original_download",
            "/results/0/verified",
            "/results/1/counts",
            "/results/2/rejected",
            "/current_after_rejection",
            "/rpc_rejections/0/outputs",
        ] {
            let mut invalid = result.clone();
            *invalid["batch_evidence"]["resubmitted"]["web"]
                .pointer_mut(pointer)
                .unwrap() = json!("tampered");
            rejected[pointer] = json!(check(&invalid).unwrap_err().message);
        }
    }
    let root = tempfile::tempdir().unwrap();
    let workspace =
        Workspace::open_with_adapters(root.path(), crate::test_runtime::adapters()).unwrap();
    let project = workspace.create_project(
        crate::workspace::RequestOrigin::Fixture,
        Command {
            command_id:id(), target:None, expected_revision:None,
            payload:json!({"title":"fixture/batches","repository":"fixture/batches","mainline":"main"}),
        },
        |_| Ok(()),
    ).unwrap();
    let project = project["id"].as_str().unwrap();
    let engine = workspace.project_engine(Some(project)).unwrap();
    let originals = result["batch_evidence"].clone();
    let build = format!("build:{}:{}", id(), id());
    let requirements = id();
    seal(&engine, project, &build, &requirements, &mut result).unwrap();
    let refs = &result["batch_evidence"];
    let short = json!(CASES.map(|case| {
        let item = &refs[case];
        assert_eq!(item["project_id"], project);
        assert_eq!(item["purpose"], "trial-batch");
        json!({"material_id":item["material_id"], "sha256":item["sha256"]})
    }));
    let tool: Value = serde_json::from_slice(
        &fs::read(
            PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .join("../../kernel/core/tools/builtin-tool-material-process-v4.json"),
        )
        .unwrap(),
    )
    .unwrap();
    let port = crate::domains::ProjectReader {
        workspace: Arc::downgrade(&workspace),
        packages: workspace.domain_packages().unwrap().clone(),
        store: engine.store.clone(),
    };
    let inspect = |project: &str, materials: Value| {
        port.project_service(
            &engine,
            &PlatformToolRequest {
                owner_id: id(),
                instance_id: id(),
                execution_id: id(),
                project_id: project.into(),
                definition_ref: Some(format!(
                    "{}:{}",
                    tool["identity"].as_str().unwrap(),
                    tool["revision"]
                )),
                definition: serde_json::from_value(tool["data"].clone()).unwrap(),
                arguments: json!({"operation":"inspect","materials":materials}),
                caller: None,
                runtime: None,
                permissions: None,
            },
        )
    };
    let view = inspect(project, short.clone()).unwrap();
    for (index, case) in CASES.iter().enumerate() {
        let row = &view["materials"][index];
        assert_eq!(row["partial"], false);
        assert_eq!(row["sha256"], refs[*case]["sha256"]);
        let record: Value = serde_json::from_str(row["text"].as_str().unwrap()).unwrap();
        let mut expected = originals[*case].clone();
        expected["build_id"] = json!(build);
        expected["requirements"] = json!(requirements);
        assert_eq!(record, expected);
    }
    assert!(inspect(&id(), short.clone()).is_err());
    let mut wrong = short;
    wrong[0]["sha256"] = json!("0".repeat(64));
    assert!(inspect(project, wrong).is_err());
    let private = engine
        .seal_material(project, "private.json", "holdout:expected", b"{}")
        .unwrap();
    assert!(inspect(project, json!([private])).is_err());
    fs::write(
        source.with_extension("inspected.json"),
        serde_json::to_vec_pretty(&json!({
            "references":refs,"inspect":view,"rejected":rejected,
        }))
        .unwrap(),
    )
    .unwrap();
}
