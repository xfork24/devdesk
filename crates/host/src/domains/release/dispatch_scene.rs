//! A real project store with a waiting root whose plan a test replaces in
//! memory by a shipped one. Shared by the dispatch and opinion tests.
use super::*;
use crate::workspace::Workspace;
use devdesk_core::ConfiguredWorkflowInstance;

pub(in crate::domains::release) struct Scene {
    _root: tempfile::TempDir,
    pub w: Arc<Workspace>,
    pub engine: Arc<Engine>,
    pub h: WorkflowHeaderFacts,
    pub template: StepExecution,
}

pub(in crate::domains::release) fn open() -> Scene {
    let root = tempfile::tempdir().unwrap();
    let w = Workspace::open_with_adapters(root.path(), crate::test_runtime::adapters()).unwrap();
    let call = |method: &str, body: Value| w.dispatch(method, body).unwrap();
    let project = call(
        "project.create",
        json!({"project_id":null,"command_id":devdesk_core::id(),"target":null,"payload":{"title":"intake"}}),
    )["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let draft = call(
        "workflow.create",
        json!({"command_id":devdesk_core::id(),"payload":{"name":"root","document":{
            "schema_version":6,"stages":[{"key":"work","name":"Work"}],
            "steps":[{"key":"confirm","name":"Confirm","stage":"work","executor":{"type":"control"},
                "confirmation":"human"}]}}}),
    );
    let workflow = call(
        "workflow.publish",
        json!({"command_id":devdesk_core::id(),"target":draft["id"],
            "expected_revision":draft["revision"],"payload":{}}),
    );
    let started = call(
        "workflow.start",
        json!({"project_id":project,"command_id":devdesk_core::id(),"target":project,
            "expected_revision":1,"payload":{"orchestration":{"mode":"manual"},
            "workflow_ref":workflow["id"],"role_agent_bindings":{}}}),
    );
    let engine = w.project_engine(Some(&project)).unwrap();
    let h = WorkflowHeaderFacts::read(&engine, started["id"].as_str().unwrap()).unwrap();
    let template = h.instance.steps[0].clone();
    Scene {
        _root: root,
        w,
        engine,
        h,
        template,
    }
}

impl Scene {
    pub fn edit(&mut self, change: impl FnOnce(&mut ConfiguredWorkflowInstance)) {
        let mut instance = (*self.h.instance).clone();
        change(&mut instance);
        self.h.instance = Arc::new(instance);
    }

    pub fn plan(&mut self, steps: Vec<StepDefinition>) {
        let template = self.template.clone();
        self.edit(|instance| {
            instance.steps = steps
                .iter()
                .map(|s| {
                    let mut run = template.clone();
                    run.id = format!("run-{}", s.key);
                    run.step.clone_from(&s.key);
                    run.status = StepExecutionStatus::Queued;
                    run
                })
                .collect();
            instance.plan.document.steps = steps;
        });
    }

    pub fn finish(&mut self, keys: &[&str]) {
        self.edit(|instance| {
            for step in &mut instance.steps {
                if keys.contains(&step.step.as_str()) {
                    step.status = StepExecutionStatus::Completed;
                }
            }
        });
    }

    pub fn resources(&self, key: &str) -> WorkflowResources {
        WorkflowResources {
            record: self.h.record.clone(),
            instance: self.h.instance.clone(),
            header: self.h.header.clone(),
            execution: self
                .h
                .instance
                .steps
                .iter()
                .find(|s| s.step == key)
                .unwrap()
                .clone(),
            step: self.h.header.clone(),
            reads: ReadSet::new(vec![]).unwrap(),
        }
    }
}
