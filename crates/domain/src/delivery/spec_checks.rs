//! Bounded structural checks and evidence locations. No environment or execution claims.
use crate::*;
use std::collections::BTreeSet;
pub const SPEC_CHECKER_ID: &str = "spec-primitives/v1";
pub const SPEC_VALUE_LIMIT: usize = 8 * 1024 * 1024;
pub const EVIDENCE_QUOTE_INSTRUCTIONS: &str = "Optional. If present, quote must appear verbatim within the selected text (or equal it). For a short quotation, either point at the enclosing section/lines or exact range, or omit quote.";
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum MachineAssertion {
    TaskDag { pointer: String },
    TextLength { min: usize, max: usize },
    RequiredSections { headings: Vec<String> },
    RequiredPointers { pointers: Vec<String> },
}
impl MachineAssertion {
    pub fn validate(&self) -> Result<()> {
        match self {
            Self::TaskDag { pointer } => require(valid_pointer(pointer), "任务图 JSON 路径无效"),
            Self::TextLength { min, max } => require(
                min <= max && *max <= SPEC_VALUE_LIMIT,
                "文字长度检查范围无效",
            ),
            Self::RequiredSections { headings } => require(
                !headings.is_empty()
                    && headings.len() <= 64
                    && headings
                        .iter()
                        .all(|h| !h.trim().is_empty() && h.len() <= 256)
                    && headings.iter().collect::<BTreeSet<_>>().len() == headings.len(),
                "章节检查需要 1—64 个唯一标题",
            ),
            Self::RequiredPointers { pointers } => require(
                !pointers.is_empty()
                    && pointers.len() <= 64
                    && pointers.iter().all(|p| valid_pointer(p))
                    && pointers.iter().collect::<BTreeSet<_>>().len() == pointers.len(),
                "JSON 路径检查无效",
            ),
        }
    }
    pub fn evaluate(&self, value: &Value) -> Result<bool> {
        self.validate()?;
        require(
            serde_json::to_vec(value)
                .map_err(|e| err("invalid_value", e.to_string()))?
                .len()
                <= SPEC_VALUE_LIMIT,
            "规范检查内容超过 8 MiB",
        )?;
        Ok(match self {
            Self::TaskDag { pointer } => value
                .pointer(pointer)
                .and_then(Value::as_array)
                .is_some_and(|items| {
                    let nodes = items
                        .iter()
                        .map(|item| {
                            let key = item["key"].as_str()?.to_owned();
                            let deps =
                                serde_json::from_value::<Vec<String>>(item["dependencies"].clone())
                                    .ok()?;
                            Some((key, deps))
                        })
                        .collect::<Option<Vec<_>>>();
                    !items.is_empty() && nodes.is_some_and(|nodes| valid_dag(&nodes).is_ok())
                }),
            Self::TextLength { min, max } => value.as_str().is_some_and(|s| {
                let n = s.chars().count();
                n >= *min && n <= *max
            }),
            Self::RequiredPointers { pointers } => {
                pointers.iter().all(|p| value.pointer(p).is_some())
            }
            Self::RequiredSections { headings } => value.as_str().is_some_and(|text| {
                // Fenced code examples do not satisfy a document heading requirement.
                let mut fence: Option<(char, usize)> = None;
                let mut actual = BTreeSet::new();
                for raw in text.lines() {
                    let indent = raw.chars().take_while(|c| *c == ' ').count();
                    if indent > 3 || raw.starts_with('\t') {
                        continue;
                    }
                    let line = raw.trim_start();
                    let marker = line.chars().next().filter(|c| *c == '`' || *c == '~');
                    if let Some(marker) = marker {
                        let count = line.chars().take_while(|c| *c == marker).count();
                        if count >= 3 {
                            if let Some((opened, length)) = fence {
                                if marker == opened
                                    && count >= length
                                    && line[count..].trim().is_empty()
                                {
                                    fence = None;
                                }
                            } else {
                                fence = Some((marker, count));
                            }
                            continue;
                        }
                    }
                    if fence.is_some() {
                        continue;
                    }
                    let title = line.trim_start_matches('#');
                    let depth = line.len() - title.len();
                    if (1..=6).contains(&depth) && title.starts_with(' ') {
                        actual.insert(title.trim().trim_end_matches('#').trim().to_owned());
                    }
                }
                headings.iter().all(|heading| actual.contains(heading))
            }),
        })
    }
}
fn valid_pointer(pointer: &str) -> bool {
    pointer.len() <= 1024
        && (pointer.is_empty() || pointer.starts_with('/'))
        && !pointer.contains('\0')
        && pointer
            .as_bytes()
            .windows(2)
            .all(|w| w[0] != b'~' || b"01".contains(&w[1]))
        && !pointer.ends_with('~')
}

