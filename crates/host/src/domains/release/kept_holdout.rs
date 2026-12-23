//! The hold-out verdict of one package, kept the moment it is reached. It
//! depends on what the package contains, on the sealed hold-out cases with the
//! signed policy, and on the runner. While none of them changed, a retried or
//! repeated build reads the verdict instead of running the cases again.
use super::*;

/// What a hold-out verdict was reached on.
pub(in crate::domains) fn identity(
    archive: &[u8],
    signed: &Value,
    toolchain: &Value,
) -> Result<String> {
    let plan = &signed["verification"];
    let sealed: Vec<&Value> = plan["cases"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|case| case["kind"] == "holdout")
        .collect();
    Ok(format!(
        "holdout-verdict:{}",
        configuration_hash(&(
            crate::domains::handoff::content::digest(archive)?,
            &plan["service"],
            &plan["version"],
            sealed,
            &plan["quality_policy"],
            toolchain,
        ))
    ))
}

/// The kept verdict, or the one `run` reaches now. A run that judged nothing
/// is an error, and nothing is kept of it.
pub(in crate::domains) fn settle(
    engine: &Engine,
    identity: &str,
    run: impl FnOnce() -> Result<(Value, Option<Value>)>,
) -> Result<(Value, Option<Value>)> {
    if let Some(kept) = engine.store.extension_state_get(NS, identity)? {
        let scenario = &kept.value["scenario"];
        return Ok((
            kept.value["outcome"].clone(),
            (!scenario.is_null()).then(|| scenario.clone()),
        ));
    }
    let (outcome, scenario) = run()?;
    engine.store.extension_state_put(
        NS,
        identity,
        None,
        &json!({"outcome":outcome,"scenario":scenario,"at":now()}),
    )?;
    Ok((outcome, scenario))
}

/// A build whose hold-out missed the policy is not a candidate, so it is kept
/// apart from the `build:` receipts a decision or a recovery reads. It answers
/// every later build of the same delivery in this run, under any execution.
pub(super) fn missed_key(run: &str, identity: &str) -> String {
    format!("missed:{run}:{identity}")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domains::handoff::content;
    use std::cell::Cell;

    fn package(commit: &str, code: &str) -> Vec<u8> {
        let manifest = json!({"id":"demo","source":{"commit":commit}}).to_string();
        content::package(&[(content::MANIFEST, &manifest), ("services/a.mjs", code)])
    }

    /// N7: a build refused for another reason ran the passed hold-out again on
    /// its retry, because the verdict was stored with the finished build only.
    #[test]
    fn a_passed_holdout_is_not_run_again() {
        let scene = dispatch::scene::open();
        let signed = json!({"verification":{"service":"demo.s","version":1,
            "quality_policy":{"min_samples":1},"cases":[{"kind":"positive","input":{"n":0}},
                {"kind":"holdout","input":{"n":1}}]}});
        let tools = json!({"runner_sha256":"a"});
        let runs = Cell::new(0);
        let build = |archive: &[u8], signed: &Value, tools: &Value| {
            let key = identity(archive, signed, tools).unwrap();
            settle(&scene.engine, &key, || {
                runs.set(runs.get() + 1);
                Ok((json!({"passed":true,"cases":1,"run":runs.get()}), None))
            })
            .unwrap()
        };
        let first = build(&package("one", "x"), &signed, &tools);
        // A retry, and a rework that delivered the same content under a new commit.
        assert_eq!(build(&package("one", "x"), &signed, &tools), first);
        assert_eq!(build(&package("two", "x"), &signed, &tools), first);
        // A new public case is no hold-out material.
        let mut public = signed.clone();
        public["verification"]["cases"][0]["input"]["n"] = json!(7);
        assert_eq!(build(&package("one", "x"), &public, &tools), first);
        assert_eq!(runs.get(), 1);
        // Other code, another sealed case, another policy or another runner.
        build(&package("one", "y"), &signed, &tools);
        let mut other = signed.clone();
        other["verification"]["cases"][1]["input"]["n"] = json!(2);
        build(&package("one", "x"), &other, &tools);
        other = signed.clone();
        other["verification"]["quality_policy"]["min_samples"] = json!(2);
        build(&package("one", "x"), &other, &tools);
        build(&package("one", "x"), &signed, &json!({"runner_sha256":"b"}));
        assert_eq!(runs.get(), 5);
    }

    #[test]
    fn a_miss_keeps_its_scenario_and_a_run_that_judged_nothing_keeps_none() {
        let scene = dispatch::scene::open();
        let failed = settle(&scene.engine, "holdout-verdict:a", || {
            Err(err("dependency_unavailable", "识别引擎没有应答"))
        });
        assert!(failed.is_err());
        let missed = || {
            Ok((
                json!({"passed":false}),
                Some(json!({"kind":"holdout_scenario"})),
            ))
        };
        let first = settle(&scene.engine, "holdout-verdict:a", missed).unwrap();
        let again = settle(&scene.engine, "holdout-verdict:a", || unreachable!()).unwrap();
        assert_eq!(first, again);
        assert!(again.1.is_some());
    }
}
