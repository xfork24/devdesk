//! Bind a handler's facts to its frozen declaration, never to handler-supplied routing.
use devdesk_domain::{Result, configuration_hash as hash, err, require};
pub use devdesk_spi::service_binding::*;
use serde_json::{Value, json};

pub fn declaration(contract: &Value, name: &str) -> Result<TransactionDeclaration> {
    let rule: TransactionDeclaration =
        serde_json::from_value(contract["transactions"][name].clone())
            .map_err(|_| err("denied", "未签署的事务操作"))?;
    require(
        rule.payload_schema.is_object()
            && (1..=32).contains(&rule.max_attempts)
            && [&rule.target, &rule.currency, &rule.key_namespace]
                .iter()
                .all(|s| {
                    !s.is_empty()
                        && s.len() <= 128
                        && s.bytes()
                            .all(|v| v.is_ascii_alphanumeric() || b"._-".contains(&v))
                })
            && (rule.batch != Batch::Atomic || rule.mode == EffectMode::Atomic)
            && (rule.mode != EffectMode::Atomic || rule.batch != Batch::Independent),
        "事务操作声明无效",
    )?;
    Ok(rule)
}

/// Configuration indexed by operation name. The same policy is rechecked
/// on admission and before granting egress, including after recovery.
pub fn authorize(contract: &Value, bindings: &Value, name: &str) -> Result<TargetCapabilities> {
    let rule = declaration(contract, name)?;
    let cap: TargetCapabilities = serde_json::from_value(bindings[name].clone())
        .map_err(|_| err("denied", "缺少事务执行授权"))?;
    require(
        cap.key_namespace == rule.key_namespace
            && cap.target == rule.target
            && cap.currency == rule.currency
            && cap.idempotent
            && cap.lookup
            && cap.close_attempt
            && cap.max_units > 0
            && (!rule.result_required || cap.result_lookup)
            && (rule.mode == EffectMode::Irreversible || cap.compensate)
            && (rule.mode != EffectMode::Atomic || cap.atomic),
        "目标未满足事务声明",
    )?;
    Ok(cap)
}
pub fn plan(contract: &Value, effect: &Value) -> Result<Value> {
    let mut e = effect.clone();
    let obj = e
        .as_object_mut()
        .ok_or_else(|| err("invalid_params", "需要操作对象"))?;
    require(
        obj.remove("kind") == Some(json!("transaction")),
        "需要事务操作",
    )?;
    let name = obj
        .remove("operation")
        .ok_or_else(|| err("invalid_params", "缺少操作"))?;
    let rule = declaration(
        contract,
        name.as_str()
            .ok_or_else(|| err("invalid_params", "缺少操作"))?,
    )?;
    let item: TransactionItem =
        serde_json::from_value(e).map_err(|_| err("invalid_params", "事务参数无效"))?;
    require(
        item.units > 0
            && item.units <= 9_007_199_254_740_991
            && item.expires_at > 0
            && !item.key.is_empty()
            && item.key.len() <= 256
            && item.key.trim() == item.key
            && !item.key.chars().any(char::is_control)
            && item.payload.is_object(),
        "业务键、数量或载荷无效",
    )?;
    let key = hash(&("business/v1", &rule.key_namespace, &item.key));
    let mut spec = json!({"key":key,"target":rule.target,"currency":rule.currency,"units":item.units,
        "payload":item.payload,"expires_at":item.expires_at,"irreversible":rule.mode==EffectMode::Irreversible,"max_attempts":rule.max_attempts});
    if rule.result_required {
        spec["result_required"] = json!(true);
    }
    Ok(json!({"kind":"plan","spec":spec}))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn business_key_survives_changes_in_payload_and_package_version() {
        let mut c = json!({"transactions":{"settle":{"key_namespace":"store.settle","target":"bank","currency":"CNY","payload_schema":{},"max_attempts":2,"mode":"compensatable","batch":"independent"}}});
        let mut e = json!({"kind":"transaction","operation":"settle","key":"sale.100","units":10,"payload":{"account":"shop"},"expires_at":3000});
        let first = plan(&c, &e).unwrap();
        c["version"] = json!(3);
        e["units"] = json!(15);
        let second = plan(&c, &e).unwrap();
        assert_eq!(first["spec"]["key"], second["spec"]["key"]);
        assert_ne!(first, second);
        e["target"] = json!("other");
        assert!(plan(&c, &e).is_err());
    }
    #[test]
    fn atomic_requires_one_capable_target_and_result_recovery() {
        let mut c = json!({"transactions":{"settle":{"key_namespace":"store.settle","target":"bank","currency":"CNY","payload_schema":{},"max_attempts":2,"mode":"atomic","batch":"atomic","result_required":true}}});
        let mut caps = json!({"settle":{"key_namespace":"store.settle","target":"bank","currency":"CNY","max_units":10,"idempotent":true,"lookup":true,"close_attempt":true,"compensate":true,"result_lookup":true,"atomic":true}});
        authorize(&c, &caps, "settle").unwrap();
        for k in [
            "atomic",
            "result_lookup",
            "close_attempt",
            "idempotent",
            "lookup",
            "compensate",
        ] {
            caps["settle"][k] = json!(false);
            assert!(authorize(&c, &caps, "settle").is_err());
            caps["settle"][k] = json!(true);
        }
        c["transactions"]["settle"]["batch"] = json!("independent");
        assert!(authorize(&c, &caps, "settle").is_err());
    }
}
