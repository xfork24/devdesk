//! Resolve evidence from sealed, project-scoped processor receipts. The SDK
//! never accepts OCR text, a rendered page or a calibration table from an RPC.
use super::*;

pub(super) fn needed(input: &Value) -> bool {
    matches!(input["operation"].as_str(), Some("layout" | "extract"))
        || input.get("calibration").is_some()
        || (matches!(input["operation"].as_str(), Some("preview" | "render"))
            && input["plan"]["version"] == 2)
}

pub(super) fn installed(root: &std::path::Path) -> bool {
    FILES
        .iter()
        .all(|name| root.join("lib/materials").join(name).is_file())
}

pub(super) const FILES: &[&str] = &[
    "run_v4.py",
    "layout.py",
    "extract.py",
    "calibration.py",
    "report_v2.py",
    "plan-v2.schema.json",
];

pub(super) fn render_pins(plan: &Value, pins: &[MaterialRef]) -> bool {
    let Some(sources) = plan["sources"].as_array() else {
        return false;
    };
    let mut names = std::collections::BTreeSet::new();
    let template = plan["output"].get("template_sha256");
    plan["version"] == 2
        && !sources.is_empty()
        && pins.len() <= 8
        && pins.len() == sources.len() + usize::from(template.is_some())
        && sources.iter().all(|s| {
            s["name"].as_str().is_some_and(|name| {
                names.insert(name) && pins.iter().filter(|p| p.name == name).count() == 1
            })
        })
        && template.is_none_or(|sha| {
            pins.iter()
                .filter(|p| !names.contains(p.name.as_str()) && p.sha256 == *sha)
                .count()
                == 1
        })
}

fn receipt(engine: &Engine, source: &MaterialRef, id: &Value, operation: &str) -> Result<Value> {
    let project = &source.project_id;
    let id = id
        .as_str()
        .filter(|id| !id.is_empty() && id.len() <= 256)
        .ok_or_else(|| err("invalid_params", "材料回执编号无效"))?;
    let key = configuration_hash(&(project, id));
    let mut record = engine
        .store
        .extension_state_get("devdesk.material.process.v1", &key)?
        .ok_or_else(|| err("invalid_params", "当前项目找不到指定材料回执"))?
        .value;
    let result = record["result"].take();
    require(
        record["operation"] == operation
            && record["result_digest"] == configuration_hash(&result)
            && record["sources"]
                .as_array()
                .is_some_and(|s| s.contains(&json!(source))),
        "材料回执损坏、版本过旧或不属于当前原件",
    )?;
    // A layout can outlive its originating OCR grant. Check that link too,
    // even when a later field pass uses another profile or local recognition.
    if operation == "layout"
        && let Some(whole) = result.get("ocr_command")
    {
        receipt(engine, source, whole, "recognize")?;
    }
    if operation == "pdf_render" {
        require(record["whole_page"] == true, "不能用局部裁剪代替整页扫描")?;
    }
    if operation == "recognize" {
        if let Some(selector) = record.get("ocr") {
            ocr_policy::validate_revision(project, selector)?;
        }
        let mut pages = result["materials"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|p| {
                p["material_id"] == source.material_id
                    && p["sha256"] == source.sha256
                    && p["revision"] == source.revision
            });
        let page = pages
            .next()
            .ok_or_else(|| err("invalid_params", "识别回执不含此原件"))?;
        require(pages.next().is_none(), "识别回执中有重复原件")?;
        return Ok(page.clone());
    }
    Ok(result)
}

pub(super) fn evidence(engine: &Engine, source: &MaterialRef, doc: &Value) -> Result<Value> {
    let mut resolved = json!({});
    for (field, kind, op) in [
        ("layout_command", "layout", "layout"),
        ("ocr_command", "ocr", "recognize"),
    ] {
        if let Some(id) = doc.get(field) {
            resolved[kind] = receipt(engine, source, id, op)?;
        }
    }
    if let Some(pages) = doc.get("scans") {
        let pages = pages
            .as_array()
            .filter(|a| !a.is_empty() && a.len() <= 12)
            .ok_or_else(|| err("invalid_params", "扫描页回执数量无效"))?;
        let mut scans = json!({});
        for item in pages {
            let render = receipt(engine, source, &item["render_command"], "pdf_render")?;
            let page = item["page"]
                .as_u64()
                .filter(|n| *n > 0)
                .ok_or_else(|| err("invalid_params", "扫描页码无效"))?;
            require(
                item.as_object().is_some_and(|o| o.len() == 3)
                    && render["page"] == page
                    && scans.get(page.to_string()).is_none(),
                "扫描页码不符或重复",
            )?;
            let image: MaterialRef = serde_json::from_value(render["output"].clone())
                .map_err(|_| err("storage", "渲染回执损坏"))?;
            require(
                image.project_id == source.project_id
                    && image.sha256 == render["sha256"]
                    && render["verified"] == true,
                "扫描页原件不符",
            )?;
            engine.validate_material(&image)?;
            let ocr = receipt(engine, &image, &item["ocr_command"], "recognize")?;
            scans[page.to_string()] = json!({"render":render,"ocr":ocr,"commands":item});
        }
        resolved["scans"] = scans;
    }
    Ok(resolved)
}
