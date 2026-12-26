//! Deterministic L1 resolution. Requirements describe the signed capability.
//! Only deployment-owned candidates may carry grants, measurements and cost.
//! A decision is safe to persist without the private connection configuration.
use super::*;
use serde::Deserialize;
use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct Lock {
    provider: Option<String>,
    model: Option<String>,
    revision: Option<String>,
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "snake_case")]
enum Strategy {
    #[default]
    Quality,
    Latency,
    Cost,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Requirements {
    contract: String,
    capabilities: Vec<String>,
    regions: Vec<String>,
    #[serde(default)]
    allow_external: bool,
    #[serde(default)]
    lock: Lock,
    #[serde(default)]
    strategy: Strategy,
    min_quality_bps: Option<u64>,
    min_idempotency_secs: Option<u64>,
    #[serde(default)]
    reconcilable: bool,
}

#[derive(Deserialize)]
struct Candidate {
    provider: String,
    model: String,
    revision: String,
    deployment: String,
    contract: String,
    region: String,
    capabilities: Vec<String>,
    healthy: bool,
    available: u64,
    cost_micros: u64,
    latency_ms: u64,
    #[serde(default)]
    idempotency_secs: u64,
    #[serde(default)]
    reconcilable: bool,
    quality: Option<Measurement>,
}

#[derive(Deserialize)]
struct Measurement {
    samples: u64,
    passed: u64,
    measured_at: u64,
    expires_at: u64,
    evidence_sha256: String,
}

impl Candidate {
    fn quality(&self, now: u64) -> Option<u64> {
        // The private policy supplies an attested evaluation summary. Bind
        // it to this exact implementation and recompute its score; copying
        // another model's evidence or editing its time window invalidates it.
        let q = self.quality.as_ref()?;
        if q.measured_at > now || q.expires_at <= now || q.passed > q.samples || q.samples == 0 {
            return None;
        }
        let report = serde_json::to_vec(&(
            "ocr-evaluation/1",
            &self.contract,
            &self.provider,
            &self.model,
            &self.revision,
            q.measured_at,
            q.expires_at,
            q.passed,
            q.samples,
        ))
        .ok()?;
        if MaterialRef::digest(&report) != q.evidence_sha256 {
            return None;
        }
        Some((u128::from(q.passed) * 10_000 / u128::from(q.samples)) as u64)
    }

    fn exclude(
        &self,
        req: &Requirements,
        now: u64,
        cost: Option<u64>,
        budget: u64,
    ) -> Option<&'static str> {
        if self.contract != req.contract
            || !req
                .capabilities
                .iter()
                .all(|c| self.capabilities.contains(c))
        {
            return Some("contract");
        }
        if !matches!(self.deployment.as_str(), "external" | "local")
            || (self.deployment == "external" && !req.allow_external)
            || !req.regions.contains(&self.region)
        {
            return Some("boundary");
        }
        if req
            .lock
            .provider
            .as_ref()
            .is_some_and(|v| v != &self.provider)
            || req.lock.model.as_ref().is_some_and(|v| v != &self.model)
            || req
                .lock
                .revision
                .as_ref()
                .is_some_and(|v| v != &self.revision)
        {
            return Some("lock");
        }
        if req
            .min_quality_bps
            .is_some_and(|min| self.quality(now).is_none_or(|q| q < min))
        {
            return Some("quality");
        }
        if (req.reconcilable && !self.reconcilable)
            || req
                .min_idempotency_secs
                .is_some_and(|min| self.idempotency_secs < min)
        {
            return Some("transaction");
        }
        if cost.is_none_or(|v| v > budget) {
            return Some("budget");
        }
        if !self.healthy || self.available == 0 {
            return Some("busy");
        }
        None
    }
}

/// Returns a candidate index, never an endpoint. The caller must dispatch the
/// frozen connection associated with that index, under the same policy revision.
/// Budget and capacity snapshots here are filters, not atomic reservations.
pub(crate) fn select_provider(
    requirements: &Value,
    candidates: &[Value],
    budget: u64,
    units: u64,
) -> Result<Value> {
    let req: Requirements = serde_json::from_value(requirements.clone())
        .map_err(|_| err("invalid_params", "OCR 能力声明无效"))?;
    require(
        req.contract == "ocr/1"
            && req.capabilities.iter().any(|c| c == "image-input")
            && !req.regions.is_empty()
            && req.min_quality_bps.is_none_or(|v| v <= 10_000)
            && candidates.len() <= 64
            && units > 0,
        "OCR 契约、区域、质量或用量无效",
    )?;
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    let mut decisions = Vec::new();
    let mut ranks = Vec::new();
    for (index, row) in candidates.iter().enumerate() {
        let candidate = serde_json::from_value::<Candidate>(row.clone())
            .map_err(|_| err("invalid_params", "OCR 候选格式无效"))?;
        let mut entry = json!({"index":index,"provider":field(row,"provider")?,
            "model":field(row,"model")?,"revision":field(row,"revision")?,
            "region":field(row,"region")?,"deployment":candidate.deployment,
            "latency_ms":candidate.latency_ms,"reason":"eligible"});
        let cost = candidate.cost_micros.checked_mul(units);
        entry["estimated_micros"] = json!(cost);
        let quality = candidate.quality(now);
        if let Some(q) = &candidate.quality {
            entry["quality"] =
                json!({"measured_at":q.measured_at,"expires_at":q.expires_at,"bps":quality});
        }
        let excluded = candidate.exclude(&req, now, cost, budget);
        if row.get("authorized").is_some_and(|v| v != true)
            && matches!(excluded, None | Some("busy"))
        {
            entry["reason"] = json!("grant");
        } else if let Some(reason) = excluded {
            entry["reason"] = json!(reason);
        } else {
            let loss = 10_001 - quality.map_or(0, |q| q + 1);
            let price = cost.unwrap();
            let latency = candidate.latency_ms;
            let score = match req.strategy {
                Strategy::Quality => (loss, price, latency),
                Strategy::Latency => (latency, loss, price),
                Strategy::Cost => (price, loss, latency),
            };
            ranks.push((score, index));
        }
        decisions.push(entry);
    }
    let Some((_, index)) = ranks.into_iter().min() else {
        let busy = decisions.iter().any(|row| row["reason"] == "busy");
        let reasons = decisions
            .iter()
            .map(|row| format!("{}:{}", row["index"], row["reason"]))
            .collect::<Vec<_>>();
        return Err(err(
            if busy { BUSY } else { "blocked" },
            format!("没有满足约束的 OCR 候选 [{}]", reasons.join(", ")),
        ));
    };
    decisions[index]["reason"] = json!("selected");
    let mut result = decisions[index].clone();
    result["policy_revision"] = json!(configuration_hash(&(
        "ocr/1",
        requirements,
        candidates,
        budget
    )));
    result["candidates"] = json!(decisions);
    Ok(result)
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
