//! The Host serves one dataset per process. Only successful startup publishes a profile.
//! Reads of the active limits do not query the configuration store or take a mutex.
use devdesk_core::settings::HostTuning;
use devdesk_domain::{Result, err};
use std::sync::{LazyLock, OnceLock};

static ACTIVE: OnceLock<HostTuning> = OnceLock::new();
static INITIAL: LazyLock<HostTuning> = LazyLock::new(|| {
    let cores = std::thread::available_parallelism().map_or(4, usize::from);
    initial(
        std::env::var("DEVDESK_SERVICE_CONCURRENCY").ok().as_deref(),
        cores,
    )
});

fn initial(configured: Option<&str>, cores: usize) -> HostTuning {
    let defaults = HostTuning::default();
    let slots = configured
        .and_then(|v| v.trim().parse::<usize>().ok())
        .map_or_else(
            || cores.clamp(4, defaults.worker_total),
            |v| v.clamp(1, HostTuning::MAX_SERVICE_SLOTS),
        );
    HostTuning {
        service_slots: slots,
        worker_per_entry: slots.min(defaults.worker_total),
        ..defaults
    }
}

pub fn active() -> &'static HostTuning {
    ACTIVE.get().unwrap_or_else(|| &INITIAL)
}

pub fn activate(saved: Option<HostTuning>) -> Result<()> {
    let profile = saved.unwrap_or(*INITIAL);
    profile.validate()?;
    ACTIVE
        .set(profile)
        .map_err(|_| err("invalid_state", "Host 已加载启动参数"))?;
    crate::connection_pool::apply_startup_limits();
    Ok(())
}

pub fn view(saved: Option<HostTuning>) -> serde_json::Value {
    serde_json::json!({
        "active":active(), "saved":saved.unwrap_or(*INITIAL), "recommended":HostTuning::default(),
        "from_environment":saved.is_none() && std::env::var_os("DEVDESK_SERVICE_CONCURRENCY").is_some()
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn service_admission_and_container_retention_are_separate() {
        assert_eq!(initial(None, 8), HostTuning::default());
        assert_eq!(initial(None, 2).service_slots, 4);
        assert_eq!(initial(Some("2"), 8).worker_per_entry, 2);
        assert_eq!(initial(Some("many"), 8).service_slots, 8);
        assert_eq!(initial(Some("1000"), 8).service_slots, 1000);
        assert_eq!(initial(Some("1000"), 8).worker_per_entry, 24);
    }
}
