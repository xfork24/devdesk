//! Supplemental public examples come only from an authenticated return of
//! the actual H2 draft. They never replace or rewrite the signed definition.
use super::*;

fn key(proof: &str) -> String {
    format!("retests:{}", configuration_hash(&proof))
}

fn append(definition: &mut Value, evidence: &Value) -> Result<()> {
    let case = &evidence["case"];
    let clause = text(evidence, "clause")?;
    let public = &definition["contract"];
    require(
        definition["verification"]["kind"] == "service"
            && matches!(
                clause,
                "inputs"
                    | "outputs"
                    | "exceptions"
                    | "files"
                    | "interactions"
                    | "cancellation"
                    | "first_use"
            )
            && text(public, clause).is_ok()
            && text(evidence, "actual").is_ok()
            && evidence.as_object().is_some_and(|o| o.len() == 3)
            && matches!(case["kind"].as_str(), Some("positive" | "negative"))
            && case.as_object().is_some_and(|o| {
                o.keys().all(|k| {
                    matches!(
                        k.as_str(),
                        "kind" | "input" | "expected" | "reason" | "reason_exact"
                    )
                })
            })
            && case["expected"].is_object()
            && case["input"].is_object()
            && !case["input"].to_string().contains("$file")
            && (case["kind"] != "negative"
                || text(public, "exceptions")?.contains(text(case, "reason")?)),
        "复测须指明已签 contract 中的 clause 字段名、实际偏差 actual 和公开 case。仅允许正例或反例，拒绝原因必须来自原签条款",
    )?;
    let plan = &mut definition["verification"];
    let cases = plan["cases"]
        .as_array_mut()
        .ok_or_else(|| err("storage", "缺少原签案例"))?;
    if !cases.iter().any(|c| c == case) {
        cases.push(case.clone());
    }
    lifecycle::validate_cases(
        &definition["verification"],
        definition.get("extension").is_some(),
    )?;
    lifecycle::check_public_rejection_reasons(definition)
}

pub(super) fn effective(
    engine: &Engine,
    proof: &str,
    definition: &Value,
) -> Result<(Value, Value)> {
    let mut effective = definition.clone();
    let mut evidence = vec![];
    if let Some(row) = engine.store.extension_state_get(NS, &key(proof))? {
        let rows = row
            .value
            .as_array()
            .ok_or_else(|| storage("复测清单损坏"))?;
        for reference in rows {
            let material: MaterialRef =
                serde_json::from_value(reference.clone()).map_err(storage)?;
            let bytes = engine.read_material(&material)?;
            material.verify(&bytes)?;
            let doc: Value = serde_json::from_slice(&bytes).map_err(storage)?;
            require(
                doc["confirmation_id"] == proof
                    && doc["definition_sha256"] == configuration_hash(definition)
                    && doc["retired_build"].is_string()
                    && doc["interaction_id"].is_string(),
                "复测不属于当前签署版本",
            )?;
            append(&mut effective, &doc["retest"])?;
            evidence.push(reference.clone());
        }
    }
    Ok((effective, json!(evidence)))
}

pub(crate) fn prepare_return(
    engine: &Engine,
    root: &str,
    gate: &Value,
    answer: &Value,
    approval: Option<&Value>,
) -> Result<String> {
    require(
        gate["kind"] == "acceptance"
            && gate["status"] == "waiting_confirmation"
            && gate["signed"] != true,
        "只有当前 H2 退回可以添加复测",
    )?;
    let _lock = decisions::guard(root)?;
    let (proof, definition) = approved(engine, root, lifecycle::decision_tag(true))?;
    let build = text(&gate["data"], "build_id")?;
    let candidate = engine
        .store
        .extension_state_get(NS, build)?
        .ok_or_else(|| storage("缺少原候选"))?
        .value;
    require(
        build.starts_with(&format!("build:{root}:"))
            && candidate["requirements"] == proof
            && candidate["archive"]["sha256"] == gate["data"]["archive_sha256"]
            && candidate["sample"]["sha256"] == gate["data"]["sample_sha256"],
        "原签署、候选或试装材料不匹配",
    )?;
    let reason = format!(
        "{}\n按原签署修复并复测以下公开反例，不得改变业务规则。\n{}",
        text(answer, "reason")?,
        answer["retest"]
    );
    require(
        reason.chars().count() <= 2000,
        "意见与复测合计过长，请精简至 1900 字以内",
    )?;
    let (mut plan, refs) = effective(engine, &proof, &definition)?;
    append(&mut plan, &answer["retest"])?;
    if let Some(approval) = approval {
        let key = key(&proof);
        let old = engine.store.extension_state_get(NS, &key)?;
        let mut entries = refs.as_array().unwrap().clone();
        let project = engine
            .store
            .project_id()
            .ok_or_else(|| storage("缺少所属项目"))?;
        let document = json!({"root":root,"confirmation_id":proof,"definition_sha256":configuration_hash(&definition),
            "interaction_id":text(approval,"interaction_id")?,"approval_digest":approval["sha256"],
            "answer_digest":approval["answer_digest"],"retired_build":build,
            "archive_sha256":gate["data"]["archive_sha256"],"sample_sha256":gate["data"]["sample_sha256"],
            "retest":answer["retest"]});
        let bytes = serde_json::to_vec(&document).map_err(storage)?;
        if !entries
            .iter()
            .any(|e| e["sha256"] == MaterialRef::digest(&bytes))
        {
            let material = engine.seal_material(&project, "retest.json", "trial", &bytes)?;
            entries.push(json!(material));
            engine.store.extension_state_put(
                NS,
                &key,
                Some(old.map_or(0, |r| r.revision)),
                &json!(entries),
            )?;
        }
    }
    Ok(reason)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn supplementary_case_is_additive_and_cannot_select_another_service_or_change_a_rule() {
        let original = json!({"delivery_route":"delegated","contract":{"exceptions":"BAD_INPUT","outputs":"n"},
            "verification":{"kind":"service","business_id":"example","service":"example.sum","version":1,
            "pilot":{"source":"client","subject":"user"},"first":{"input":{},"expected":{"n":1}},"result_fields":["n"],
            "cases":[{"kind":"positive","input":{},"expected":{"n":1}},{"kind":"negative","input":{"x":0},"expected":{},"reason":"BAD_INPUT"},
                {"kind":"holdout","input":{"x":3},"expected":{"n":3}}]}});
        let mut current = original.clone();
        let mut evidence = json!({"clause":"exceptions","actual":"accepted","case":{"kind":"negative","input":{"x":-1},"expected":{},"reason":"BAD_INPUT"}});
        append(&mut current, &evidence).unwrap();
        append(&mut current, &evidence).unwrap();
        assert_eq!(
            current["verification"]["cases"].as_array().unwrap().len(),
            4
        );
        assert_eq!(
            original["verification"]["cases"].as_array().unwrap().len(),
            3
        );
        for (field, value) in [
            ("kind", json!("holdout")),
            ("reason", json!("NEW_RULE")),
            ("entry", json!({})),
            ("input", json!({})),
            ("files", json!([])),
        ] {
            let mut bad = evidence.clone();
            bad["case"][field] = value;
            assert!(append(&mut current.clone(), &bad).is_err());
        }
        evidence["clause"] = json!("internal");
        assert!(append(&mut current, &evidence).is_err());
    }
}
