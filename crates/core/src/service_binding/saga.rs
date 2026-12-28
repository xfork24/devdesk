//! Graph validation, stable identity and binding of an executable transaction.
//! No dispatch credentials, endpoints or mutable caller-selected routing.
use super::*;
use std::collections::{BTreeMap, BTreeSet};

fn invalid() -> devdesk_domain::Error {
    err("invalid_saga", "事务图不完整或逆向责任不唯一")
}
pub fn validate(contract: &Value) -> Result<()> {
    let Some(entries) = contract["transactions"].as_object() else {
        return Ok(());
    };
    if !entries.values().any(|v| v.get("saga").is_some()) {
        return Ok(());
    }
    let mut graph = BTreeMap::new();
    let mut actions = BTreeSet::new();
    let mut legs = BTreeSet::new();
    for name in entries.keys() {
        let declaration = declaration(contract, name)?;
        let rule = declaration.saga.ok_or_else(invalid)?;
        let expected = match rule.action.as_str() {
            "charge" => "refund",
            "reserve" => "release",
            "record" => "void",
            "confirm" => "return",
            "adjust" => "restore",
            "renew" => "release",
            "ship" | "refund" => "",
            _ => return Err(invalid()),
        };
        let deps = rule.depends_on.iter().collect::<BTreeSet<_>>();
        let reversible = declaration.mode != EffectMode::Irreversible;
        if rule.version != 2
            || rule.owner.trim().is_empty()
            || rule.owner.len() > 128
            || !matches!(rule.failure.as_str(), "reverse" | "manual")
            || declaration.business_key.is_none()
            // Two operations with one action need a leg each, and never share a business key.
            || !legs.insert((rule.action.clone(), rule.leg.clone()))
            || !actions.insert((rule.action.clone(), declaration.key_namespace.clone()))
            || rule.leg.as_ref().is_some_and(|leg| leg.trim().is_empty() || leg.len() > 128)
            || rule.business_attempts == 0
            // Going on without an item is only possible while it has left nothing at a target.
            || (rule.on_refused == OnRefused::Continue
                && (declaration.batch != Batch::Independent || !deps.is_empty()))
            || (reversible
                && (expected.is_empty()
                    || rule.undo.as_deref() != Some(expected)
                    || declaration.compensation.is_none()))
            || (!reversible
                && (rule.undo.is_some() || !rule.accepts_residual || rule.failure != "manual"))
            || rule.undo_parts.len() > 32
            || rule.undo_parts.contains(&0)
            || (!rule.undo_parts.is_empty() && expected != "refund")
            || rule.depends_on.len() != deps.len()
            || deps.len() > 64
            || rule.depends_on.iter().any(|k| !entries.contains_key(k))
            || rule
                .hold
                .as_ref()
                .is_some_and(|h| !deps.contains(h) || entries[h]["saga"]["action"] != "reserve")
            || rule
                .consumes
                .as_ref()
                .is_some_and(|h| !deps.contains(h) || entries[h]["saga"]["action"] != "charge")
            // A refund stands alone: another request has already ended with what it pays back.
            || (rule.action == "refund")
                != rule.original_pointer.as_ref().is_some_and(|at| at.starts_with('/'))
            || (rule.action == "refund"
                && (reversible || rule.hold.is_some() || rule.consumes.is_some()))
            || (matches!(rule.action.as_str(), "confirm" | "renew") && rule.hold.is_none())
            || (matches!(rule.action.as_str(), "reserve" | "renew")
                && !rule
                    .reservation_ms
                    .is_some_and(|v| (1..=86_400_000).contains(&v)))
            || (rule.action == "adjust" && declaration.batch != Batch::Atomic)
            || (declaration.batch == Batch::Independent && rule.total_pointer.is_none())
        {
            return Err(invalid());
        }
        graph.insert(name.as_str(), rule.depends_on);
    }
    while !graph.is_empty() {
        let Some(done) = graph
            .iter()
            .find(|(_, deps)| deps.is_empty())
            .map(|(name, _)| *name)
        else {
            return Err(invalid());
        };
        graph.remove(done);
        for deps in graph.values_mut() {
            deps.retain(|s| s != done);
        }
    }
    Ok(())
}

