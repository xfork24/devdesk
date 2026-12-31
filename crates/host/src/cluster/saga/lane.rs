//! One lane per target, shared by every adapter of the deployment. The target declares how many
//! calls it takes at once and how close together. A target that hangs fills only its own lane.
use super::*;

const LANE: &str = "saga_lane";

/// `capabilities.traffic` of the certificate. By default four calls at once, at any distance.
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Traffic {
    pub(super) concurrency: u64,
    #[serde(default)]
    pub(super) interval_ms: u64,
}

pub(super) fn traffic(cert: &Value) -> Outcome<Traffic> {
    let declared = &cert["capabilities"]["traffic"];
    if declared.is_null() {
        return Ok(Traffic {
            concurrency: 4,
            interval_ms: 0,
        });
    }
    let traffic: Traffic =
        serde_json::from_value(declared.clone()).map_err(|_| "invalid_traffic")?;
    checked(traffic.concurrency > 0, "invalid_traffic")?;
    Ok(traffic)
}

/// The places somebody holds right now.
fn held(lane: &Value, now: u64) -> serde_json::Map<String, Value> {
    let mut calls = lane["calls"].as_object().cloned().unwrap_or_default();
    calls.retain(|_, until| until.as_u64().is_some_and(|until| until > now));
    calls
}

fn full(lane: &Value, traffic: &Traffic, now: u64) -> bool {
    held(lane, now).len() as u64 >= traffic.concurrency
        || lane["next"].as_u64().is_some_and(|next| next > now)
}

/// The targets that take no further call at the moment.
pub(super) fn busy(c: &Cluster, t: &mut Tx) -> Outcome<Vec<String>> {
    let mut names = vec![];
    for (name, route) in c.cfg["saga_targets"].as_object().into_iter().flatten() {
        // A target without a readable certificate gets no call. Its operations say why.
        let Ok(traffic) = wire::certificate(route).and_then(|cert| traffic(&cert)) else {
            continue;
        };
        if full(&t.peek(LANE, name)?, &traffic, t.now) {
            names.push(name.clone());
        }
    }
    Ok(names)
}

/// Takes a place for `call`. `false`: there is none.
pub(super) fn enter(c: &Cluster, t: &mut Tx, target: &str, call: &str) -> Outcome<bool> {
    let cert = wire::certificate(&c.cfg["saga_targets"][target])?;
    let traffic = traffic(&cert)?;
    let lane = t.get(LANE, target)?;
    if full(&lane, &traffic, t.now) {
        return Ok(false);
    }
    let mut calls = held(&lane, t.now);
    // Longer than a call takes from its permit to its answer. An adapter that died gives its
    // places back after this time.
    let until = t.now + c.ttl + wire::patience(&cert)?.as_millis() as u64;
    calls.insert(call.to_owned(), json!(until));
    let next = t.now + traffic.interval_ms;
    t.put(LANE, target, &json!({"calls":calls,"next":next}), None)?;
    Ok(true)
}

pub(super) fn leave(t: &mut Tx, target: &str, call: &str) -> Outcome<()> {
    let mut lane = t.get(LANE, target)?;
    let mut calls = held(&lane, t.now);
    calls.remove(call);
    lane["calls"] = json!(calls);
    t.put(LANE, target, &lane, None)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_lane_is_full_by_number_or_by_distance_and_empties_by_itself() {
        let declared = json!({"capabilities":{"traffic":{"concurrency":2,"interval_ms":50}}});
        let two = traffic(&declared).unwrap();
        let lane = json!({"calls":{"a":100,"b":200},"next":60});
        assert!(full(&lane, &two, 99));
        // The adapter behind the first call is gone.
        assert!(!full(&lane, &two, 100));
        assert!(full(&json!({"calls":{},"next":60}), &two, 59));
        assert!(!full(&Value::Null, &two, 1));
        assert_eq!(traffic(&json!({})).unwrap().concurrency, 4);
        for wrong in [json!({"concurrency":0}), json!({"per_second":4})] {
            let cert = json!({"capabilities":{"traffic":wrong}});
            assert!(traffic(&cert).is_err());
        }
    }
}
