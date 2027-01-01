//! Rows a structured deliverable has to list: every item its sources name, each exactly once.
//! A delivery type declares them, so its self-check and its submission refuse the same gaps.
use crate::*;
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RowCoverage {
    /// Where each row states its identifier, such as `/criteria/*/id`. `*` stands for every
    /// member of a list or an object.
    pub rows: String,
    pub covers: Vec<RowSource>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "from", rename_all = "snake_case", deny_unknown_fields)]
pub enum RowSource {
    /// Another part of the same deliverable.
    Value { path: String },
    /// The step's input of this delivery type, named without a revision. Its identifiers are at
    /// `path`, or are the numbered items its text writes as `<prefix>1`, `<prefix>2` and so on.
    Input {
        delivery: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        path: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        prefix: Option<String>,
        /// What to cover when the step has no such input.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        otherwise: Option<Box<RowSource>>,
    },
    /// The rows of the version this step delivered in the round before.
    Previous,
}

/// What a deliverable is checked against.
#[derive(Debug, Default)]
pub struct RowContext<'a> {
    /// The inputs of the step by delivery type, without revision.
    pub inputs: BTreeMap<&'a str, Vec<&'a Value>>,
    pub previous: Option<&'a Value>,
}

fn select<'a>(value: &'a Value, path: &str) -> Vec<&'a Value> {
    path.split('/')
        .skip(1)
        .fold(vec![value], |found, segment| match segment {
            "*" => found
                .into_iter()
                .flat_map(|value| match value {
                    Value::Array(items) => items.iter().collect::<Vec<_>>(),
                    Value::Object(fields) => fields.values().collect(),
                    _ => vec![],
                })
                .collect(),
            key => found
                .into_iter()
                .filter_map(|value| value.pointer(&format!("/{key}")))
                .collect(),
        })
}

fn identifiers<'a>(value: &'a Value, path: &str) -> Vec<&'a str> {
    select(value, path)
        .into_iter()
        .filter_map(Value::as_str)
        .collect()
}

/// `AC-1` and `AC-12` for the prefix `AC-`. `MAC-1` is another word.
fn numbered<'a>(text: &'a str, prefix: &str) -> Vec<&'a str> {
    text.match_indices(prefix)
        .filter(|(start, _)| {
            !text[..*start]
                .chars()
                .next_back()
                .is_some_and(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
        })
        .filter_map(|(start, _)| {
            let digits = start + prefix.len();
            let length = text[digits..]
                .bytes()
                .take_while(u8::is_ascii_digit)
                .count();
            (length > 0).then(|| &text[start..digits + length])
        })
        .collect()
}

fn valid_path(path: &str) -> bool {
    path.starts_with('/') && !path.contains('\0') && !path.ends_with('/')
}

impl RowSource {
    fn validate(&self) -> Result<()> {
        match self {
            Self::Value { path } => require(valid_path(path), "覆盖来源的 path 无效"),
            Self::Input {
                delivery,
                path,
                prefix,
                otherwise,
            } => {
                require(
                    !delivery.trim().is_empty() && !delivery.contains(':'),
                    "覆盖来源的 delivery 写交付类型标识，不带修订号",
                )?;
                require(
                    path.as_deref().is_some_and(valid_path)
                        != prefix.as_ref().is_some_and(|p| !p.trim().is_empty())
                        && path.is_some() != prefix.is_some(),
                    "覆盖来源须在 path 和 prefix 中选填一个",
                )?;
                otherwise.as_ref().map_or(Ok(()), |next| next.validate())
            }
            Self::Previous => Ok(()),
        }
    }

    /// The identifiers to cover, and where they come from in the words of a refusal.
    fn required<'a>(
        &'a self,
        rows: &str,
        value: &'a Value,
        context: &RowContext<'a>,
    ) -> (String, Vec<&'a str>) {
        match self {
            Self::Value { path } => (format!("本交付的 {path}"), identifiers(value, path)),
            Self::Previous => (
                "上一轮的同一份交付".into(),
                context
                    .previous
                    .map_or(vec![], |previous| identifiers(previous, rows)),
            ),
            Self::Input {
                delivery,
                path,
                prefix,
                otherwise,
            } => match (context.inputs.get(delivery.as_str()), otherwise) {
                (None, Some(next)) => next.required(rows, value, context),
                (found, _) => {
                    let found = found.into_iter().flatten().flat_map(|input| {
                        match (path, prefix, input.as_str()) {
                            (Some(path), ..) => identifiers(input, path),
                            (_, Some(prefix), Some(text)) => numbered(text, prefix),
                            _ => vec![],
                        }
                    });
                    (format!("输入 {delivery}"), found.collect())
                }
            },
        }
    }
}

