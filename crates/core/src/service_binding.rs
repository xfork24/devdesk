//! Bind a handler's facts to its frozen declaration, never to handler-supplied routing.
pub mod saga;
use devdesk_domain::{Result, configuration_hash as hash, err, require};
pub use devdesk_spi::service_binding::*;
use serde_json::{Value, json};

pub fn declaration(contract: &Value, name: &str) -> Result<TransactionDeclaration> {
    let rule: TransactionDeclaration =
        serde_json::from_value(contract["transactions"][name].clone())
            .map_err(|_| err("denied", "未签署的事务操作"))?;
    require(
        rule.payload_schema.is_object()
            && rule.business_key.as_ref().is_none_or(|k| {
                [&k.input_pointer, &k.payload_pointer]
                    .iter()
                    .all(|p| p.starts_with('/') && p.len() <= 512)
            })
            && rule.compensation.as_ref().is_none_or(|v| {
                rule.mode != EffectMode::Irreversible
                    && v.payload_schema.is_object()
                    && !v.units_field.is_empty()
                    && !v.copy_fields.is_empty()
                    && v.copy_fields
                        .iter()
                        .all(|k| !k.is_empty() && k != &v.units_field)
                    && v.copy_fields
                        .iter()
                        .collect::<std::collections::BTreeSet<_>>()
                        .len()
                        == v.copy_fields.len()
            })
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
            && cap.idempotency_window_ms != Some(0)
            && (!rule.result_required || cap.result_lookup)
            && (rule.mode == EffectMode::Irreversible || cap.compensate)
            && (rule.mode != EffectMode::Atomic || cap.atomic),
        "目标未满足事务声明",
    )?;
    Ok(cap)
}
/// Both hosts must validate the whole batch before taking ownership of any
/// business key. An atomic target receives one command with its whole payload.
/// `refused`: items of earlier batches that the request goes on without.
pub fn plans(
    contract: &Value,
    input: &Value,
    effect: &Value,
    refused: &[saga::Refused],
) -> Result<Vec<Value>> {
    let invalid = || err("invalid_batch", "批次结构无效");
    let name = effect["operation"].as_str().ok_or_else(invalid)?;
    let rule = declaration(contract, name)?;
    if rule.saga.is_some() {
        saga::validate(contract)?;
        saga::complete_set(contract, input, effect, &rule, refused)?;
    }
    let bound = |item: &Value| {
        if let Some(source) = &rule.business_key {
            let key = &item["key"];
            let admitted = input.pointer(&source.input_pointer);
            let matches = if rule.batch == Batch::Independent {
                admitted
                    .and_then(Value::as_array)
                    .is_some_and(|keys| keys.contains(key))
            } else {
                admitted == Some(key)
            };
            if !key.is_string()
                || !matches
                || item["payload"].pointer(&source.payload_pointer) != Some(key)
            {
                return Err(err(
                    "business_key_mismatch",
                    "业务键必须匹配冻结输入及目标载荷",
                ));
            }
        }
        plan(contract, item)
    };
    if rule.batch != Batch::Independent {
        return Ok(vec![bound(effect)?]);
    }
    if effect["kind"] != "transaction" || effect.as_object().is_none_or(|o| o.len() != 3) {
        return Err(invalid());
    }
    let mut seen = std::collections::BTreeSet::new();
    effect["items"]
        .as_array()
        .filter(|v| !v.is_empty() && v.len() <= 128)
        .ok_or_else(invalid)?
        .iter()
        .map(|item| {
            if !item.is_object() || item.get("operation").is_some() || item.get("kind").is_some() {
                return Err(invalid());
            }
            let mut item = item.clone();
            item["operation"] = json!(name);
            item["kind"] = json!("transaction");
            let cmd = bound(&item)?;
            if !seen.insert(cmd["spec"]["key"].as_str().ok_or_else(invalid)?.to_owned()) {
                return Err(err("duplicate_item", "批次中存在相同业务键"));
            }
            Ok(cmd)
        })
        .collect()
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
    if let Some(undo) = &rule.compensation
        && (undo.copy_fields.iter().any(|k| item.payload[k].is_null())
            || item.payload[&undo.units_field] != item.units)
    {
        return Err(err("transaction_mismatch", "补偿关联字段缺失或数量不符"));
    }
    let key = hash(&("business/v1", &rule.key_namespace, &item.key));
    let mut spec = json!({"key":key,"target":rule.target,"currency":rule.currency,"units":item.units,
        "payload":item.payload,"expires_at":item.expires_at,"irreversible":rule.mode==EffectMode::Irreversible,"max_attempts":rule.max_attempts});
    if rule.result_required {
        spec["result_required"] = json!(true);
    }
    if rule
        .saga
        .as_ref()
        .is_some_and(|saga| saga.on_refused == OnRefused::Continue)
    {
        spec["optional"] = json!(true);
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
    fn signed_key_must_match_frozen_input_and_outbound_payload() {
        let mut c = json!({"transactions":{"pay":{"key_namespace":"transfer","target":"bank","currency":"CNY","payload_schema":{},"max_attempts":2,"mode":"compensatable","business_key":{"input_pointer":"/id","payload_pointer":"/reference/id"}}}});
        let mut e = json!({"kind":"transaction","operation":"pay","key":"a","payload":{"reference":{"id":"a"}},"units":1,"expires_at":1000});
        let input = json!({"id":"a"});
        assert!(plans(&c, &input, &e, &[]).is_ok());
        e["key"] = json!("b");
        assert_eq!(
            plans(&c, &input, &e, &[]).unwrap_err().code,
            "business_key_mismatch"
        );
        e["payload"]["reference"]["id"] = json!("b");
        assert!(plans(&c, &input, &e, &[]).is_err());
        c["transactions"]["pay"]["batch"] = json!("independent");
        let mut item = e.as_object().unwrap().clone();
        item.remove("operation");
        item.remove("kind");
        let batch = json!({"operation":"pay","kind":"transaction","items":[item]});
        assert!(plans(&c, &json!({"id":["a","b"]}), &batch, &[]).is_ok());
        assert!(plans(&c, &json!({"id":["a"]}), &batch, &[]).is_err());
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
