//! What a service hands to a person or delivers, checked before it is stored.
//!
//! A result is validated against the signed `output_schema`. The cells a
//! confirmation page draws are validated by the same validator, against the
//! same signed region: a picture shows its regions while a person confirms
//! them, not only after the delivery.
use super::*;
use std::sync::LazyLock;

/// A region the platform page can draw: shares of the picture's width and
/// height. It applies where the signed output names no region of its own.
static REGION: LazyLock<Value> = LazyLock::new(|| {
    let side = json!({"type":"number","minimum":0,"maximum":1});
    json!({"type":"object","required":["x","y","w","h"],
        "properties":{"x":side,"y":side,"w":side,"h":side}})
});

/// The lists of a result that hold one entry per recognised value: the name of
/// each and the fields of its entries.
pub(crate) fn value_lists(output: &Value) -> Vec<(&str, &Value)> {
    output["properties"]
        .as_object()
        .into_iter()
        .flatten()
        .filter_map(|(name, property)| {
            let fields = &property["items"]["properties"];
            (property["type"] == "array"
                && fields.get("confidence").is_some()
                && (fields.get("row").is_some() || fields.get("field").is_some()))
            .then_some((name.as_str(), fields))
        })
        .collect()
}

/// Whether a signed region is one the page can draw: an integer type or an
/// open range signs pixels, which it cannot.
pub(crate) fn drawable(region: &Value) -> bool {
    region["type"] == "object"
        && ["x", "y", "w", "h"].iter().all(|side| {
            let (signed, known) = (&region["properties"][side], &REGION["properties"][side]);
            signed["type"] == known["type"]
                && ["minimum", "maximum"]
                    .iter()
                    .all(|end| signed[end].as_f64() == known[end].as_f64())
        })
}

/// The one check of what a handler returns. The message names the place in the
/// contract, never a value, so it reaches whoever runs the service.
fn checked(what: &str, schema: &Value, value: &Value) -> Result<()> {
    DomainPackages::validate_service(schema, value)
        .map_err(|e| runner::protocol(format!("{what} 不合规：{}", e.message)))
}

pub(super) fn check_result(contract: &Value, result: &Value) -> Result<()> {
    match contract.get("output_schema") {
        Some(schema) => checked("complete 效果的 result", schema, result),
        None => Ok(()),
    }
}