fn pointer_segment(key: &str) -> String {
    key.replace('~', "~0").replace('/', "~1")
}

fn json_locator(pointer: &str) -> Value {
    serde_json::json!({"type": "json_pointer", "pointer": pointer})
}

fn nested_locator_hints(object: &serde_json::Map<String, Value>) -> Vec<Value> {
    object
        .iter()
        .take(32)
        .filter(|(key, _)| key.len() <= 255)
        .filter_map(|(key, value)| {
            value
                .as_object()
                .map(|fields| (pointer_segment(key), fields))
        })
        .take(16)
        .flat_map(|(parent, fields)| {
            fields
                .keys()
                .take(8)
                .filter(|key| key.len() <= 255)
                .map(move |key| format!("/{parent}/{}", pointer_segment(key)))
        })
        .filter(|pointer| pointer.len() <= 256 && valid_pointer(pointer))
        .take(24)
        .map(|pointer| json_locator(&pointer))
        .collect()
}

fn missing_evidence_pointer(target: &EvidenceTarget, pointer: &str) -> Error {
    let mut message = format!(
        "证据 JSON 路径不存在：材料 {} 中没有 {pointer:?}。",
        target.source_ref
    );
    // When a top-level reference is missing, show matching fields one level
    // down in this frozen value. A hint never changes the submitted locator.
    if let Some(key) = pointer.strip_prefix('/').filter(|key| !key.contains('/'))
        && let Some(object) = target.value.as_object()
    {
        let key = key.replace("~1", "/").replace("~0", "~");
        let paths = object
            .iter()
            .take(32)
            .filter(|(parent, _)| parent.len() <= 255)
            .filter(|(_, value)| {
                value
                    .as_object()
                    .is_some_and(|fields| fields.contains_key(&key))
            })
            .map(|(parent, _)| format!("/{}/{}", pointer_segment(parent), pointer_segment(&key)))
            .filter(|path| path.len() <= 256 && valid_pointer(path))
            .take(3)
            .map(|path| format!("{path:?}"))
            .collect::<Vec<_>>();
        if !paths.is_empty() {
            message.push_str(&format!("同名字段的实际路径为 {}。", paths.join("、")));
        }
    }
    message.push_str("请按此冻结材料的实际结构核对并重新提交。");
    err("evidence_location", message)
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum EvidenceLocator {
    JsonPointer { pointer: String },
    Lines { start: usize, end: usize },
    Characters { start: usize, end: usize },
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EvidenceLocation {
    pub source_ref: Id,
    pub value_digest: String,
    pub locator: EvidenceLocator,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub quote: Option<String>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EvidenceTarget {
    pub source_ref: Id,
    pub value_digest: String,
    pub value: Value,
}
impl EvidenceTarget {
    /// Bounded locator hints for the exact frozen value, without repeating its body.
    pub fn location_guidance(&self) -> Value {
        let mut result = serde_json::json!({
            "source_ref": self.source_ref,
            "value_digest": self.value_digest,
            "root_locator": json_locator("")
        });
        if let Some(text) = self.value.as_str() {
            let line_count = text.lines().count();
            let headings: Vec<_> = text
                .lines()
                .enumerate()
                .filter_map(|(index, line)| {
                    let line = line.trim_start();
                    let level = line.bytes().take_while(|c| *c == b'#').count();
                    ((1..=6).contains(&level) && line.as_bytes().get(level) == Some(&b' '))
                        .then_some((index + 1, line))
                })
                .take(9)
                .collect();
            result["line_count"] = serde_json::json!(line_count);
            result["character_count"] = serde_json::json!(text.chars().count());
            result["sections"] = serde_json::json!(headings.iter().take(8).enumerate().map(|(index, (start, heading))| {
                serde_json::json!({
                    "heading": heading.chars().take(80).collect::<String>(),
                    "locator": {"type":"lines","start":start,"end":headings.get(index + 1).map_or(line_count, |(next, _)| next - 1)}
                })
            }).collect::<Vec<_>>());
            result["sections_truncated"] = serde_json::json!(headings.len() > 8);
        } else if let Some(object) = self.value.as_object() {
            result["top_level_locators"] = serde_json::json!(
                object
                    .keys()
                    .take(16)
                    .map(|key| { json_locator(&format!("/{}", pointer_segment(key))) })
                    .collect::<Vec<_>>()
            );
            let nested = nested_locator_hints(object);
            if !nested.is_empty() {
                result["nested_locators"] = serde_json::json!(nested);
            }
        }
        result
    }
}
impl EvidenceLocation {
    /// The same bounded primitive shape must be visible to producers before admission.
    pub fn json_schema() -> Value {
        serde_json::json!({"type":"object","required":["source_ref","value_digest","locator"],"additionalProperties":false,
        "properties":{"source_ref":{"type":"string","minLength":1},"value_digest":{"type":"string","pattern":"^[0-9a-f]{64}$"},"quote":{"type":"string","maxLength":4096,"description":EVIDENCE_QUOTE_INSTRUCTIONS},
            "locator":{"oneOf":[
                {"type":"object","required":["type","pointer"],"properties":{"type":{"const":"json_pointer"},"pointer":{"type":"string","maxLength":1024}},"additionalProperties":false},
                {"type":"object","required":["type","start","end"],"properties":{"type":{"const":"lines"},"start":{"type":"integer","minimum":1},"end":{"type":"integer","minimum":1}},"additionalProperties":false},
                {"type":"object","required":["type","start","end"],"properties":{"type":{"const":"characters"},"start":{"type":"integer","minimum":0},"end":{"type":"integer","minimum":1}},"additionalProperties":false}
            ]}}})
    }
    pub fn verify<'a>(&self, authorized: &'a [EvidenceTarget]) -> Result<&'a EvidenceTarget> {
        let target = authorized
            .iter()
            .find(|t| t.source_ref == self.source_ref && t.value_digest == self.value_digest)
            .ok_or_else(|| {
                if authorized.iter().any(|t| t.source_ref == self.source_ref) {
                    err("evidence_scope", "value_digest 与本轮冻结输入不符，请从同一 input_sources 项逐字复制 evidence_source_ref 和 value_digest")
                } else {
                    err("evidence_scope", "source_ref 不属于本轮冻结输入。仅使用 input_sources 中的 evidence_source_ref，工具可读的回执不能代替冻结输入。请按对应的 location_guidance 重新定位")
                }
            })?;
        require(
            target.value_digest == configuration_hash(&target.value),
            "冻结证据内容摘要不一致",
        )?;
        let selected = match &self.locator {
            EvidenceLocator::JsonPointer { pointer } => {
                require(valid_pointer(pointer), "证据 JSON 路径无效")?;
                let value = target
                    .value
                    .pointer(pointer)
                    .ok_or_else(|| missing_evidence_pointer(target, pointer))?;
                value
                    .as_str()
                    .map(str::to_owned)
                    .unwrap_or_else(|| value.to_string())
            }
            EvidenceLocator::Lines { start, end } => {
                let text = target
                    .value
                    .as_str()
                    .ok_or_else(|| err("evidence_location", "行定位只支持文本"))?;
                require(*start > 0 && start <= end, "证据行范围无效")?;
                let lines: Vec<_> = text.lines().collect();
                require(
                    *end <= lines.len(),
                    format!(
                        "证据行范围越界：{} 请求 {start}..{end}，冻结文本共 {} 行（1-based inclusive）",
                        self.source_ref,
                        lines.len()
                    ),
                )?;
                lines[start - 1..*end].join("\n")
            }
            EvidenceLocator::Characters { start, end } => {
                let text = target
                    .value
                    .as_str()
                    .ok_or_else(|| err("evidence_location", "字符定位只支持文本"))?;
                require(
                    start < end && *end <= text.chars().count(),
                    format!(
                        "证据字符范围越界：{} 请求 {start}..{end}，冻结文本共 {} 个 Unicode 字符（0-based exclusive end）",
                        self.source_ref,
                        text.chars().count()
                    ),
                )?;
                text.chars().skip(*start).take(end - start).collect()
            }
        };
        if let Some(quote) = &self.quote {
            require(
                !quote.trim().is_empty()
                    && quote.len() <= 4096
                    && selected.contains(quote.as_str()),
                "证据引用文字未出现在实际定位范围内",
            )?;
        }
        Ok(target)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn section_checks_ignore_code_fences_and_use_configuration_titles() {
        let check = MachineAssertion::RequiredSections {
            headings: vec!["自定义结论".into(), "依据".into()],
        };
        assert!(
            check
                .evaluate(&serde_json::json!("# 自定义结论\ntext\n## 依据\nproof"))
                .unwrap()
        );
        for text in [
            "```md\n# 自定义结论\n## 依据\n```",
            "````\n~~~\n# 自定义结论\n## 依据\n````",
            "    # 自定义结论\n    ## 依据",
        ] {
            assert!(!check.evaluate(&serde_json::json!(text)).unwrap());
        }
    }
    #[test]
    fn unicode_length_and_json_pointer_primitives_have_exact_boundaries() {
        let check = MachineAssertion::TextLength { min: 2, max: 2 };
        assert!(check.evaluate(&serde_json::json!("中文")).unwrap());
        assert!(!check.evaluate(&serde_json::json!("中文a")).unwrap());
        let check = MachineAssertion::RequiredPointers {
            pointers: vec!["/a~1b/0".into()],
        };
        assert!(check.evaluate(&serde_json::json!({"a/b":[null]})).unwrap());
        assert!(!check.evaluate(&serde_json::json!({"a/b":[]})).unwrap());
        assert!(
            MachineAssertion::RequiredPointers {
                pointers: vec!["/bad~x".into()]
            }
            .validate()
            .is_err()
        );
    }
    #[test]
    fn evidence_requires_frozen_source_digest_valid_location_and_exact_quote() {
        let value = serde_json::json!("第一行\n第二行证据");
        let target = EvidenceTarget {
            source_ref: "input:actual".into(),
            value_digest: configuration_hash(&value),
            value,
        };
        let mut evidence = EvidenceLocation {
            source_ref: target.source_ref.clone(),
            value_digest: target.value_digest.clone(),
            locator: EvidenceLocator::Lines { start: 2, end: 2 },
            quote: Some("第二行证据".into()),
        };
        assert!(evidence.verify(std::slice::from_ref(&target)).is_ok());
        evidence.locator = EvidenceLocator::JsonPointer { pointer: "".into() };
        // A verbatim substring within the selected frozen document is accepted.
        assert!(evidence.verify(std::slice::from_ref(&target)).is_ok());
        evidence.quote = Some("   ".into());
        assert!(evidence.verify(std::slice::from_ref(&target)).is_err());
        evidence.quote = None;
        assert!(evidence.verify(std::slice::from_ref(&target)).is_ok());
        evidence.locator = EvidenceLocator::Characters { start: 4, end: 9 };
        evidence.quote = Some("第二行证据".into());
        assert!(evidence.verify(std::slice::from_ref(&target)).is_ok());
        evidence.locator = EvidenceLocator::Lines { start: 2, end: 2 };
        evidence.quote = Some("虚构证据".into());
        assert!(evidence.verify(std::slice::from_ref(&target)).is_err());
        evidence.quote = None;
        evidence.locator = EvidenceLocator::Characters {
            start: 99,
            end: 100,
        };
        assert!(evidence.verify(std::slice::from_ref(&target)).is_err());
        evidence.locator = EvidenceLocator::JsonPointer { pointer: "".into() };
        evidence.value_digest = "a".repeat(64);
        let digest_error = evidence.verify(std::slice::from_ref(&target)).unwrap_err();
        assert_eq!(digest_error.code, "evidence_scope");
        assert!(digest_error.message.contains("value_digest"));
        evidence.value_digest = target.value_digest.clone();
        evidence.source_ref = "another-input".into();
        let ref_error = evidence.verify(&[target]).unwrap_err();
        assert_eq!(ref_error.code, "evidence_scope");
        assert!(ref_error.message.contains("location_guidance"));
        assert!(!ref_error.message.contains("another-input"));
        assert_ne!(ref_error.message, digest_error.message);
    }
    #[test]
    fn locator_guidance_uses_the_validators_unicode_and_line_boundaries() {
        let text = "# 标题\r\n\r\n## 范围\r\n中文😀\r\n\r\n## 验证\r\n结果\r\n";
        let value = serde_json::json!(text);
        let target = EvidenceTarget {
            source_ref: "frozen".into(),
            value_digest: configuration_hash(&value),
            value,
        };
        let guidance = target.location_guidance();
        assert_eq!(guidance["line_count"], 7);
        assert_eq!(guidance["character_count"], text.chars().count());
        assert_eq!(
            guidance["sections"][1]["locator"],
            serde_json::json!({"type":"lines","start":3,"end":5})
        );
        for section in guidance["sections"].as_array().unwrap() {
            let location = EvidenceLocation {
                source_ref: target.source_ref.clone(),
                value_digest: target.value_digest.clone(),
                locator: serde_json::from_value(section["locator"].clone()).unwrap(),
                quote: None,
            };
            location.verify(std::slice::from_ref(&target)).unwrap();
        }
        let invalid = EvidenceLocation {
            source_ref: target.source_ref.clone(),
            value_digest: target.value_digest.clone(),
            locator: EvidenceLocator::Lines { start: 1, end: 8 },
            quote: None,
        };
        assert!(
            invalid
                .verify(&[target])
                .unwrap_err()
                .message
                .contains("共 7 行")
        );
    }
    #[test]
    fn locator_guidance_is_bounded_and_never_copies_the_document_body() {
        let value = serde_json::json!(
            (0..100)
                .map(|i| format!("## {i} {}\nprivate body\n", "中".repeat(100)))
                .collect::<String>()
        );
        let target = EvidenceTarget {
            source_ref: "frozen".into(),
            value_digest: configuration_hash(&value),
            value,
        };
        let guidance = target.location_guidance();
        assert_eq!(guidance["sections"].as_array().unwrap().len(), 8);
        assert_eq!(guidance["sections_truncated"], true);
        assert!(guidance.to_string().len() < 4096);
        assert!(!guidance.to_string().contains("private body"));
        for section in guidance["sections"].as_array().unwrap() {
            let location = EvidenceLocation {
                source_ref: target.source_ref.clone(),
                value_digest: target.value_digest.clone(),
                locator: serde_json::from_value(section["locator"].clone()).unwrap(),
                quote: None,
            };
            location.verify(std::slice::from_ref(&target)).unwrap();
        }
    }
    #[test]
    fn nested_evidence_locators_guide_correction_without_accepting_the_wrong_path() {
        let value = serde_json::json!({
            "counts": {"passed": 4},
            "execution": {"recipe_digest": "frozen-recipe-value", "a/b~": null}
        });
        let target = EvidenceTarget {
            source_ref: "input:green".into(),
            value_digest: configuration_hash(&value),
            value,
        };
        let guidance = target.location_guidance();
        let hints = guidance["nested_locators"].as_array().unwrap();
        assert!(hints.contains(&json_locator("/execution/recipe_digest")));
        assert!(hints.contains(&json_locator("/execution/a~1b~0")));
        assert!(!guidance.to_string().contains("frozen-recipe-value"));

        let mut location = EvidenceLocation {
            source_ref: target.source_ref.clone(),
            value_digest: target.value_digest.clone(),
            locator: EvidenceLocator::JsonPointer {
                pointer: "/recipe_digest".into(),
            },
            quote: None,
        };
        let authorized = std::slice::from_ref(&target);
        let error = location.verify(authorized).unwrap_err();
        assert_eq!(error.code, "evidence_location");
        assert!(error.message.contains("input:green"));
        assert!(error.message.contains("\"/recipe_digest\""));
        assert!(error.message.contains("\"/execution/recipe_digest\""));
        assert!(!error.message.contains("frozen-recipe-value"));

        for hint in hints {
            location.locator = serde_json::from_value(hint.clone()).unwrap();
            location.verify(authorized).unwrap();
        }
        location.value_digest = "0".repeat(64);
        assert_eq!(
            location.verify(authorized).unwrap_err().code,
            "evidence_scope"
        );
    }
    #[test]
    fn model_claims_cannot_override_machine_checks_or_replace_required_locations() {
        let expected:Vec<ContentCheckDefinition>=serde_json::from_value(serde_json::json!([{"key":"length","name":"Length","instructions":"Check actual input","assertion":{"type":"text_length","min":10,"max":100}}])).unwrap();
        let value = serde_json::json!("short");
        let target = EvidenceTarget {
            source_ref: "frozen".into(),
            value_digest: configuration_hash(&value),
            value,
        };
        let mut report:ContentCheckReport=serde_json::from_value(serde_json::json!({"approve":true,"summary":"Claim","checks":[{"key":"length","passed":true,"evidence":"a nonempty string"}]})).unwrap();
        assert!(
            report
                .validate_evidence(&expected, std::slice::from_ref(&target))
                .is_err()
        );
        report.checks[0].locations.push(EvidenceLocation {
            source_ref: target.source_ref.clone(),
            value_digest: target.value_digest.clone(),
            locator: EvidenceLocator::JsonPointer { pointer: "".into() },
            quote: None,
        });
        assert!(
            report
                .validate_evidence(&expected, std::slice::from_ref(&target))
                .is_err()
        );
        report.checks[0].passed = false;
        report.approve = false;
        let authorized = std::slice::from_ref(&target);
        assert!(report.validate_evidence(&expected, authorized).is_ok());
        report.checks[0].locations[0].source_ref = "unlisted-receipt".into();
        let error = report.validate_evidence(&expected, authorized).unwrap_err();
        assert_eq!(error.code, "evidence_scope");
        assert!(error.message.contains("length.locations[0]"));
        assert!(!error.message.contains("unlisted-receipt"));
    }
}
