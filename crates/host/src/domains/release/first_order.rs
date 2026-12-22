//! Who places the first order. A person does, unless the run holds a valid
//! silent grant; then the platform's executor does it in their place.
use super::*;

pub(super) fn unattended(engine: &Engine, root: &str) -> Result<bool> {
    Ok(delegate::live(engine, root)?.is_some())
}

/// Moves the first order one step forward when nobody attends the run. Without
/// a grant it only makes sure the executor holds none.
pub(super) fn attend(app: &App, engine: &Engine, root: &str, job: &Value) -> Result<()> {
    let Some(grant) = delegate::live(engine, root)? else {
        let workspace = app.workspace()?;
        return crate::services::pilot_run::close(&workspace, text(job, "release_id")?);
    };
    let project = &WorkflowHeaderFacts::read(engine, root)?.instance.project_id;
    let plan = order(engine, project, &job["candidate"]["plan"])?;
    crate::services::pilot_run::drive(app, job, &plan, &grant["granted_by"])
}

/// The signed plan with the content of the first order's own files, and of
/// nothing else: trial cases and hold-outs never leave the source project.
fn order(engine: &Engine, project: &str, plan: &Value) -> Result<Value> {
    for file in plan["first"]["files"].as_array().into_iter().flatten() {
        let sealed = engine.describe_material(project, text(file, "material_id")?)?;
        require(
            !sealed.purpose.starts_with("holdout:"),
            "首单不能使用留验材料",
        )?;
    }
    let mut own = plan.clone();
    if let Some(object) = own.as_object_mut() {
        object.remove("cases");
    }
    case_files::resolve(engine, project, &own)
}
