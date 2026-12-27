//! OCR-specific admission and binding. Candidate selection is shared with Agent models.
use super::*;
use std::time::{SystemTime, UNIX_EPOCH};
pub(crate) fn select_provider(
    requirements: &Value,
    candidates: &[Value],
    budget: u64,
    units: u64,
) -> Result<Value> {
    require(
        requirements["contract"] == "ocr/1"
            && requirements["capabilities"]
                .as_array()
                .is_some_and(|a| a.iter().any(|c| c == "image-input")),
        "OCR 契约无效",
    )?;
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    devdesk_core::service_runtime::provider::select(requirements, candidates, budget, units, now)
        .map_err(|e| {
            if e.code == "capability_busy" {
                err(BUSY, e.message)
            } else {
                e
            }
        })
}

/// A project explicitly opts into one-shot selection. Legacy fallback chains
/// never pass through this path. Validate each actual implementation and grant
/// before ranking; only the winning private engine reaches the isolated SDK.
pub(super) fn resolve_profile(
    engine: &Engine,
    profile: &Value,
    refs: &[MaterialRef],
    params: &Value,
    selected: bool,
    local_models: &[Value],
) -> Result<Value> {
    let Some(requirements) = profile.get("selection") else {
        return prepare(engine, profile, refs, params, selected);
    };
    let candidates = profile["engines"]
        .as_array()
        .filter(|v| (1..=4).contains(&v.len()))
        .ok_or_else(|| err("invalid_params", "OCR 配置需要 1 至 4 个引擎"))?;
    let budget = profile["budget_micros"]
        .as_u64()
        .filter(|v| *v <= 1_000_000_000)
        .ok_or_else(|| err("invalid_params", "需要指定单次 OCR 预算"))?;
    require(
        profile["max_attempts"] == 1,
        "自动选择 OCR 时只允许绑定一个引擎",
    )?;
    let units = (refs.len().max(1) as u64)
        .checked_mul(params["regions"].as_array().map_or(1, Vec::len) as u64)
        .ok_or_else(|| err("invalid_params", "OCR 工作量溢出"))?;
    let mut facts = candidates.clone();
    let mut prepared = Vec::new();
    for item in &mut facts {
        require(item.is_object(), "OCR 候选格式无效")?;
        let mut single = profile.clone();
        single["engines"] = json!([item]);
        let candidate = if item["kind"] == "local_model" {
            local_models
                .iter()
                .find(|m| {
                    item["provider"] == m["extension"]
                        && item["model"] == m["model"]
                        && item["deployment"] == "local"
                        && item["cost_micros"] == 0
                        && item["revision"].as_str()
                            == m["extension"]
                                .as_str()
                                .and_then(|s| s.split_once('/').map(|v| v.1))
                        && item["capabilities"] == m["capabilities"]
                })
                .and_then(|m| {
                    let mut config = profile_metadata(profile, budget).ok()?;
                    config["engines"] = json!([{"kind":"local_model","profile":m["profile"]}]);
                    Some(config)
                })
        } else if matches!(item["kind"].as_str(), Some("ocr_model" | "vision_llm")) {
            prepare(engine, &single, refs, params, selected).ok()
        } else {
            None
        };
        if candidate.is_none() {
            item["authorized"] = json!(false);
        }
        prepared.push(candidate);
    }
    let binding = select_provider(requirements, &facts, budget, units)?;
    let index = binding["index"].as_u64().unwrap() as usize;
    let mut profile = prepared[index]
        .take()
        .ok_or_else(|| err("blocked", "OCR 目标未授权"))?;
    profile["binding"] = binding;
    Ok(profile)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn req() -> Value {
        json!({"contract":"ocr/1","regions":["cn"],"capabilities":["image-input"]})
    }

    fn candidate(provider: &str, price: u64, quality: u64) -> Value {
        let report = serde_json::to_vec(&(
            "ocr-evaluation/1",
            "ocr/1",
            provider,
            "OCR",
            "1",
            1,
            4102444800u64,
            quality,
            10_000,
        ))
        .unwrap();
        json!({
            "provider":provider,"model":"OCR","revision":"1","contract":"ocr/1",
            "capabilities":["image-input"],"deployment":"local","region":"cn",
            "healthy":true,"available":3,"cost_micros":price,"latency_ms":500,
            "quality":{"samples":10_000,"passed":quality,"measured_at":1,"expires_at":4102444800u64,
                "evidence_sha256":MaterialRef::digest(&report)},
            "endpoint":"internal-only","credential_env":"private"
        })
    }

    #[test]
    fn chooses_stable_eligible_provider_with_no_private_configuration() {
        let mut requirements = req();
        let mut providers = [
            candidate("on-device", 0, 9450),
            candidate("process", 5, 9800),
            candidate("remote", 4, 9970),
        ];
        providers[2]["deployment"] = json!("external");
        let choose = |r: &Value, budget| select_provider(r, &providers, budget, 2).unwrap();
        let result = choose(&requirements, 10);
        assert_eq!(result["provider"], "process");
        assert_eq!(result["estimated_micros"], 10);
        assert_eq!(result["candidates"][2]["reason"], "boundary");
        assert!(!result.to_string().contains("internal-only"));
        assert!(!result.to_string().contains("private"));
        assert_eq!(choose(&requirements, 9)["provider"], "on-device");
        requirements["allow_external"] = json!(true);
        assert_eq!(choose(&requirements, 10)["provider"], "remote");
        requirements["strategy"] = json!("cost");
        assert_eq!(choose(&requirements, 10)["provider"], "on-device");
        requirements["lock"] = json!({"provider":"process","revision":"1"});
        assert_eq!(choose(&requirements, 10)["provider"], "process");
        assert_eq!(
            select_provider(&requirements, &providers, 9, 2)
                .unwrap_err()
                .code,
            "blocked"
        );
        let tied = vec![providers[1].clone(), providers[1].clone()];
        assert_eq!(
            select_provider(&requirements, &tied, 10, 2).unwrap()["index"],
            0
        );
    }

    #[test]
    fn never_relaxes_a_lock_grant_or_transaction_requirement() {
        let mut requirements = req();
        requirements["min_quality_bps"] = json!(9300);
        for (key, value, reason) in [
            ("authorized", json!(false), "grant"),
            ("region", json!("offsite"), "boundary"),
            ("quality", json!(null), "quality"),
            ("healthy", json!(false), "busy"),
            ("available", json!(0), "busy"),
            ("cost_micros", json!(u64::MAX), "budget"),
        ] {
            let mut c = candidate("engine", 1, 9400);
            c[key] = value;
            let failure = select_provider(&requirements, &[c], 100, 2).unwrap_err();
            assert!(failure.message.contains(reason));
            assert_eq!(
                failure.code,
                if reason == "busy" { BUSY } else { "blocked" }
            );
        }
        let mut c = candidate("engine", 1, 9400);
        c["quality"]["passed"] = json!(10_000);
        assert!(select_provider(&requirements, std::slice::from_ref(&c), 10, 2).is_err());
        c["quality"]["passed"] = json!(9400);
        c["quality"]["expires_at"] = json!(2);
        assert!(select_provider(&requirements, &[c], 10, 2).is_err());
        for (key, value) in [
            ("lock", json!({"model":"other"})),
            ("lock", json!({"revision":"old"})),
            ("lock", json!({"typo":"other"})),
            ("min_idempotency_secs", json!(3600)),
            ("reconcilable", json!(true)),
            ("capabilities", json!(["image-input", "tables"])),
        ] {
            requirements = req();
            requirements[key] = value;
            assert!(
                select_provider(&requirements, &[candidate("engine", 1, 9700)], 10, 2).is_err()
            );
        }
    }
}
