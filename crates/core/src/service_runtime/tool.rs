//! Write tools of agents. The operator defines which resources a tool may change and which fields
//! of the change come from parameters. An agent only fills in parameters, so it can name neither
//! a resource nor a quantity that the definition does not allow.
use super::*;
use serde::Deserialize;
use std::collections::BTreeSet;

pub mod calls;

/// One rollback takes everything back that a request has written, as one group of the ledger.
const GROUP: usize = 256;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Tool {
    #[serde(rename = "kind")]
    _kind: Write,
    #[serde(rename = "description")]
    _description: String,
    /// The schema the agent sees, and the one its parameters are checked with.
    parameters: Value,
    /// Everything this tool may ever touch.
    resources: BTreeSet<String>,
    changes: Vec<Change>,
    /// The parameter in which the agent says why. It is shown, and changes nothing.
    #[serde(default)]
    reason: Option<String>,
    /// How many different calls one round may make.
    max_calls: u64,
}
#[derive(Deserialize)]
enum Write {
    #[serde(rename = "atomic")]
    Atomic,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Change {
    resource: Resource,
    delta: Delta,
}
#[derive(Deserialize)]
#[serde(untagged)]
enum Resource {
    Fixed(String),
    Given(Given),
}
#[derive(Deserialize)]
#[serde(untagged)]
enum Delta {
    Fixed(i64),
    Given(Counted),
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Given {
    parameter: String,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Counted {
    parameter: String,
    /// What one unit of the parameter adds. `-1` takes away.
    #[serde(default = "one")]
    times: i64,
}
fn one() -> i64 {
    1
}

/// What the agent asked for, before anybody looked at a balance.
#[derive(Debug, PartialEq, Eq)]
pub struct Move {
    pub resource: String,
    pub delta: i64,
}

fn wrong(text: impl Into<String>) -> devdesk_domain::Error {
    err("invalid_agent_tool", text.into())
}
fn refused(text: impl Into<String>) -> devdesk_domain::Error {
    err("invalid_tool_parameters", text.into())
}

/// Whether a tool of a deployment changes something.
pub fn writes(value: &Value) -> bool {
    value["kind"] == "atomic"
}

/// What an agent learns about a tool. The schema is the very one its call is checked with.
pub fn described(name: &str, value: &Value) -> Value {
    let none = json!({"type":"object","properties":{},"additionalProperties":false});
    json!({"name":name,"description":value["description"],"writes":writes(value),
        "parameters":if writes(value) {&value["parameters"]} else {&none},
        "reason":value["reason"],"max_calls":value["max_calls"]})
}

/// Refuses a definition that some call could not be carried out with. `inventory`: what the
/// deployment keeps, `usable`: whether the validator of the platform accepts the schema.
pub fn check(value: &Value, inventory: &Value, usable: impl FnOnce(&Value) -> bool) -> Result<()> {
    if value["kind"] == "input" {
        let known = value.as_object().into_iter().flatten();
        for (key, _) in known {
            if !matches!(key.as_str(), "kind" | "description") {
                return Err(wrong(format!(
                    "只读工具不接受 {key}，只能写 kind 和 description"
                )));
            }
        }
        return Ok(());
    }
    if let Some(text) = outdated(value) {
        return Err(wrong(text));
    }
    let tool = Tool::read(value)?;
    let schema = &tool.parameters;
    if schema["type"] != "object"
        || schema["additionalProperties"] != false
        || schema.get("patternProperties").is_some()
        || !schema["properties"].is_object()
    {
        return Err(wrong(
            "parameters 须为 type: object，在 properties 中列出全部参数，并写明 additionalProperties: false",
        ));
    }
    if !usable(schema) {
        return Err(wrong("parameters 不是平台支持的 JSON Schema"));
    }
    for (name, field) in schema["properties"].as_object().into_iter().flatten() {
        let bounded = field["enum"].is_array() || field["maxLength"].is_u64();
        match field["type"].as_str() {
            Some("integer" | "number" | "boolean") => (),
            Some("string") if bounded => (),
            Some("string") => {
                return Err(wrong(format!("参数 {name} 是文本，须写 maxLength 或 enum")));
            }
            _ => {
                return Err(wrong(format!(
                    "参数 {name} 的 type 须为 string、integer、number 或 boolean"
                )));
            }
        }
    }
    tool.sound(inventory)
}

/// The form of a definition before tools took parameters.
fn outdated(value: &Value) -> Option<String> {
    let fixed = value["changes"]
        .as_array()
        .into_iter()
        .flatten()
        .any(|change| change.get("expected").is_some());
    (fixed || value.get("parameters").is_none()).then(|| {
        "固定模板已停用：期望修订由服务器读取，不再写在配置里。请删除 changes 中的 expected，\
         写明 description、parameters（参数的 JSON Schema，没有参数时 properties 为空）、\
         resources（允许改动的资源）、changes 和 max_calls，例如 \
         {\"resource\":\"intake\",\"delta\":{\"parameter\":\"count\",\"times\":-1}}"
            .into()
    })
}

impl Tool {
    pub fn read(value: &Value) -> Result<Self> {
        serde_json::from_value(value.clone()).map_err(|error| {
            wrong(format!(
                "{error}。可用字段为 kind、description、parameters、resources、changes、reason、max_calls"
            ))
        })
    }

    pub fn max_calls(&self) -> u64 {
        self.max_calls
    }

    /// Whatever the schema lets pass can be carried out, and touches nothing else.
    fn sound(&self, inventory: &Value) -> Result<()> {
        for resource in &self.resources {
            if !inventory[resource].is_u64() {
                return Err(wrong(format!(
                    "resources 中的 {resource} 不在 agent_inventory 里，或初始数量不是非负整数"
                )));
            }
        }
        if self.changes.is_empty() || self.max_calls == 0 {
            return Err(wrong("changes 至少一项，max_calls 至少为 1"));
        }
        if inventory.as_object().is_some_and(|all| all.len() > GROUP) {
            return Err(wrong(format!("agent_inventory 最多 {GROUP} 项资源")));
        }
        let mut fixed = BTreeSet::new();
        for change in &self.changes {
            match &change.resource {
                Resource::Fixed(name) => {
                    self.allowed(name)?;
                    if !fixed.insert(name) {
                        return Err(wrong(format!("changes 两次改动 {name}")));
                    }
                }
                Resource::Given(from) => {
                    let names = self.mapped(&from.parameter, "string")?["enum"]
                        .as_array()
                        .filter(|names| !names.is_empty())
                        .ok_or_else(|| {
                            wrong(format!(
                                "参数 {} 指定资源，须用 enum 列出全部取值",
                                from.parameter
                            ))
                        })?;
                    for name in names {
                        self.allowed(name.as_str().unwrap_or_default())?;
                    }
                }
            }
            if let Delta::Given(from) = &change.delta {
                self.countable(from)?;
            }
        }
        if let Some(name) = &self.reason {
            self.field(name, "string")?;
        }
        Ok(())
    }

    fn allowed(&self, resource: &str) -> Result<()> {
        if self.resources.contains(resource) {
            return Ok(());
        }
        Err(wrong(format!("changes 会改动 resources 之外的 {resource}")))
    }

    fn field(&self, name: &str, kind: &str) -> Result<&Value> {
        let field = &self.parameters["properties"][name];
        if field["type"] == kind {
            return Ok(field);
        }
        Err(wrong(format!(
            "引用的参数 {name} 不存在，或 type 不是 {kind}"
        )))
    }

    /// A change cannot be made from something the agent may leave out.
    fn mapped(&self, name: &str, kind: &str) -> Result<&Value> {
        let field = self.field(name, kind)?;
        let required = self.parameters["required"].as_array();
        if required.is_some_and(|names| names.iter().any(|n| n == name)) {
            return Ok(field);
        }
        Err(wrong(format!("changes 使用的参数 {name} 须列入 required")))
    }

    fn countable(&self, from: &Counted) -> Result<()> {
        let name = &from.parameter;
        let field = self.mapped(name, "integer")?;
        let limits = [&field["minimum"], &field["maximum"]].map(Value::as_i64);
        let [Some(least), Some(most)] = limits else {
            return Err(wrong(format!(
                "参数 {name} 决定数量，须写明整数 minimum 和 maximum"
            )));
        };
        let within = |n: i64| n.checked_mul(from.times).is_some();
        if least > most || from.times == 0 || !within(least) || !within(most) {
            return Err(wrong(format!(
                "参数 {name} 的 minimum、maximum 与 times 得不出有效的数量"
            )));
        }
        Ok(())
    }

    /// `valid`: the validator of the platform, asked with the schema the agent has seen.
    pub fn moves(
        &self,
        parameters: &Value,
        valid: impl FnOnce(&Value, &Value) -> Result<()>,
    ) -> Result<Vec<Move>> {
        valid(&self.parameters, parameters).map_err(|e| refused(e.message))?;
        let mut seen = BTreeSet::new();
        self.changes
            .iter()
            .map(|change| {
                let resource = match &change.resource {
                    Resource::Fixed(name) => name,
                    Resource::Given(from) => parameters[&from.parameter]
                        .as_str()
                        .ok_or_else(|| refused(format!("$.{} 须为文本", from.parameter)))?,
                };
                let delta = match &change.delta {
                    Delta::Fixed(delta) => *delta,
                    Delta::Given(from) => parameters[&from.parameter]
                        .as_i64()
                        .and_then(|n| n.checked_mul(from.times))
                        .ok_or_else(|| {
                            refused(format!("$.{} 须写成不带小数点的整数", from.parameter))
                        })?,
                };
                if !self.resources.contains(resource) {
                    return Err(refused(format!("这个工具不能改动 {resource}")));
                }
                if !seen.insert(resource.to_owned()) {
                    return Err(refused(format!("一次调用不能两次改动 {resource}")));
                }
                Ok(Move {
                    resource: resource.to_owned(),
                    delta,
                })
            })
            .collect()
    }

    fn stated<'a>(&self, parameters: &'a Value) -> &'a Value {
        self.reason
            .as_ref()
            .map_or(&Value::Null, |name| &parameters[name])
    }

    /// Everything the effect depends on. How an agent words its reason makes no other call of it.
    fn essence(&self, parameters: &Value) -> Value {
        let mut rest = parameters.clone();
        if let (Some(fields), Some(name)) = (rest.as_object_mut(), &self.reason) {
            fields.remove(name);
        }
        rest
    }
}

#[cfg(test)]
mod tests;
