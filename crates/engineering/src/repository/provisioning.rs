//! User-selected repository preparation; independent of any registered workspace.
use devdesk_domain::{Result, err, require};
use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RepositoryMode {
    Create,
    Reuse,
}

/// Frozen from workflow intake, never supplied as writable tool arguments.
/// Picks the frozen intake that carries the repository choice. A step that binds its own
/// `repository_request` input keeps it; a step without one (a model-written dynamic plan
/// often omits the binding) uses the workflow's frozen root request, which is the same
/// intake the static workflow binds with `$input.request`.
pub fn frozen_source<'a>(
    step_input: Option<&'a Value>,
    root_request: Option<&'a Value>,
) -> Option<&'a Value> {
    step_input.or(root_request)
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RepositoryRequest {
    pub mode: RepositoryMode,
    pub repository: String,
    pub private: bool,
}
impl RepositoryRequest {
    pub fn from_frozen(arguments: &Value, input: Option<&Value>) -> Result<Self> {
        require(
            arguments.as_object().is_some_and(|args| args.is_empty()),
            "仓库工具不接受参数，请使用需求表单中已确定的仓库选择",
        )?;
        let input =
            input.ok_or_else(|| err("invalid_params", "此步骤没有绑定需求表单中的仓库选择"))?;
        let input = input.get("repository_request").unwrap_or(input);
        let request: Self = serde_json::from_value(input.clone()).map_err(|_| {
            err(
                "invalid_params",
                "需求表单中的仓库选择不完整，请填写新建或复用及仓库名称",
            )
        })?;
        request.validate()?;
        Ok(request)
    }

    pub fn validate(&self) -> Result<()> {
        let parts: Vec<_> = self.repository.split('/').collect();
        require(
            parts.len() == 2
                && parts[0].len() <= 39
                && parts[1].len() <= 100
                && parts.iter().all(|part| {
                    !part.is_empty()
                        && !matches!(*part, "." | "..")
                        && part
                            .bytes()
                            .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
                }),
            "请在需求表单中填写 GitHub 仓库，格式为 owner/repository",
        )
    }
    pub fn validate_receipt(&self, operation: &str, receipt: &Value) -> Result<()> {
        self.validate()?;
        require(
            receipt["operation_id"] == operation
                && receipt["repository"]
                    .as_str()
                    .is_some_and(|r| r.eq_ignore_ascii_case(&self.repository))
                && receipt["repository_id"].as_u64().is_some_and(|id| id > 0)
                && receipt["url"]
                    == format!(
                        "https://github.com/{}",
                        receipt["repository"].as_str().unwrap_or_default()
                    )
                && receipt["mode"] == serde_json::to_value(self.mode).unwrap()
                && (self.mode != RepositoryMode::Create || receipt["private"] == self.private)
                && receipt["private"].is_boolean()
                && receipt["default_branch"]
                    .as_str()
                    .is_some_and(|s| !s.is_empty())
                && receipt["revision"]
                    .as_str()
                    .is_some_and(|s| s.len() == 40 && s.bytes().all(|b| b.is_ascii_hexdigit())),
            "仓库回执必须对应原申请，并包含实际仓库、默认分支及提交",
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn repository_requests_reject_urls_paths_and_extra_permissions() {
        for repository in [
            "https://github.com/o/r",
            "o/../r",
            "../r",
            "o/..",
            "o/r?token=x",
            "o/r\n",
        ] {
            assert!(
                RepositoryRequest {
                    mode: RepositoryMode::Create,
                    repository: repository.into(),
                    private: true
                }
                .validate()
                .is_err()
            );
        }
        assert!(
            serde_json::from_value::<RepositoryRequest>(
                json!({"mode":"create","repository":"o/r","private":true,"confirmed":true})
            )
            .is_err()
        );
    }
    #[test]
    fn tool_arguments_cannot_replace_the_frozen_choice() {
        let intake = json!({"title":"approved intake","repository_request":{"mode":"create","repository":"owner/new","private":true}});
        let selected = RepositoryRequest::from_frozen(&json!({}), Some(&intake)).unwrap();
        assert_eq!(selected.repository, "owner/new");
        assert!(
            RepositoryRequest::from_frozen(&json!({"repository":"owner/other"}), Some(&intake))
                .is_err()
        );
        assert!(RepositoryRequest::from_frozen(&json!({}), None).is_err());
        assert!(
            RepositoryRequest::from_frozen(&json!({}), Some(&json!({"confirmed":true}))).is_err()
        );
    }
    #[test]
    fn dynamic_plans_fall_back_to_the_frozen_root_request() {
        let root = json!({"title":"intake","repository_request":{"mode":"reuse","repository":"owner/existing","private":true}});
        let bound = json!({"repository_request":{"mode":"create","repository":"owner/step","private":false}});
        // A step that declares its own binding keeps it.
        let chosen = frozen_source(Some(&bound), Some(&root));
        assert_eq!(
            RepositoryRequest::from_frozen(&json!({}), chosen)
                .unwrap()
                .repository,
            "owner/step"
        );
        // An unbound step (e.g. a model-written dynamic plan) uses the frozen intake.
        let chosen = frozen_source(None, Some(&root));
        assert_eq!(
            RepositoryRequest::from_frozen(&json!({}), chosen)
                .unwrap()
                .repository,
            "owner/existing"
        );
        // Nothing frozen at all still fails closed.
        assert!(RepositoryRequest::from_frozen(&json!({}), frozen_source(None, None)).is_err());
        // The fallback never lets tool arguments replace the choice.
        assert!(
            RepositoryRequest::from_frozen(
                &json!({"repository":"owner/other"}),
                frozen_source(None, Some(&root))
            )
            .is_err()
        );
    }
    #[test]
    fn receipts_bind_repository_operation_and_creation_visibility() {
        let request = RepositoryRequest {
            mode: RepositoryMode::Create,
            repository: "owner/new".into(),
            private: true,
        };
        let receipt = json!({"operation_id":"operation", "mode":"create","repository":"owner/new","repository_id":1,"url":"https://github.com/owner/new","private":true,"default_branch":"trunk","revision":"a".repeat(40)});
        request.validate_receipt("operation", &receipt).unwrap();
        for (key, value) in [
            ("operation_id", json!("other")),
            ("private", json!(false)),
            ("repository", json!("owner/other")),
            ("revision", json!("main")),
        ] {
            let mut changed = receipt.clone();
            changed[key] = value;
            assert!(request.validate_receipt("operation", &changed).is_err());
        }
    }
}
