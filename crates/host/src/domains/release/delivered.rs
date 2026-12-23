//! What a build takes over from the implementing side's receipt and what it
//! runs itself. The receipt answers the contract comparison (R1–R8, R10, R11)
//! and the public cases (R9). Only what it does not cover, or what no longer
//! matches, runs again here, and the record names the reason rule by rule.
use super::evidence::Gap;
use super::rules::Rule;
use super::*;
use crate::domains::{handoff::acceptance::RULES, protocol::Trust};

/// The delegation a delivery answers.
pub(in crate::domains) struct Delivery<'a> {
    pub package: &'a Value,
    pub ticket: &'a Value,
    pub criteria: &'a Value,
    pub trust: Trust,
}

/// The two halves of the check, as this side runs them.
pub(in crate::domains) struct Local<'a> {
    pub compare: &'a dyn Fn() -> Result<()>,
    pub run: &'a dyn Fn() -> Result<Value>,
    /// What an adopted public trial does not prove for the signed contract.
    pub gaps: &'a dyn Fn(&Value) -> Vec<Gap>,
    pub materialize: &'a dyn Fn(&Value) -> Result<()>,
}

fn applies(rule: &str, criteria: &Value) -> bool {
    match rule {
        "R8" => criteria["first_package"].is_object(),
        "R9" => criteria["verification"].is_object(),
        "R10" => criteria["unchanged_services"].is_object(),
        "R11" => criteria["naming"].is_object(),
        _ => true,
    }
}

/// A rule this side checked itself, with why the receipt did not settle it.
fn rerun(rule: &str, criteria: &Value, reason: &str) -> Value {
    let result = if applies(rule, criteria) {
        "passed"
    } else {
        "not_applicable"
    };
    json!({"rule":rule,"result":result,"source":"rerun","reason":reason})
}

/// A finding of the trial runner means the delivery fails its own contract.
fn upstream(error: Error) -> Error {
    if !lifecycle::judged(&error) {
        return error;
    }
    let mut refused = err(
        devdesk_core::UPSTREAM_DEFECT_CODE,
        Rule::R9.issue(&error.message),
    )
    .technical_not_applied();
    refused.context = error.context;
    refused
}

/// The build result of a delegated delivery and the record of how each rule
/// was settled.
pub(in crate::domains) fn settle(
    delivery: &Delivery<'_>,
    archive: &[u8],
    toolchain: &Value,
    local: &Local<'_>,
) -> Result<(Value, Value)> {
    let receipt = &delivery.package["acceptance_receipt"];
    let whole = super::receipt::adopt_delivery(
        delivery.package,
        delivery.ticket,
        archive,
        toolchain,
        delivery.trust,
    );
    // A version 1 receipt answers the public cases only.
    let mut used = configuration_hash(receipt);
    let (answered, contract, cases) = match whole {
        Ok(adopted) => {
            used = adopted.receipt_sha256;
            (adopted.rules, None, Ok(adopted.build))
        }
        Err(reason) if receipt["version"] == 1 => (
            json!([{"rule":"R9","result":"passed"}]),
            Some(reason),
            super::receipt::adopt(
                delivery.package,
                delivery.criteria,
                &MaterialRef::digest(archive),
                toolchain,
                delivery.trust,
            ),
        ),
        Err(reason) => (Value::Null, Some(reason.clone()), Err(reason)),
    };
    let contract = contract.map(|reason| Rule::E1.issue(reason));
    if contract.is_some() {
        (local.compare)()?;
    }
    let cases = cases.and_then(|build| {
        let open = (local.gaps)(&build["trial"]);
        if open.is_empty() {
            Ok(build)
        } else {
            Err(format!(
                "验收回执没有覆盖本契约需要的全部凭据：{}",
                evidence::refusal(&open)
            ))
        }
    });
    let (build, trial) = match cases {
        Ok(build) => {
            (local.materialize)(delivery.package)?;
            (build, None)
        }
        Err(reason) => (
            (local.run)().map_err(upstream)?,
            Some(Rule::E1.issue(reason)),
        ),
    };
    let rules: Vec<Value> = RULES
        .into_iter()
        .map(|rule| {
            let reason = if rule == "R9" { &trial } else { &contract };
            match reason {
                Some(reason) => rerun(rule, delivery.criteria, reason),
                None => {
                    let row = answered
                        .as_array()
                        .into_iter()
                        .flatten()
                        .find(|row| row["rule"] == rule)
                        .cloned()
                        .unwrap_or_default();
                    json!({"rule":rule,"result":row["result"],"source":"receipt"})
                }
            }
        })
        .collect();
    let mode = match (&contract, &trial) {
        (None, None) => "adopted",
        (Some(_), Some(_)) => "rerun",
        _ => "partial",
    };
    let mut record = json!({"mode":mode,"rules":rules,"toolchain":toolchain,
        "trust":if delivery.trust == Trust::Internal { "internal" } else { "external" }});
    if mode != "rerun" {
        record["receipt"] = json!(used);
    }
    if let Some(reason) = trial.or(contract) {
        record["reason"] = json!(reason);
    }
    Ok((build, record))
}

#[cfg(test)]
#[path = "delivered_tests.rs"]
mod tests;