impl RowCoverage {
    pub fn validate(&self) -> Result<()> {
        require(
            valid_path(&self.rows) && !self.covers.is_empty(),
            "覆盖规则需要行编号的路径和至少一个来源",
        )?;
        self.covers.iter().try_for_each(RowSource::validate)
    }

    /// Every gap at once, in the words the author needs to close it.
    pub fn problems<'a>(&'a self, value: &'a Value, context: &RowContext<'a>) -> Vec<String> {
        let mut listed = BTreeMap::new();
        for id in identifiers(value, &self.rows) {
            *listed.entry(id).or_insert(0usize) += 1;
        }
        let repeated = listed
            .iter()
            .filter(|(_, times)| **times > 1)
            .map(|(id, times)| format!("{} 中编号 {id} 出现了 {times} 次，只能有一行", self.rows));
        let missing = self.covers.iter().filter_map(|source| {
            let (origin, required) = source.required(&self.rows, value, context);
            let mut seen = BTreeSet::new();
            let absent: Vec<_> = required
                .into_iter()
                .filter(|id| !listed.contains_key(id) && seen.insert(*id))
                .collect();
            (!absent.is_empty())
                .then(|| format!("{} 缺少 {}（来自{origin}）", self.rows, absent.join("、")))
        });
        repeated.chain(missing).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn rule(value: Value) -> RowCoverage {
        serde_json::from_value(value).unwrap()
    }

    fn review() -> RowCoverage {
        rule(json!({"rows":"/criteria/*/id","covers":[
            {"from":"input","delivery":"team.task","path":"/data/acceptance/*/id",
                "otherwise":{"from":"input","delivery":"team.prd","prefix":"AC-"}},
            {"from":"previous"}]}))
    }

    #[test]
    fn a_report_has_to_list_every_item_its_inputs_name() {
        let rule = review();
        rule.validate().unwrap();
        let report = json!({"criteria":[{"id":"AC-1"},{"id":"R1"}]});
        let prd = json!("- AC-1 第一条\n- AC-2、AC-12 见下。MAC-3 与 AC-* 不是编号。AC-2 重复提及");
        let task = json!({"data":{"acceptance":[{"id":"AC-1"}]}});
        let mut context = RowContext::default();
        assert!(rule.problems(&report, &context).is_empty());
        context.inputs.insert("team.prd", vec![&prd]);
        assert_eq!(
            rule.problems(&report, &context),
            ["/criteria/*/id 缺少 AC-2、AC-12（来自输入 team.prd）"]
        );
        // A task answers for its own items, not for those of the whole document.
        context.inputs.insert("team.task", vec![&task]);
        assert!(rule.problems(&report, &context).is_empty());
    }

    #[test]
    fn a_later_round_keeps_the_rows_of_the_one_before_and_repeats_none() {
        let rule = review();
        let previous = json!({"criteria":[{"id":"AC-1"},{"id":"REQ-2"}]});
        let context = RowContext {
            previous: Some(&previous),
            ..Default::default()
        };
        let report = json!({"criteria":[{"id":"AC-1"},{"id":"AC-1"}]});
        assert_eq!(
            rule.problems(&report, &context),
            [
                "/criteria/*/id 中编号 AC-1 出现了 2 次，只能有一行",
                "/criteria/*/id 缺少 REQ-2（来自上一轮的同一份交付）"
            ]
        );
    }

    #[test]
    fn one_part_of_a_deliverable_can_cover_another() {
        let rule = rule(json!({"rows":"/cases/*/id",
            "covers":[{"from":"value","path":"/coverage/*/cells/*/cases/*"}]}));
        let design = json!({"cases":[{"id":"one"}],"coverage":[
            {"id":"AC-1","cells":{"normal":{"cases":["one"]},"missing":{"cases":["two"]},
                "duplicate":{"cases":[],"note":"不适用"}}}]});
        assert_eq!(
            rule.problems(&design, &RowContext::default()),
            ["/cases/*/id 缺少 two（来自本交付的 /coverage/*/cells/*/cases/*）"]
        );
    }

    #[test]
    fn a_rule_without_rows_or_a_usable_source_is_refused() {
        for broken in [
            json!({"rows":"criteria","covers":[{"from":"previous"}]}),
            json!({"rows":"/criteria/*/id","covers":[]}),
            json!({"rows":"/a","covers":[{"from":"input","delivery":"team.prd:8","prefix":"AC-"}]}),
            json!({"rows":"/a","covers":[{"from":"input","delivery":"team.prd"}]}),
            json!({"rows":"/a","covers":[{"from":"input","delivery":"team.prd","path":"/a","prefix":"AC-"}]}),
        ] {
            assert!(rule(broken.clone()).validate().is_err(), "{broken}");
        }
    }
}
