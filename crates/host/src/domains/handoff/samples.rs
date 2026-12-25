//! The public samples and the first order's files of a signed contract, inside the implementing project.
//! The contract's cases carry their files for the trial, but an implementer who
//! cannot open them can only guess whatever has to be read off the original.
use super::*;
use crate::domains::release::case_files;
use base64::{Engine as _, engine::general_purpose::STANDARD};
use devdesk_domain::MaterialRef;

pub(super) const USE: &str = "materials 是公开验收用例和首单的原件，已放入本项目，优先用当前步骤 available_materials 提供的 ref 调用 material.process，没有短引用时使用原件的确切引用。区域位置、版式、格式等要对着原件才能确定的值，写进代码前先实测：inspect 返回识别到的文字和像素位置，image_info 返回图片宽高，recognize 按候选区域试读，结果应与用例的预期一致。不要凭文字描述估计。留验材料不在其中，也不能索取。";

/// The files of the public cases and of the first order, sealed once per project and content. Sealing
/// the same file again returns the same reference. A hold-out never gets here.
pub(super) fn placed(engine: &Engine, ticket: &Value) -> Result<Vec<MaterialRef>> {
    let tests = &ticket["source_basis"]["acceptance_criteria"]["verification"];
    let (Some(cases), Some(project)) = (tests["cases"].as_array(), engine.store.project_id())
    else {
        return Ok(Vec::new());
    };
    let mut placed: Vec<MaterialRef> = Vec::new();
    for file in cases
        .iter()
        .filter(|case| case["kind"] != "holdout")
        .flat_map(|case| case["files"].as_array().into_iter().flatten())
        .chain(case_files::first_files(tests))
    {
        let (Some(name), Some(content)) = (file["name"].as_str(), file["content_base64"].as_str())
        else {
            continue;
        };
        let bytes = STANDARD
            .decode(content)
            .map_err(|_| err("storage", "已签用例的文件内容损坏"))?;
        let digest = MaterialRef::digest(&bytes);
        require(
            file["sha256"].is_null() || file["sha256"] == digest,
            "已签用例的文件与其摘要不符",
        )?;
        if placed.iter().any(|m| m.sha256 == digest && m.name == name) {
            continue;
        }
        placed.push(engine.seal_scoped_material(
            &project,
            name,
            "reference",
            "workflow.delegation",
            &bytes,
        )?);
    }
    Ok(placed)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(name: &str, text: &str) -> Value {
        json!({"name":name,"sha256":MaterialRef::digest(text.as_bytes()),"content_base64":STANDARD.encode(text)})
    }

    #[test]
    fn a_delegated_step_can_open_the_public_samples_and_never_a_holdout() {
        let root = tempfile::tempdir().unwrap();
        let workspace = crate::workspace::Workspace::open_with_adapters(
            root.path(),
            crate::test_runtime::adapters(),
        )
        .unwrap();
        let project = workspace
            .dispatch(
                "project.create",
                json!({"command_id":devdesk_core::id(),"payload":{"title":"samples"}}),
            )
            .unwrap()["id"]
            .as_str()
            .unwrap()
            .to_owned();
        let engine = workspace.project_engine(Some(&project)).unwrap();
        let public = file("a.csv", "x,y\n1,2\n");
        let ticket = |cases: Value| json!({"source_basis":{"acceptance_criteria":{"verification":{"cases":cases}}}});
        let shared = ticket(json!([
            {"kind":"positive","files":[public]},
            {"kind":"negative","files":[public]},
            {"kind":"regression"},
            {"kind":"holdout","files":[file("secret.csv", "k,v\n3,4\n")]}]));
        let first = placed(&engine, &shared).unwrap();
        assert_eq!(first.len(), 1);
        assert_eq!(first[0].name, "a.csv");
        assert_eq!(
            engine.read_material(&first[0]).unwrap(),
            b"x,y\n1,2\n".to_vec()
        );
        // Every step start asks again and gets the same reference.
        assert_eq!(placed(&engine, &shared).unwrap(), first);
        assert!(placed(&engine, &ticket(Value::Null)).unwrap().is_empty());
        // A file only the first order brings is placed like a sample; one that a
        // public case already brought is not placed twice, a hold-out's never.
        let secret = file("secret.csv", "k,v\n3,4\n");
        let mut ordered = ticket(json!([
            {"kind":"positive","files":[public]},
            {"kind":"holdout","files":[secret]}]));
        ordered["source_basis"]["acceptance_criteria"]["verification"]["first"] =
            json!({"files":[public, file("order.csv", "x,y\n5,6\n"), secret]});
        let names: Vec<_> = placed(&engine, &ordered)
            .unwrap()
            .into_iter()
            .map(|m| m.name)
            .collect();
        assert_eq!(names, ["a.csv", "order.csv"]);
        let mut damaged = file("a.csv", "x\n");
        damaged["sha256"] = json!("0".repeat(64));
        assert!(
            placed(
                &engine,
                &ticket(json!([{"kind":"positive","files":[damaged]}]))
            )
            .is_err()
        );
    }
}
