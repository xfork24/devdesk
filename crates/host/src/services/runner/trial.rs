//! What the disposable Host of a package trial lets its owner do to its own requests: stop one
//! at a named moment, or let one kind of step fail, so that a cancellation or an outage is tried
//! at an exact point instead of by a race.
//!
//! The trial runner of the SDK starts that Host and names a control file in the Host's scratch
//! directory through `DEVDESK_ISOLATED_TRIAL`. No request, package or RPC reaches it, and a Host
//! without the variable never looks. The file is `{"hold":"write"|"delivery","fail":"file"|"recognize"}`.
//! A request that is held is named in `<file>.held`.
use super::*;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

static CONTROL: LazyLock<Option<PathBuf>> =
    LazyLock::new(|| std::env::var_os("DEVDESK_ISOLATED_TRIAL").map(PathBuf::from));

/// What the runner asks for right now. An absent file asks for nothing.
fn asked(control: &Path) -> Value {
    std::fs::read(control)
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default()
}

/// The moments this effect stands for: the first business write, the delivery, or both when the
/// writes are handed over with the completion.
fn moments(contract: &Value, effect: &Value) -> &'static [&'static str] {
    match effect["kind"].as_str().unwrap_or_default() {
        "complete"
            if effect["state"]
                .as_array()
                .is_some_and(|all| !all.is_empty()) =>
        {
            &["write", "delivery"]
        }
        "complete" => &["delivery"],
        "transaction" | "workflow" => &["write"],
        "business" => {
            let name = effect["operation"].as_str().unwrap_or_default();
            match contract["operations"][name]["effect"].as_str() {
                Some("intake" | "start" | "track" | "state_put") => &["write"],
                _ => &[],
            }
        }
        _ => &[],
    }
}

/// Waits before the effect is begun for as long as the runner holds this moment. A request
/// that is cancelled meanwhile is let go, and finds out itself that it may not go on.
pub(super) fn hold(port: &Local<'_>, r: &Value, effect: &Value) {
    let Some(control) = CONTROL.as_deref() else {
        return;
    };
    for moment in moments(&r["contract"], effect) {
        wait(control, &r["id"], moment, || port.stopped());
    }
}

fn wait(control: &Path, id: &Value, moment: &str, stopped: impl Fn() -> bool) {
    let mut named = false;
    while asked(control)["hold"] == moment && !stopped() {
        if !named {
            let mut held = control.as_os_str().to_owned();
            held.push(".held");
            named =
                std::fs::write(held, json!({"request_id":id,"moment":moment}).to_string()).is_ok();
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// The error a step that stores a file, or reads one with an engine, meets while the runner
/// takes that dependency away. The codes are the ones of the real outages.
pub(super) fn outage(effect: &Value) -> Result<()> {
    CONTROL
        .as_deref()
        .map_or(Ok(()), |control| failing(&asked(control), effect))
}

fn failing(asked: &Value, effect: &Value) -> Result<()> {
    let operation = effect["operation"].as_str().unwrap_or_default();
    let stores = effect["kind"] == "file"
        || crate::material_processor::material_operations::operation(operation)["produces"]
            .is_string();
    match asked["fail"].as_str() {
        Some("file") if stores => {
            Err(err("storage", "隔离试装：文件无法保存").technical_not_applied())
        }
        Some("recognize") if operation == "recognize" => Err(err(
            "dependency_unavailable",
            "识别引擎没有返回结果：隔离试装停用了引擎",
        )
        .technical_not_applied()),
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use kernel::failure::{Class, class};

    #[test]
    fn a_host_that_is_no_trial_has_no_control_file() {
        assert!(CONTROL.is_none());
        outage(&json!({"kind":"file","name":"a.txt","content":"a"})).unwrap();
    }

    #[test]
    fn only_a_business_write_and_the_delivery_are_moments() {
        let contract = json!({"operations":{"load":{"effect":"state_get"},"save":{"effect":"state_put"},
            "check":{"effect":"status","target":"domain.preflight"}}});
        let at = |effect: Value| moments(&contract, &effect);
        let business = |name: &str| json!({"kind":"business","operation":name});
        assert_eq!(at(business("save")), ["write"]);
        assert!(at(business("load")).is_empty());
        assert!(at(business("check")).is_empty());
        assert_eq!(at(json!({"kind":"transaction"})), ["write"]);
        assert_eq!(at(json!({"kind":"complete"})), ["delivery"]);
        assert!(at(json!({"kind":"material","operation":"sheet_write"})).is_empty());
        let together = json!({"kind":"complete","state":[{"operation":"save"}]});
        assert_eq!(at(together), ["write", "delivery"]);
    }

    #[test]
    fn a_missing_dependency_is_told_like_the_real_outage() {
        let sheet = json!({"kind":"material","operation":"sheet_write"});
        let text = json!({"kind":"file","name":"a.txt"});
        let reading = json!({"kind":"material","operation":"recognize"});
        for effect in [&sheet, &text] {
            let error = failing(&json!({"fail":"file"}), effect).unwrap_err();
            assert_eq!(class(&error), Class::Store);
            failing(&json!({"fail":"recognize"}), effect).unwrap();
        }
        let error = failing(&json!({"fail":"recognize"}), &reading).unwrap_err();
        assert_eq!(class(&error), Class::Unavailable);
        failing(&json!({"fail":"file"}), &reading).unwrap();
        failing(&Value::Null, &sheet).unwrap();
    }

    #[test]
    fn a_held_request_is_named_and_goes_on_when_released_or_stopped() {
        let dir = tempfile::tempdir().unwrap();
        let control = dir.path().join("trial.json");
        let id = json!("r1");
        // Nothing is asked for: no wait and no name.
        wait(&control, &id, "write", || false);
        assert!(!dir.path().join("trial.json.held").exists());
        std::fs::write(&control, r#"{"hold":"write"}"#).unwrap();
        wait(&control, &id, "delivery", || {
            panic!("another moment is not held")
        });
        let released = std::thread::scope(|scope| {
            let held = scope.spawn(|| wait(&control, &id, "write", || false));
            while !dir.path().join("trial.json.held").exists() {
                std::thread::sleep(Duration::from_millis(5));
            }
            let waited = !held.is_finished();
            std::fs::write(&control, "{}").unwrap();
            held.join().unwrap();
            waited
        });
        assert!(released);
        let named: Value =
            serde_json::from_slice(&std::fs::read(dir.path().join("trial.json.held")).unwrap())
                .unwrap();
        assert_eq!(named, json!({"request_id":"r1","moment":"write"}));
        std::fs::write(&control, r#"{"hold":"write"}"#).unwrap();
        wait(&control, &id, "write", || true);
    }
}
