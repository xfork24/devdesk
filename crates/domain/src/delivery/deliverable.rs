//! Reusable deliverable types and exact producer/consumer declarations.
use crate::*;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DeliveryTypeDefinition {
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub body: String,
    pub format: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub content_schema: Option<serde_json::Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub producer: Option<DeliveryProducer>,
    /// Rows the content has to list, checked against the inputs of the step that delivers it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub coverage: Vec<RowCoverage>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum DeliveryProducer {
    Agent,
    Platform { tools: Vec<String> },
    Workflow,
}
impl DeliveryTypeDefinition {
    pub fn validate(&self) -> Result<()> {
        if let Some(DeliveryProducer::Platform { tools }) = &self.producer {
            require(
                !tools.is_empty() && tools.iter().all(|t| !t.trim().is_empty()),
                "平台产出必须声明来源工具",
            )?;
        }
        self.coverage.iter().try_for_each(RowCoverage::validate)?;
        if let Some(schema) = &self.content_schema {
            require(
                schema.is_object() || schema.is_boolean(),
                "交付物结构需要 JSON Schema",
            )?;
        }
        require(
            is_known_format(&self.format),
            "Delivery 格式不受支持，扩展格式须写成 x.<扩展>/<名字>",
        )?;
        // The shape of a file list is fixed by the platform, not chosen per definition.
        require(
            self.format != FILE_FORMAT || self.content_schema.is_none(),
            "file 格式的内容结构由平台固定，不能再声明 content_schema",
        )
    }
}

/// A delivery whose content is a list of sealed project materials (`MaterialRef`).
pub const FILE_FORMAT: &str = "file";

const PLATFORM_FORMATS: [&str; 6] = [
    "markdown",
    "diff",
    "test_report",
    "json",
    "text",
    FILE_FORMAT,
];

/// The formats the platform understands, plus `x.<extension>/<name>` for those an extension
/// defines. The platform only transports an extension's format: its content is JSON, checked
/// by the definition's `content_schema`, and its meaning belongs to the extension.
pub fn is_known_format(format: &str) -> bool {
    PLATFORM_FORMATS.contains(&format) || is_extension_format(format)
}

pub fn is_extension_format(format: &str) -> bool {
    let valid = |part: &str| {
        !part.is_empty()
            && part.len() <= 64
            && part.bytes().all(|b| {
                b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'.' | b'-' | b'_')
            })
    };
    format
        .strip_prefix("x.")
        .and_then(|rest| rest.split_once('/'))
        .is_some_and(|(extension, name)| valid(extension) && valid(name) && !name.contains('/'))
}

/// A file-list delivery carries one or more material references and nothing else.
pub fn validate_file_content(value: &serde_json::Value) -> Result<()> {
    let items = value
        .as_array()
        .filter(|items| !items.is_empty())
        .ok_or_else(|| err("invalid_params", "file 交付物需要至少一个材料引用"))?;
    for item in items {
        serde_json::from_value::<MaterialRef>(item.clone())
            .map_err(|_| err("invalid_params", "file 交付物的每一项必须是完整的材料引用"))?;
    }
    Ok(())
}

impl ProjectState {
    pub fn validate_delivery_specs(
        &self,
        refs: &References,
        delivery: &DeliveryTypeDefinition,
        scope: &Scope,
    ) -> Result<()> {
        delivery.validate()?;
        let spec_refs = reference_list(refs, "spec_refs")?;
        require(
            !spec_refs.is_empty(),
            "Delivery 必须关联至少一个内容 Spec，引用不得为空或重复",
        )?;
        for id in &spec_refs {
            let source = self.configuration(id)?;
            require(
                source.r#type == "spec" && source.scope.visible_from(scope),
                "Delivery 内容 Spec 类型或作用域不匹配",
            )?;
            let spec: ConfiguredSpecification = source.decode()?;
            spec.validate()?;
            require(!spec.checks.is_empty(), "Delivery 内容 Spec 必须包含检查项")?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn definition(format: &str) -> DeliveryTypeDefinition {
        DeliveryTypeDefinition {
            body: String::new(),
            format: format.into(),
            content_schema: None,
            producer: None,
            coverage: vec![],
        }
    }

    #[test]
    fn platform_and_extension_formats_are_accepted_and_the_rest_are_not() {
        for format in [
            "markdown",
            "diff",
            "test_report",
            "json",
            "text",
            "file",
            "x.acme.docs/report",
        ] {
            definition(format)
                .validate()
                .unwrap_or_else(|_| panic!("{format}"));
        }
        for format in [
            "",
            "binary",
            "x.acme",
            "x./report",
            "x.acme/",
            "x.Acme/report",
            "x.acme/a/b",
            "xx.acme/report",
        ] {
            assert!(definition(format).validate().is_err(), "{format}");
        }
        let mut file = definition("file");
        file.content_schema = Some(json!({"type": "array"}));
        assert!(file.validate().is_err());
    }

    #[test]
    fn a_file_list_holds_material_references_only() {
        let reference = json!({"name":"a.pdf","size":2,"sha256":MaterialRef::digest(b"%P"),"revision":1,
            "media_type":"application/pdf","project_id":"p","purpose":"result","material_id":"m"});
        validate_file_content(&json!([reference.clone()])).unwrap();
        for bad in [
            json!([]),
            json!("a.pdf"),
            json!([{"name":"a.pdf"}]),
            json!([reference.clone(), 3]),
        ] {
            assert!(validate_file_content(&bad).is_err(), "{bad}");
        }
        // no count limit on the list
        validate_file_content(&json!(vec![reference; 65])).unwrap();
    }
}
