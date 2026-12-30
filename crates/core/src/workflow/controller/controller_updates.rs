//! A new Host build may handle what the last one could not. No workflow event says so, so a
//! manager that stopped or waits at a failed or unresolved step, or with every step done, is woken once for
//! each new build.
use crate::{
    platform_facts::{one, restored},
    workflow_commits::WorkflowCommit,
    *,
};
use std::sync::OnceLock;

/// The build a manager last saw. Kept across waits.
pub(crate) const SEEN: &str = "host_build";
/// Set until the turn this wake-up starts.
const UPDATED: &str = "host_updated";

static HOST: OnceLock<(String, u64)> = OnceLock::new();

/// Names the running program. Called once, before any project opens.
pub fn set_host_build(build: String) {
    HOST.get_or_init(|| (build, now()));
}

/// When this Host started, or `None` where nothing named it.
pub fn host_started() -> Option<u64> {
    HOST.get().map(|(_, at)| *at)
}

/// Whether something ended under an earlier run of the Host. Its refusal was
/// that program's verdict, and this one may judge the same facts differently.
pub(crate) fn before_this_host(ended: Option<u64>) -> bool {
    ended
        .zip(host_started())
        .is_some_and(|(ended, started)| ended < started)
}

/// The running program, or `None` where nothing named it.
pub(crate) fn host_build() -> Option<&'static str> {
    HOST.get().map(|(build, _)| build.as_str())
}

/// A manager that registers a wait has seen what this build offers.
pub(crate) fn seen(checkpoint: &mut Value) {
    if let Some((build, _)) = HOST.get() {
        checkpoint[SEEN] = json!(build);
    }
}

/// What the woken manager is told.
pub(crate) fn notice(checkpoint: &Value) -> Option<Value> {
    checkpoint[UPDATED].is_string().then(|| {
        json!({"instruction":"平台已更新，上次停下的地方现在可能可以继续。重新读取 possible_actions 和相关步骤的依据，按新的结论处理，不沿用上次停下的判断。仍然无法继续时再写明原因"})
    })
}

impl Engine {
    pub fn wake_managers_after_update(&self) -> Result<()> {
        let Some((build, _)) = HOST.get() else {
            return Ok(());
        };
        self.wake_managers_for(build)
    }

    #[doc(hidden)]
    pub fn wake_managers_for(&self, build: &str) -> Result<()> {
        let stuck = one(self.store.as_ref(), "stuck_managers", build)?;
        for id in stuck.value.iter().filter_map(Value::as_array).flatten() {
            let Some(id) = id.as_str() else { continue };
            let selected = one(self.store.as_ref(), "governance", id)?;
            let row = restored(self, &selected)?;
            let mut controller: WorkflowController = row.decode()?;
            if !controller.checkpoint.is_object() {
                controller.checkpoint = json!({});
            }
            controller.checkpoint[SEEN] = json!(build);
            controller.checkpoint[UPDATED] = json!(build);
            controller.wait_deadline = Some(now());
            let command = Command {
                command_id: format!("controller-host-update:{id}:{}", selected.revision),
                target: Some(id.to_owned()),
                expected_revision: Some(selected.revision),
                payload: json!({"epoch":controller.epoch}),
            };
            let context = InvocationContext::workflow(
                WorkflowActor::Coordinator {
                    source_id: id.to_owned(),
                },
                Some(controller.project_id.clone()),
            );
            let mut commit =
                WorkflowCommit::new(self, "runtime.controller.host_update", &command, &context)?;
            commit.replace_record(&selected, row, json!(controller))?;
            commit.finish(&configuration_hash(&command), json!({"id":id}))?;
        }
        Ok(())
    }
}
