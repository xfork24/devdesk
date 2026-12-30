//! S20. The page and the trial runner read a result by the field names in
//! `ui.result`. With several lists of records it says which one is the table a
//! person reads, and a confidence list it names is one the result has.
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
    let mut found = Vec::new();
    let marks = named["confidence"].as_str().filter(|name| {
        let known = lists.iter().any(|(list, _)| list == name);
        if !known {
            found.push(Rule::S20.issue(format!(
                "ui.result.confidence 写的“{name}”不是 output_schema 里的列表字段。\
                 这里只写逐格置信度列表的字段名，说明文字写在 ui.result.labels，没有置信度列表就不写"
            )));
        }
        known
    });
    let marks = marks.or_else(|| {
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
        Some(table) if tables.contains(&table) => None,
        Some(table) => Some(format!(
            "ui.result.table 写的 {table} 不是 output_schema 里的结果清单"
        )),
        None if tables.len() < 2 => None,
        None => Some("output_schema 有多个结果清单，没有写明哪一个是主表".to_owned()),
    };
    found.extend(detail.map(|detail| {
        Rule::S20.issue(format!(
            "{detail}。在 service_schema.ui.result.table 写其中一个：{}",
            tables.join("、")
        ))
    }));
    found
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

    /// The signed name was a sentence. Nothing matched it, so a hold-out run compared no cell.
    #[test]
    fn a_named_confidence_list_is_one_the_result_has() {
        let named = |name: &str| json!({"result":{"table":"readings","confidence":name}});
        assert!(issues(&design(named("marks"))).is_empty());
        for wrong in ["逐格置信度（仅识别字段）", "state"] {
            let told = issues(&design(named(wrong)));
            assert_eq!(told.len(), 1, "{told:?}");
            assert!(told[0].starts_with("[S20]") && told[0].contains(wrong));
        }
    }

    /// A plan that asks for the table is one whose design types can name it.
    #[test]
    fn the_shipped_plan_asks_for_the_table_its_designs_can_name() {
        use crate::domains::release::shipped;
        let steps = |workflow: Value| -> Vec<StepDefinition> {
            serde_json::from_value(workflow["data"]["steps"].clone()).unwrap()
        };
        let asks = |steps: &[StepDefinition]| definition_check::selected(steps, "result-table");
        let current = steps(shipped::onboarding());
        assert!(asks(&current));
        // A plan frozen before the table was asked for lacks only this word.
        let mut earlier = current.clone();
        for tag in earlier.iter_mut().flat_map(|step| &mut step.tags) {
            *tag = tag.replace(",result-table", "");
        }
        assert!(!asks(&earlier));
        for step in ["outline", "definition"] {
            let used = current.iter().find(|s| s.key == step).unwrap();
            let used = serde_json::to_value(&used.outputs).unwrap();
            let named = used["result"]["delivery_ref"].as_str().unwrap();
            let delivery = shipped::source("domain-onboarding", "delivery_type", named);
            let contract = &delivery["data"]["content_schema"]["properties"]["contract"];
            let ui = &contract["properties"]["service_schema"]["properties"]["ui"];
            assert_eq!(
                ui["properties"]["result"]["properties"]["table"]["type"],
                "string"
            );
        }
    }
}