/// An item of an earlier independent batch that did not take place. The request goes on
/// without it.
pub struct Refused {
    pub operation: String,
    pub item: String,
    pub units: u64,
}

/// What `refused` leaves of the items under the same input list: the missing keys, and how much
/// of a total they were, unless that total counts something else.
fn without<'a>(
    contract: &Value,
    rule: &TransactionDeclaration,
    refused: &'a [Refused],
) -> Result<(BTreeMap<&'a str, u64>, bool)> {
    let mut missing = BTreeMap::new();
    let mut comparable = true;
    let list = |rule: &TransactionDeclaration| {
        rule.business_key
            .as_ref()
            .map(|key| key.input_pointer.clone())
    };
    let total = |rule: &TransactionDeclaration| {
        rule.saga
            .as_ref()
            .and_then(|saga| saga.total_pointer.clone())
    };
    for item in refused {
        let earlier = declaration(contract, &item.operation)?;
        if list(&earlier) == list(rule) && missing.insert(item.item.as_str(), item.units).is_none()
        {
            comparable &= total(&earlier) == total(rule);
        }
    }
    Ok((missing, comparable))
}

/// Only a whole declared set can be submitted. A retry uses the original
/// individual operation, never a new reduced batch from the handler.
pub(super) fn complete_set(
    contract: &Value,
    input: &Value,
    effect: &Value,
    rule: &TransactionDeclaration,
    refused: &[Refused],
) -> Result<()> {
    let saga = rule.saga.as_ref().ok_or_else(invalid)?;
    let key = rule.business_key.as_ref().ok_or_else(invalid)?;
    let (missing, comparable) = without(contract, rule, refused)?;
    let items = if rule.batch == Batch::Independent {
        let items = effect["items"].as_array().ok_or_else(invalid)?;
        let keys: Vec<_> = input
            .pointer(&key.input_pointer)
            .and_then(Value::as_array)
            .ok_or_else(invalid)?
            .iter()
            .filter(|key| key.as_str().is_none_or(|key| !missing.contains_key(key)))
            .collect();
        if keys.len() != items.len() || !keys.iter().all(|k| items.iter().any(|v| v["key"] == **k))
        {
            return Err(err("incomplete_batch", "批次必须覆盖全部受理项"));
        }
        items.as_slice()
    } else {
        std::slice::from_ref(effect)
    };
    let sum = items
        .iter()
        .try_fold(0u64, |sum, i| sum.checked_add(i["units"].as_u64()?))
        .ok_or_else(invalid)?;
    let left: u64 = missing.values().sum();
    let matches = |total: u64| match comparable {
        true => sum.checked_add(left) == Some(total),
        false => sum <= total,
    };
    if saga.total_pointer.as_ref().is_some_and(|ptr| {
        !input
            .pointer(ptr)
            .and_then(Value::as_u64)
            .is_some_and(matches)
    }) || items.iter().any(|i| {
        i["payload"]["action"] != saga.action
            || i["payload"].get("amount").is_some_and(|v| *v != i["units"])
    }) {
        return Err(err("transaction_mismatch", "动作或总量不符合声明"));
    }
    Ok(())
}

pub fn identity(binding: &Value, rule: &TransactionDeclaration, subject: &str) -> Result<String> {
    let saga = rule.saga.as_ref().ok_or_else(invalid)?;
    if ["scope", "merchant", "account"]
        .iter()
        .any(|k| binding[*k].as_str().is_none_or(str::is_empty))
        || binding["generation"].as_u64().unwrap_or(0) == 0
    {
        return Err(invalid());
    }
    let (scope, merchant, account) = (&binding["scope"], &binding["merchant"], &binding["account"]);
    let (action, generation) = (&saga.action, &binding["generation"]);
    Ok(match &saga.leg {
        None => hash(&(
            "business/v2",
            scope,
            merchant,
            account,
            subject,
            action,
            generation,
        )),
        Some(leg) => hash(&(
            "business/v3",
            scope,
            merchant,
            account,
            subject,
            action,
            leg,
            generation,
        )),
    })
}

/// The identity of a later attempt at the same business. The first one keeps the plain identity.
pub fn attempt(identity: &str, number: u64) -> String {
    if number <= 1 {
        return identity.to_owned();
    }
    hash(&("attempt/v1", identity, number))
}