/// The lists of cells the confirmation page reads (service-page.md), each cell
/// with the region the signed output gives a value.
pub(super) fn check_prompt(contract: &Value, data: &Value) -> Result<()> {
    let output = &contract["output_schema"];
    let named = contract["ui"]["result"]["confidence"].as_str();
    let region = value_lists(output)
        .into_iter()
        .filter(|(name, _)| named.is_none_or(|n| n == *name))
        .find_map(|(_, fields)| fields.get("box"))
        .unwrap_or(&REGION);
    let keyed = |name: &str| {
        let cells = data[name].as_array().into_iter().flatten();
        cells.clone().any(|cell| cell["key"].is_string())
    };
    // `cells` is also where all cells go: without a key among them `keys` is meant.
    let pending = contract["ui"]["interaction"]["cells"]
        .as_str()
        .filter(|name| keyed(name) || !data["keys"].is_array())
        .unwrap_or("keys");
    // The page lets a person change exactly the cells of this list, by their key.
    if contract["ui"]["interaction"]["view"] == "records"
        && let Some(at) = data[pending]
            .as_array()
            .into_iter()
            .flatten()
            .position(|cell| !cell["key"].is_string())
    {
        return Err(runner::protocol(format!(
            "契约 ui.interaction.cells 指定 data.{pending} 是待确认格列表，页面只允许修改其中的格，每项须有 key（\"行号:字段\"）和 current。第 {} 项没有 key。只把待确认的格放进 data.{pending}",
            at + 1
        )));
    }
    // A cell without a region is shown without a frame.
    let drawn = |name: &str| -> Vec<Value> {
        data[name]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|cell| !cell["box"].is_null())
            .map(|cell| json!({"box":cell["box"]}))
            .collect()
    };
    let cells = json!({"type":"array","items":{"properties":{"box":region}}});
    let mut schema = json!({"properties":{pending:cells,"cells":cells}});
    if let Some(shared) = output.get("$defs") {
        schema["$defs"] = shared.clone();
    }
    checked(
        "interaction 效果的 data",
        &schema,
        &json!({pending:drawn(pending),"cells":drawn("cells")}),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn contract(region: Value) -> Value {
        json!({"output_schema":{"type":"object","properties":{"marks":{"type":"array","items":{
            "type":"object","properties":{"row":{"type":"integer"},"field":{"type":"string"},
                "confidence":{"type":["number","null"]},"box":region}}}}},
            "ui":{"result":{"confidence":"marks"},"interaction":{"cells":"doubts"}}})
    }

    fn mark(region: &Value) -> Value {
        json!({"row":1,"field":"no","confidence":0.4,"box":region})
    }

    /// The first silent run: a result with pixels was refused, the same pixels
    /// on the confirmation page only left the picture without a frame.
    #[test]
    fn a_confirmation_page_takes_the_regions_a_result_takes_and_no_others() -> Result<()> {
        let dir = tempfile::tempdir().unwrap();
        let w = Workspace::open_with_adapters(dir.path(), crate::test_runtime::adapters())?;
        let mut db = Ledger::open(&w)?;
        let share = json!({"x":0.1,"y":0.2,"w":0.3,"h":0.05});
        let pixels = json!({"x":120,"y":80,"w":640,"h":32});
        let mut request = |region: Value, list: &str, drawn: &Value| {
            let mut r = json!({"id":"r","interaction_mode":"interactive","revision":1,
                "contract":contract(region),"files":[],"decisions":[],"workflows":[]});
            let ask = json!({"kind":"interaction","role":"requester","actions":["confirm"],"schema":{},
                "data":{"rows":[{"no":"A"}],list:[mark(&share),mark(drawn)]}});
            let deliver = json!({"kind":"complete","files":[],"result":{"marks":[mark(drawn)]}});
            db.write(|tx| {
                Ok((
                    runner::interaction(tx, &mut r.clone(), &ask),
                    runner::finish(tx, &mut r, &deliver),
                ))
            })
            .unwrap()
        };
        for list in ["doubts", "cells"] {
            let (asked, delivered) = request(REGION.clone(), list, &share);
            assert!(
                asked.is_ok() && delivered.is_ok(),
                "{asked:?} {delivered:?}"
            );
            let (asked, delivered) = request(REGION.clone(), list, &pixels);
            let (asked, delivered) = (asked.unwrap_err(), delivered.unwrap_err());
            assert_eq!(asked.code, delivered.code);
            for text in [&asked.message, &delivered.message] {
                assert!(
                    text.contains("[].box.") && text.contains("不能大于 1"),
                    "{text}"
                );
                assert!(!text.contains("640"), "{text}");
            }
            assert!(asked.message.contains(list), "{}", asked.message);
        }
        // The signed region decides, also where a custom page draws another shape.
        let list = json!({"type":"array","items":{"type":"number"}});
        let marks = json!({"cells":[mark(&json!([1, 2, 3, 4]))]});
        assert!(check_prompt(&contract(list), &marks).is_ok());
        // Nothing signed: the page still draws shares only.
        assert!(check_prompt(&json!({}), &json!({"keys":[{"key":"1:no","box":pixels}]})).is_err());
        assert!(check_prompt(&json!({}), &json!({"keys":[{"key":"1:no","box":null},"x"]})).is_ok());
        Ok(())
    }

    /// The second silent run: every cell was in the list the contract keeps for the cells to
    /// confirm, so the page let a person change none.
    #[test]
    fn the_cells_to_confirm_are_the_list_the_contract_names() {
        let named = |view: &str| json!({"ui":{"interaction":{"view":view,"cells":"cells"}}});
        let all = json!({"cells":[{"key":"0:no","current":"A"},{"row":0,"field":"at"}],
            "keys":[{"key":"0:no","current":"A"}]});
        let refused = check_prompt(&named("records"), &all).unwrap_err();
        assert!(refused.message.contains("data.cells"), "{refused}");
        // All cells under the name the contract gives, and those to confirm in `keys`.
        let both = json!({"cells":[{"row":0,"field":"no"},{"row":0,"field":"at"}],
            "keys":[{"key":"0:no","current":"A"}]});
        assert!(check_prompt(&named("records"), &both).is_ok());
        assert!(refused.message.contains("第 2 项"), "{refused}");
        assert!(check_prompt(&named("form"), &all).is_ok());
        let pending = json!({"cells":[{"key":"0:no","current":"A"}]});
        assert!(check_prompt(&named("records"), &pending).is_ok());
    }

    #[test]
    fn a_shared_definition_of_the_region_is_followed() {
        let mut signed = contract(json!({"$ref":"#/$defs/region"}));
        signed["output_schema"]["$defs"] = json!({"region":REGION.clone()});
        let ask = |w: f64| {
            check_prompt(
                &signed,
                &json!({"cells":[mark(&json!({"x":0,"y":0,"w":w,"h":1}))]}),
            )
        };
        assert!(ask(1.0).is_ok());
        assert!(ask(12.0).is_err());
    }
}
