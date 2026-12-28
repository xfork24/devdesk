//! What is wrong with a value under a published schema: every violation with its place and the
//! keyword behind it, but never with the value itself, which may be a secret.
use jsonschema::error::{ValidationError, ValidationErrorKind as Kind};
use serde_json::{Value, json};

/// The steps from the root to a value, names and positions alike.
pub type Place = Vec<String>;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Violation {
    pub place: Place,
    pub keyword: String,
    /// The missing, unknown or badly formed names. They may be secrets if a map uses secrets as
    /// names.
    pub names: Vec<String>,
}

pub struct Report {
    document: Value,
    root: Value,
    validator: jsonschema::Validator,
}
impl Report {
    /// `document`: a published schema whose definitions refer only to each other.
    pub fn new(document: &Value, definition: &str) -> Self {
        let root = json!({"$ref":format!("#/$defs/{definition}")});
        let whole = json!({"$schema":document["$schema"],"$ref":root["$ref"],
            "$defs":document["$defs"]});
        let validator = jsonschema::options()
            .offline()
            .build(&whole)
            .expect("a published schema");
        Self {
            document: document.clone(),
            root,
            validator,
        }
    }
    pub fn violations(&self, value: &Value) -> Vec<Violation> {
        self.validator.iter_errors(value).map(named).collect()
    }
    /// The schema for a place, with what stands beside a `$ref` in front of what it refers to.
    pub fn at(&self, place: &[String]) -> Value {
        place.iter().fold(self.whole(&self.root), |schema, step| {
            let next = [
                &schema["properties"][step.as_str()],
                &schema["additionalProperties"],
                &schema["items"],
            ];
            let next = next.into_iter().find(|part| part.is_object());
            next.map_or(Value::Null, |part| self.whole(part))
        })
    }
    pub fn whole(&self, schema: &Value) -> Value {
        let Some(target) = schema["$ref"].as_str() else {
            return schema.clone();
        };
        let known = target.strip_prefix('#').map(|at| self.document.pointer(at));
        let mut merged = self.whole(known.flatten().unwrap_or(&Value::Null));
        for (key, value) in schema.as_object().into_iter().flatten() {
            if key != "$ref" && merged.is_object() {
                merged[key] = value.clone();
            }
        }
        merged
    }
}

fn named(error: ValidationError<'_>) -> Violation {
    let names = match error.kind() {
        Kind::AdditionalProperties { unexpected } => unexpected.clone(),
        Kind::Required { property } => property.as_str().map(str::to_owned).into_iter().collect(),
        Kind::PropertyNames { error } => {
            let name = error.instance().as_str().map(str::to_owned);
            name.into_iter().collect()
        }
        _ => vec![],
    };
    let steps = error.instance_path().as_str().split('/').skip(1);
    Violation {
        place: steps
            .map(|step| step.replace("~1", "/").replace("~0", "~"))
            .collect(),
        keyword: error.kind().keyword().to_owned(),
        names,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn report() -> Report {
        let document = json!({"$schema":"https://json-schema.org/draft/2020-12/schema","$defs":{
            "Count":{"type":"integer","minimum":1,"description":"a count"},
            "Pair":{"type":"object","additionalProperties":false,"required":["a"],
                "properties":{"a":{"$ref":"#/$defs/Count","description":"the first"},
                    "all":{"type":"object","propertyNames":{"minLength":5},
                        "additionalProperties":{"type":"array","items":{"$ref":"#/$defs/Count"}}}},
                "if":{"not":{"required":["b"]}},"then":{"required":["all"]}}}});
        Report::new(&document, "Pair")
    }

    #[test]
    fn everything_wrong_is_found_at_once() {
        let mut found = report().violations(&json!({"c":1,"all":{"x~/y":[1,0,"s"]}}));
        found.sort_by_key(|one| (one.place.clone(), one.keyword.clone()));
        let found: Vec<_> = found
            .iter()
            .map(|one| {
                (
                    one.place.join("|"),
                    one.keyword.as_str(),
                    one.names.join("|"),
                )
            })
            .collect();
        let expected = [
            ("", "additionalProperties", "c"),
            ("", "required", "a"),
            ("all", "propertyNames", "x~/y"),
            ("all|x~/y|1", "minimum", ""),
            ("all|x~/y|2", "type", ""),
        ];
        assert_eq!(found, expected.map(|(a, b, c)| (a.into(), b, c.into())));
        let found = report().violations(&json!({"a":1}));
        assert_eq!((found.len(), found[0].names[0].as_str()), (1, "all"));
    }

    #[test]
    fn the_schema_of_a_place_joins_a_reference_with_what_stands_beside_it() {
        let report = report();
        let place = |steps: &[&str]| steps.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>();
        let first = report.at(&place(&["a"]));
        assert_eq!(
            (&first["description"], &first["minimum"]),
            (&json!("the first"), &json!(1))
        );
        assert_eq!(
            report.at(&place(&["all", "any", "0"]))["description"],
            "a count"
        );
        assert!(report.at(&place(&["b"])).is_null());
    }
}
