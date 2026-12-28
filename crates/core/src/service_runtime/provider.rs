//! Deterministic L1 resolution. Requirements describe the signed capability.
//! Only deployment-owned candidates may carry grants, measurements and cost.
//! A decision is safe to persist without the private connection configuration.
use super::*;
use devdesk_domain::{MaterialRef, configuration_hash};
use serde::Deserialize;

fn field<'a>(item: &'a Value, key: &str) -> Result<&'a str> {
    item[key]
        .as_str()
        .filter(|s| !s.trim().is_empty() && s.len() <= 256 && !s.chars().any(char::is_control))
        .ok_or_else(|| err("invalid_params", format!("能力候选需要有效的 {key}")))
}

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
            if self.contract == "ocr/1" {
                "ocr-evaluation/1"
            } else {
                "provider-evaluation/1"
            },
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
        if !matches!(self.deployment.as_str(), "external" | "local" | "process")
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
pub fn select(
    requirements: &Value,
    candidates: &[Value],
    budget: u64,
    units: u64,
    now: u64,
) -> Result<Value> {
    let req: Requirements = serde_json::from_value(requirements.clone())
        .map_err(|_| err("invalid_params", "能力声明无效"))?;
    require(
        !req.contract.is_empty()
            && !req.capabilities.is_empty()
            && !req.regions.is_empty()
            && req.min_quality_bps.is_none_or(|v| v <= 10_000)
            && candidates.len() <= 64
            && units > 0,
        "契约、区域、质量或用量无效",
    )?;
    let mut decisions = Vec::new();
    let mut ranks = Vec::new();
    for (index, row) in candidates.iter().enumerate() {
        let candidate = serde_json::from_value::<Candidate>(row.clone())
            .map_err(|_| err("invalid_params", "候选格式无效"))?;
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
            if busy { "capability_busy" } else { "blocked" },
            format!("没有满足约束的 候选 [{}]", reasons.join(", ")),
        ));
    };
    decisions[index]["reason"] = json!("selected");
    let mut result = decisions[index].clone();
    result["policy_revision"] = json!(configuration_hash(&(
        &req.contract,
        requirements,
        candidates,
        budget
    )));
    result["candidates"] = json!(decisions);
    Ok(result)
}