/// Reversals are new operations, not retries of the original. The provider
/// must verify the original receipt again under its own balance lock.
/// `asked`: the amount a person chose in place of the declared parts.
pub fn inverse(
    original: &Value,
    rule: &TransactionDeclaration,
    index: usize,
    remaining: u64,
    asked: Option<u64>,
    deadline: u64,
) -> Result<Value> {
    let saga = rule.saga.as_ref().ok_or_else(invalid)?;
    let inverse = saga.undo.as_deref().ok_or_else(invalid)?;
    let compensation = rule.compensation.as_ref().ok_or_else(invalid)?;
    let amount = match asked {
        Some(units) if units > remaining => {
            return Err(err("insufficient_capacity", "逆向数量超过剩余可退余额"));
        }
        Some(units) => units,
        None => {
            let part = saga.undo_parts.get(index).copied();
            part.unwrap_or(remaining).min(remaining)
        }
    };
    if amount == 0 {
        return Err(invalid());
    }
    let spec = &original["spec"];
    let mut payload = json!({"action":inverse});
    for key in &compensation.copy_fields {
        payload[key] = spec["payload"][key].clone();
    }
    payload[&compensation.units_field] = json!(amount);
    let key = hash(&(
        "reverse/v2",
        &spec["key"],
        &original["receipt"],
        inverse,
        index,
    ));
    Ok(
        json!({"kind":"plan","spec":{"key":key,"target":rule.target,"currency":rule.currency,
        "units":amount,"reverse":spec["key"],"payload":payload,"max_attempts":rule.max_attempts,
        "result_required":rule.result_required,"expires_at":deadline,"idempotency_until":deadline}}),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    fn contract() -> Value {
        json!({"transactions":{"pay":{
            "target":"gateway","key_namespace":"gateway.v1","currency":"CNY","mode":"compensatable",
            "batch":"independent","payload_schema":{},"max_attempts":2,
            "business_key":{"input_pointer":"/ids","payload_pointer":"/id"},
            "compensation":{"copy_fields":["id"],"payload_schema":{},"units_field":"amount"},
            "saga":{"version":2,"owner":"treasury","depends_on":[],"action":"charge",
                "undo":"refund","failure":"reverse","total_pointer":"/total"}
        }}})
    }
    #[test]
    fn route_changes_preserve_identity_and_forward_facts_must_be_complete() {
        let mut c = contract();
        let mut route =
            json!({"scope":"retail","merchant":"store","account":"wallet","generation":4});
        let before = identity(&route, &declaration(&c, "pay").unwrap(), "sale1").unwrap();
        c["transactions"]["pay"]["target"] = json!("next");
        c["transactions"]["pay"]["key_namespace"] = json!("next.v2");
        route["recipient"] = json!("sink2");
        let revised = declaration(&c, "pay").unwrap();
        assert_eq!(identity(&route, &revised, "sale1").unwrap(), before);
        route["generation"] = json!(5);
        assert_ne!(identity(&route, &revised, "sale1").unwrap(), before);
        let input = json!({"ids":["a","b"],"total":7});
        let fact = |id: &str, amount: u64| json!({"key":id,"payload":{"id":id,"amount":amount,"action":"charge"},"units":amount,"expires_at":42});
        let check = |items: Value| {
            plans(
                &c,
                &input,
                &json!({"operation":"pay","kind":"transaction","items":items}),
                &[],
            )
        };
        assert_eq!(check(json!([fact("a", 3), fact("b", 4)])).unwrap().len(), 2);
        for batch in [
            json!([fact("a", 7)]),
            json!([fact("a", 3), fact("b", 5)]),
            json!([fact("a", 3), fact("x", 4)]),
            json!([fact("a", 3), fact("a", 4)]),
        ] {
            assert!(check(batch).is_err());
        }
    }

    /// Cash and card for the same orders, then a record of each order that was paid.
    fn basket() -> Value {
        let mut c = contract();
        c["transactions"]["pay"]["saga"]["on_refused"] = json!("continue");
        let mut card = c["transactions"]["pay"].clone();
        card["key_namespace"] = json!("gateway.card");
        card["saga"]["leg"] = json!("card");
        card["saga"]["total_pointer"] = json!("/card");
        c["transactions"]["card"] = card;
        let mut note = c["transactions"]["pay"].clone();
        note["key_namespace"] = json!("gateway.note");
        note["saga"] = json!({"version":2,"owner":"sales","depends_on":["pay"],"action":"record",
            "undo":"void","failure":"reverse","total_pointer":"/total"});
        c["transactions"]["note"] = note;
        c
    }

    #[test]
    fn one_action_may_be_declared_per_leg_and_each_has_an_identity_of_its_own() {
        let c = basket();
        validate(&c).unwrap();
        let route = json!({"scope":"retail","merchant":"store","account":"wallet","generation":4});
        let key = |name| identity(&route, &declaration(&c, name).unwrap(), "sale1").unwrap();
        assert_ne!(key("pay"), key("card"));
        assert_eq!(
            key("pay"),
            identity(&route, &declaration(&contract(), "pay").unwrap(), "sale1").unwrap()
        );
        for (field, value) in [
            ("/transactions/card/saga/leg", json!(null)),
            ("/transactions/card/saga/leg", json!(" ")),
            ("/transactions/card/key_namespace", json!("gateway.v1")),
            ("/transactions/pay/saga/business_attempts", json!(0)),
            ("/transactions/pay/batch", json!("single")),
            // An item that already left something at a target cannot be left out.
            ("/transactions/note/saga/on_refused", json!("continue")),
        ] {
            let mut broken = c.clone();
            match field.rsplit_once('/') {
                Some((at, name)) => broken.pointer_mut(at).unwrap()[name] = value,
                None => unreachable!(),
            }
            assert!(validate(&broken).is_err(), "{field}");
        }
    }

    #[test]
    fn a_later_batch_covers_exactly_the_items_that_were_not_refused() {
        let c = basket();
        let input = json!({"ids":["a","b","c"],"total":9,"card":3});
        let fact = |id: &str, units: u64| {
            json!({"key":id,"units":units,"expires_at":42,
            "payload":{"id":id,"amount":units,"action":"record"}})
        };
        let gone = [Refused {
            operation: "pay".into(),
            item: "b".into(),
            units: 4,
        }];
        let check = |items: Value, gone: &[Refused]| {
            let effect = json!({"operation":"note","kind":"transaction","items":items});
            plans(&c, &input, &effect, gone)
                .map(|v| v.len())
                .map_err(|e| e.code)
        };
        assert_eq!(
            check(json!([fact("a", 2), fact("c", 3)]), &gone).unwrap(),
            2
        );
        assert_eq!(
            check(json!([fact("a", 2), fact("b", 4), fact("c", 3)]), &gone).unwrap_err(),
            "incomplete_batch"
        );
        assert_eq!(
            check(json!([fact("a", 5)]), &gone).unwrap_err(),
            "incomplete_batch"
        );
        assert_eq!(
            check(json!([fact("a", 2), fact("c", 4)]), &gone).unwrap_err(),
            "transaction_mismatch"
        );
        assert_eq!(
            check(json!([fact("a", 2), fact("c", 3)]), &[]).unwrap_err(),
            "incomplete_batch"
        );
    }

    #[test]
    fn a_further_attempt_has_an_identity_of_its_own() {
        assert_eq!(attempt("one", 1), "one");
        assert_ne!(attempt("one", 2), "one");
        assert_ne!(attempt("one", 2), attempt("one", 3));
    }

    #[test]
    fn cyclic_ambiguous_or_undeclared_undo_is_not_executable() {
        let mut c = contract();
        validate(&c).unwrap();
        c["transactions"]["other"] = c["transactions"]["pay"].clone();
        assert!(validate(&c).is_err());
        c = contract();
        for predecessor in ["missing", "pay"] {
            c["transactions"]["pay"]["saga"]["depends_on"] = json!([predecessor]);
            assert!(validate(&c).is_err());
        }
        c = contract();
        c["transactions"]["pay"]["saga"]["undo"] = json!("delete");
        assert!(validate(&c).is_err());
        c = contract();
        c["transactions"]["pay"]["mode"] = json!("irreversible");
        assert!(validate(&c).is_err());
    }
}
