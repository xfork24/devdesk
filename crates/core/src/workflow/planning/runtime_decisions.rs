//! Who chose the harness and model a project has saved. A manager may save a project
//! configuration, but it must not pick the model its own run goes on with: that stays the
//! choice of the people who run the project.
use crate::*;
use std::collections::BTreeMap;

/// Names the manager or the platform rule that saved a project configuration. Absent when a
/// person did.
pub(crate) const SAVED_BY: &str = "saved_by";
/// The configuration a person saw when choosing another runtime for one run.
pub(crate) const KEPT: &str = "runtime_kept";

/// What a project configuration selects. Who saved it changes nothing about that.
pub(crate) fn selected(data: &Value) -> Value {
    let mut data = data.clone();
    if let Some(fields) = data.as_object_mut() {
        fields.remove(SAVED_BY);
    }
    data
}

/// Marks the configuration of `project` that no person just saved, and returns it.
pub(crate) fn sign_saved(
    state: &mut ProjectState,
    project: &str,
    actor: &WorkflowActor,
) -> Option<Value> {
    let saver = match actor {
        WorkflowActor::Human => return None,
        WorkflowActor::Controller { controller_id, .. } => json!({"controller_id":controller_id}),
        // A released improvement takes over whatever models it finds.
        rule => json!(rule),
    };
    let row = state
        .governance
        .iter_mut()
        .filter(|row| row.r#type == "project_configuration" && row.definition_id == project)
        .max_by_key(|row| row.version)?;
    row.data[SAVED_BY] = saver;
    row.content_hash = content_digest(&row.refs, &row.data);
    Some(json!(row))
}

/// The harness and model `row` selects for the roles of one run, `agents`, which may be older
/// revisions than the ones the project uses by now. What cannot be resolved counts as written.
fn runtimes(
    state: &ProjectState,
    row: &ConfigurationRecord,
    agents: &BTreeMap<Id, Id>,
) -> BTreeMap<Id, Value> {
    let [selected, bound] =
        ["role_agent_bindings", "role_runtime_bindings"].map(|field| &row.data[field]);
    let parsed = crate::standards::role_runtime_bindings(bound).unwrap_or_default();
    agents
        .iter()
        .filter_map(|(role, frozen)| {
            let key = crate::runtime_targets::saved_key(&row.data, role)?;
            let agent = selected[key].as_str().unwrap_or(frozen);
            let runtime = state
                .resolve_agent_with_runtime(agent, parsed.get(key))
                .map_or_else(
                    |_| json!([agent, bound[key]]),
                    |agent| json!([agent.harness_ref, agent.model_ref]),
                );
            Some((role.clone(), runtime))
        })
        .collect()
}

/// Whether a person chose the runtimes `configuration` selects for a run with `agents`, after the one named by `seen`.
/// Saving again what was already selected decides nothing new, whoever does it: the versions
/// with the same selection are one choice, made by whoever is among those that saved it.
pub(crate) fn chosen_by_a_person(
    state: &ProjectState,
    configuration: &ConfigurationRecord,
    agents: &BTreeMap<Id, Id>,
    seen: Option<&str>,
) -> bool {
    let wanted = runtimes(state, configuration, agents);
    let mut current = Some(configuration);
    let mut person = false;
    while let Some(row) = current.filter(|row| runtimes(state, row, agents) == wanted) {
        if seen == Some(row.id.as_str()) {
            return false;
        }
        person |= row.data[SAVED_BY].is_null();
        current = row
            .supersedes
            .as_deref()
            .and_then(|id| state.configuration(id).ok());
    }
    person
}

#[cfg(test)]
mod tests {
    use super::*;

    fn saved(version: u64, model: &str, manager: bool) -> ConfigurationRecord {
        let mut data = json!({"role_agent_bindings":{"writer":"agent:1"},
            "role_runtime_bindings":{"writer":{"model_ref":model}}});
        if manager {
            data[SAVED_BY] = json!({"controller_id":"manager"});
        }
        let mut row = crate::governance::record(
            "project_configuration",
            "p".into(),
            Scope::project("p"),
            "p".into(),
            version,
            (version > 1).then(|| format!("c{}", version - 1)),
            data,
            true,
        );
        row.id = format!("c{version}");
        row
    }
    fn run() -> BTreeMap<Id, Id> {
        BTreeMap::from([("writer".into(), "agent:1".into())])
    }
    fn chosen(rows: &[(&str, bool)], seen: Option<&str>) -> bool {
        let governance = rows
            .iter()
            .zip(1..)
            .map(|((model, manager), version)| saved(version, model, *manager))
            .collect::<Vec<_>>();
        let state = ProjectState {
            governance: governance.clone().into(),
            ..Default::default()
        };
        chosen_by_a_person(&state, governance.last().unwrap(), &run(), seen)
    }

    #[test]
    fn only_a_person_chooses_the_model() {
        assert!(chosen(&[("a", false)], None));
        assert!(!chosen(&[("a", false), ("b", true)], None));
        // The manager changed something else and left the choice as a person made it.
        assert!(chosen(&[("a", false), ("b", false), ("b", true)], None));
        // A person who saves the page afterwards stands behind what it shows.
        assert!(chosen(&[("a", false), ("b", true), ("b", false)], None));
    }

    #[test]
    fn a_run_on_an_older_role_revision_sees_what_was_chosen_for_it() {
        let saved = |version: u64, older: &str| {
            let mut row = saved(version, "a", false);
            row.data["role_agent_bindings"] = json!({"writer:2":"agent:1","writer:5":"agent:2"});
            row.data["role_runtime_bindings"] = json!({"writer:2":{"model_ref":older}});
            row
        };
        let state = ProjectState {
            governance: vec![saved(1, "a"), saved(2, "b")].into(),
            ..Default::default()
        };
        let chosen = |role: &str| {
            let agents = BTreeMap::from([(role.to_owned(), "agent:1".to_owned())]);
            chosen_by_a_person(&state, &state.governance[1], &agents, Some("c1"))
        };
        assert!(chosen("writer:2"));
        assert!(!chosen("writer:5"), "nothing changed for the newer one");
    }

    #[test]
    fn a_released_improvement_chooses_no_model() {
        let mut state = ProjectState {
            governance: vec![
                saved(1, "a", false),
                saved(2, "b", true),
                saved(3, "b", false),
            ]
            .into(),
            ..Default::default()
        };
        let rule = WorkflowActor::Coordinator {
            source_id: "improvement".into(),
        };
        assert!(sign_saved(&mut state, "p", &WorkflowActor::Human).is_none());
        let signed = sign_saved(&mut state, "p", &rule).unwrap();
        assert!(signed["data"][SAVED_BY].is_object(), "{signed}");
        // What was agreed on before it was saved is still recognised.
        let agreed = saved(3, "b", false).data;
        assert_eq!(selected(&signed["data"]), agreed);
        assert!(!chosen_by_a_person(
            &state,
            &state.governance[2],
            &run(),
            None
        ));
    }

    #[test]
    fn a_choice_for_one_run_holds_until_the_project_is_given_another() {
        assert!(!chosen(&[("a", false), ("b", false)], Some("c2")));
        // Saving the same models again is no new choice.
        assert!(!chosen(
            &[("a", false), ("b", false), ("b", false)],
            Some("c2")
        ));
        assert!(chosen(
            &[("a", false), ("b", false), ("c", false)],
            Some("c2")
        ));
        assert!(!chosen(
            &[("a", false), ("b", false), ("c", true)],
            Some("c2")
        ));
    }
}
