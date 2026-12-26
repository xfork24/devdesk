//! A private deployment grant narrows both the signed service requirements and
//! public project policy. A URL or credential never comes from either of those.
use super::*;
use crate::material_processor::ocr_policy::validate_endpoint;

pub(super) fn grant(cfg: &Value, r: &Value, row: &Value) -> Outcome<String> {
    let signed = &r["contract"]["recognition"];
    checked(signed.is_object(), "unsigned_recognition")?;
    let conn = &cfg["ocr_connections"][text(row, "provider")?];
    checked(
        conn["package_digest"] == r["digest"]
            && [
                "model",
                "deployment",
                "revision",
                "region",
                "kind",
                "cost_micros",
                "capabilities",
            ]
            .iter()
            .all(|k| !row[*k].is_null() && conn[*k] == row[*k]),
        "ocr_grant",
    )?;
    let external = validate_endpoint(conn).map_err(|e| e.code)?;
    checked(
        !external
            || (signed["allow_external"] == true
                && conn["allow_external"] == true
                && conn["credential_env"].is_string()),
        "ocr_external_denied",
    )?;
    checked(
        row["kind"] != "vision_llm"
            || row["capabilities"]
                .as_array()
                .is_some_and(|v| v.iter().any(|k| k == "structured-output")),
        "ocr_capabilities",
    )?;
    checked(
        conn["receipt_public_key"]
            .as_str()
            .and_then(|v| STANDARD.decode(v).ok())
            .is_some_and(|v| v.len() == 32),
        "missing_receipt_key",
    )?;
    Ok(hash(conn))
}

pub(super) fn profile(
    cfg: &Value,
    r: &Value,
    decision: &Value,
    effect: &Value,
    files: &[Value],
) -> Outcome<Value> {
    if decision["connection_digest"].is_null() {
        return Ok(decision["engines"].clone());
    }
    let provider = text(decision, "provider")?;
    let conn = &cfg["ocr_connections"][provider];
    checked(
        conn["package_digest"] == r["digest"] && hash(conn) == decision["connection_digest"],
        "provider_changed",
    )?;
    if let Some(ids) = conn.get("allowed_sha256") {
        checked(
            ids.as_array()
                .is_some_and(|ids| files.iter().all(|file| ids.contains(&file["sha256"]))),
            "ocr_input_denied",
        )?;
    }
    if conn["allow_full_image"] != true {
        let allowed = conn["allowed_rects"].as_array().ok_or("ocr_scope")?;
        checked(
            effect["regions"].as_array().is_some_and(|rs| {
                !rs.is_empty()
                    && rs
                        .iter()
                        .all(|v| v["rect"].is_array() && allowed.contains(&v["rect"]))
            }),
            "ocr_scope",
        )?;
    }
    let token = if let Some(reference) = conn.get("credential_env") {
        let name = reference
            .as_str()
            .filter(|s| {
                s.starts_with("DEVDESK_OCR_KEY_")
                    && s.chars()
                        .all(|c| c == '_' || c.is_ascii_uppercase() || c.is_ascii_digit())
            })
            .ok_or("ocr_credential")?;
        Some(
            std::env::var(name)
                .ok()
                .filter(|v| {
                    !v.trim().is_empty() && v.len() < 8192 && !v.chars().any(char::is_control)
                })
                .ok_or("ocr_credential")?,
        )
    } else {
        None
    };
    let item = json!({"kind":conn["kind"],"model":conn["model"],"provider":provider,"revision":conn["revision"],"deployment":conn["deployment"],"cost_micros":conn["cost_micros"],"capabilities":conn["capabilities"],"endpoint":conn["endpoint"],"token":token});
    Ok(
        json!({"batch_id":decision["batch_id"],"id":"runtime","label":"OCR","engines":[item],"min_confidence":0.0,"budget_micros":decision["estimated_micros"],"max_attempts":1}),
    )
}
