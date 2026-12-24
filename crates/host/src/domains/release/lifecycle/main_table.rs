//! S20. A result with several lists of records says which one is the table a
//! person reads. The page and the trial runner measure that one; without a
//! name both have to infer it from each delivered result.
use super::*;
use crate::domains::release::rules::Rule;

/// The lists of records a result declares, by the page's own definition.
fn lists(schema: &Value) -> Vec<(&str, &Value)> {
    schema["properties"]
        .as_object()
        .into_iter()
        .flatten()
        .filter(|(_, declared)| {
            declared["type"] == "array" && declared["items"]["type"] == "object"
        })
        .map(|(name, declared)| (name.as_str(), &declared["items"]["properties"]))
        .collect()
}

pub(super) fn issues(h1: &Value) -> Vec<String> {
    let service = &h1["contract"]["service_schema"];
    let named = &service["ui"]["result"];
    let lists = lists(&service["output_schema"]);
    let marks = named["confidence"].as_str().or_else(|| {
        lists
            .iter()
            .find(|(_, items)| {
                ["row", "field", "confidence"]
                    .iter()
                    .all(|key| items.get(key).is_some())
            })
            .map(|(name, _)| *name)
    });
    let tables: Vec<&str> = lists
        .iter()
        .map(|(name, _)| *name)
        .filter(|name| Some(*name) != marks)
        .collect();
    let detail = match named["table"].as_str() {
        Some(table) if tables.contains(&table) => return Vec::new(),
        Some(table) => format!("ui.result.table 写的 {table} 不是 output_schema 里的结果清单"),
        None if tables.len() < 2 => return Vec::new(),
        None => "output_schema 有多个结果清单，没有写明哪一个是主表".to_owned(),
    };
    vec![Rule::S20.issue(format!(
        "{detail}。在 service_schema.ui.result.table 写其中一个：{}",
        tables.join("、")
    ))]
}

#[cfg(test)]
mod tests {
    use super::*;
    use devdesk_domain::StepDefinition;

    fn design(ui: Value) -> Value {
        let list = |names: &[&str]| {
            let fields: serde_json::Map<_, _> =
                names.iter().map(|n| ((*n).to_owned(), json!({}))).collect();
            json!({"type":"array","items":{"type":"object","properties":fields}})
        };
        json!({"contract":{"service_schema":{"ui":ui,"output_schema":{"properties":{
            "attachments":list(&["name"]),"readings":list(&["row","values"]),
            "marks":list(&["row","field","confidence"]),"state":{"type":"string"}}}}}})
    }

    #[test]
    fn a_contract_with_two_lists_must_name_its_table() {
        let refused = issues(&design(Value::Null));
        assert_eq!(refused.len(), 1);
        assert!(refused[0].starts_with("[S20]") && refused[0].contains("attachments、readings"));
        assert!(
            !refused[0].contains("marks"),
            "the confidence list is no table"
        );
        assert!(issues(&design(json!({"result":{"table":"readings"}}))).is_empty());
        for wrong in ["marks", "state", "rows"] {
            let told = issues(&design(json!({"result":{"table":wrong}})));
            assert!(told[0].contains(wrong), "{told:?}");
        }
        // One list beside the confidence list needs no name.
        let mut single = design(Value::Null);
        let fields = &mut single["contract"]["service_schema"]["output_schema"]["properties"];
        fields.as_object_mut().unwrap().remove("attachments");
        assert!(issues(&single).is_empty());
        assert!(issues(&json!({"contract":{}})).is_empty());
    }

    /// A plan that asks for the table is one whose design types can name it.
    #[test]
    fn the_shipped_plan_asks_for_the_table_its_designs_can_name() {
        macro_rules! shipped {
            ($file:literal) => {
                serde_json::from_str::<Value>(include_str!(concat!(
                    "../../../../../../plugins/domain-onboarding/catalog/",
                    $file
                )))
                .unwrap()
            };
        }
        let steps = |workflow: Value| -> Vec<StepDefinition> {
            serde_json::from_value(workflow["data"]["steps"].clone()).unwrap()
        };
        let asks = |steps: &[StepDefinition]| definition_check::selected(steps, "result-table");
        let current = steps(shipped!("workflow/onboarding-v19.json"));
        assert!(asks(&current));
        // A plan frozen before the table was asked for lacks only this word.
        let mut earlier = current.clone();
        for tag in earlier.iter_mut().flat_map(|step| &mut step.tags) {
            *tag = tag.replace(",result-table", "");
        }
        assert!(!asks(&earlier));
        for (step, delivery) in [
            (
                "outline",
                shipped!("delivery_type/onboarding_outline-v7.json"),
            ),
            (
                "definition",
                shipped!("delivery_type/onboarding_definition-v7.json"),
            ),
        ] {
            let used = current.iter().find(|s| s.key == step).unwrap();
            let used = serde_json::to_value(&used.outputs).unwrap();
            let named = format!(
                "domain-onboarding.onboarding_{step}:{}",
                delivery["revision"]
            );
            assert_eq!(used["result"]["delivery_ref"], named);
            let contract = &delivery["data"]["content_schema"]["properties"]["contract"];
            let ui = &contract["properties"]["service_schema"]["properties"]["ui"];
            assert_eq!(
                ui["properties"]["result"]["properties"]["table"]["type"],
                "string"
            );
        }
    }
}
