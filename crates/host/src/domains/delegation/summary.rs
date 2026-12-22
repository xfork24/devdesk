//! Worklist projection of delegation records. A record freezes the whole signed
//! request with its samples, often megabytes; the page polls every record and
//! reads the exact one only when somebody opens it.
use super::*;
use std::collections::BTreeMap;

const REQUEST_FIELDS: [&str; 3] = ["destination", "entry", "request_key"];
/// What a worklist shows of the work asked for; the rest of the data, however
/// large, is read with the exact record.
const DATA_FIELDS: [&str; 2] = ["title", "initial_requirement"];
const BASIS_FIELDS: [&str; 1] = ["confirmation_id"];

fn pick(value: &Value, fields: &[&str]) -> Value {
    let Some(object) = value.as_object() else {
        return Value::Null;
    };
    fields
        .iter()
        .filter_map(|key| Some(((*key).to_owned(), object.get(*key)?.clone())))
        .collect::<serde_json::Map<_, _>>()
        .into()
}

/// Titles repeat across domains (an onboarding project and the development
/// project it commissions usually share one), so a title alone cannot say who
/// the work went to.
fn peer(workspace: &Workspace, project: &str) -> Result<Value> {
    let title = workspace.global.project(project)?.map(|p| p.title);
    let domain = workspace
        .domain_packages()?
        .project_domain(project)?
        .filter(|domain| !domain.is_empty());
    Ok(json!({"project_id":project,"title":title,"domain_id":domain}))
}

pub(super) fn rows(
    workspace: &Workspace,
    rows: Vec<ExtensionRecord>,
    incoming: bool,
    name_peers: bool,
) -> Result<Vec<Value>> {
    let mut peers = BTreeMap::<String, Value>::new();
    rows.into_iter()
        .map(|row| {
            let other = if incoming {
                row.value["source"].as_str()
            } else {
                row.value["request"]["destination"].as_str()
            };
            let named = match other.filter(|_| name_peers) {
                None => None,
                Some(id) => Some(match peers.get(id) {
                    Some(known) => known.clone(),
                    None => {
                        let found = peer(workspace, id)?;
                        peers.insert(id.to_owned(), found.clone());
                        found
                    }
                }),
            };
            let mut value = row
                .value
                .as_object()
                .ok_or_else(|| err("storage", "委托记录格式无效"))?
                .iter()
                .filter(|(key, _)| !matches!(key.as_str(), "request" | "source_basis"))
                .map(|(key, field)| (key.clone(), field.clone()))
                .collect::<serde_json::Map<_, _>>();
            let mut request = pick(&row.value["request"], &REQUEST_FIELDS);
            if row.value["request"]["data"].is_object() {
                request["data"] = pick(&row.value["request"]["data"], &DATA_FIELDS);
            }
            value.insert("request".into(), request);
            value.insert(
                "source_basis".into(),
                pick(&row.value["source_basis"], &BASIS_FIELDS),
            );
            if let Some(named) = named {
                value.insert("peer".into(), named);
            }
            Ok(json!({"key":row.key,"revision":row.revision,"updated_at":row.updated_at,"value":value}))
        })
        .collect()
}
