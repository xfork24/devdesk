//! PR publication observes existing repository rules without installing policy.
//! Unprotected targets use an exact remote CAS; protected targets use PR gates.
use super::*;
use crate::github::{
    GitHubPullRequests,
    publication::{PRIVATE_RULES_UNAVAILABLE, actor, blocked},
};
use std::time::Duration;
use std::{cell::RefCell, process::Command};
#[path = "actions.rs"]
pub(crate) mod actions;
const CHECK: &str = "devdesk/merge-regression";
fn rejected_by_remote_gate(value: &Value) -> bool {
    let code = value["status"]
        .as_u64()
        .or_else(|| value["status"].as_str()?.parse().ok());
    matches!(code, Some(403 | 405 | 409 | 422))
}

fn private_rules_unavailable(method: &str, endpoint: &str, value: &Value) -> bool {
    method == "GET"
        && endpoint.starts_with("repos/")
        && endpoint.contains("/rules/branches/")
        && (value["status"] == "403" || value["status"] == 403)
        && value["message"]
            == "Upgrade to GitHub Pro or make this repository public to enable this feature."
}

fn rule_read_error(error: Error, message: &str) -> Error {
    if error.code == PRIVATE_RULES_UNAVAILABLE {
        error
    } else {
        blocked(message)
    }
}
pub(crate) fn segment(value: &str) -> String {
    value
        .bytes()
        .map(|b| {
            if b.is_ascii_alphanumeric() || b"-_.".contains(&b) {
                (b as char).to_string()
            } else {
                format!("%{b:02X}")
            }
        })
        .collect()
}
fn pulls_query(request: &ChangeRequestParams) -> String {
    let owner = request.repository.split('/').next().unwrap_or_default();
    format!(
        "repos/{}/pulls?state=all&head={}%3A{}&base={}&per_page=100",
        request.repository,
        owner,
        segment(&request.head_branch),
        segment(&request.base_branch)
    )
}

fn execute_api(
    mut command: Command,
    method: &str,
    endpoint: &str,
    input: Option<Value>,
) -> Result<Value> {
    command.args(["--method", method, endpoint]);
    if input.is_some() {
        command.args(["--input", "-"]);
    }
    let token = command
        .get_envs()
        .find_map(|(name, value)| (name == "GH_TOKEN").then_some(value).flatten())
        .and_then(|value| value.to_str())
        .map(str::to_owned);
    let output = crate::process::capture_command_split(
        command,
        Duration::from_secs(25),
        input.map(|v| serde_json::to_vec(&v).unwrap()),
    )?;
    let mut value = serde_json::from_slice::<Value>(&output.stdout);
    if endpoint == "graphql"
        && let Ok(result) = &mut value
        && let Some(errors) = result["errors"]
            .as_array_mut()
            .filter(|errors| !errors.is_empty())
    {
        for error in errors {
            let message = error["message"].as_str().map(|message| {
                let message = token.as_deref().map_or_else(
                    || message.to_owned(),
                    |token| message.replace(token, "[redacted]"),
                );
                message.chars().take(512).collect::<String>()
            });
            *error = json!({"type": error["type"].as_str(), "message": message});
        }
        return value.map_err(storage);
    }
    if output.code != 0 {
        if value
            .as_ref()
            .is_ok_and(|value| private_rules_unavailable(method, endpoint, value))
        {
            return Err(err(
                PRIVATE_RULES_UNAVAILABLE,
                "GitHub 当前套餐不提供该私有仓库的分支规则查询",
            )
            .technical_not_applied());
        }
        let message = "GitHub 交付请求未成功；请核对远端 required checks、评审、权限和网络";
        let stderr = String::from_utf8_lossy(&output.stderr);
        let rejected = value.as_ref().ok().is_some_and(rejected_by_remote_gate)
            || [403, 405, 409, 422]
                .iter()
                .any(|code| stderr.contains(&format!("(HTTP {code})")));
        let error = if rejected {
            err("remote_gate_blocked", message).technical_not_applied()
        } else {
            err("needs_reconciliation", message).technical_unknown()
        };
        return Err(error.with_context(
            "GitHub delivery API",
            json!({
                "method": method, "endpoint": endpoint, "exit_code": output.code
            }),
        ));
    }
    value.map_err(storage)
}

impl GitHubPullRequests {
    fn delivery_api(&self, method: &str, endpoint: &str, input: Option<Value>) -> Result<Value> {
        execute_api(self.api_command()?, method, endpoint, input)
    }

    pub(crate) fn authorize_legacy_advance(
        &self,
        repository: &str,
        branch: &str,
    ) -> Result<(Option<String>, &'static str)> {
        let (token, _, source) = self.effective_credential()?;
        let read = |path: &str| {
            let mut command = Self::github_api();
            Self::bind_token(&mut command, token.as_deref(), source)?;
            execute_api(command, "GET", path, None).map_err(|error| {
                rule_read_error(
                    error,
                    "无法核对旧式推进的 GitHub 身份或规则，请检查发布凭据",
                )
            })
        };
        let identity = actor(&read("user")?).ok_or_else(|| blocked("GitHub 未确认旧式推进账号"))?;
        let (mode, _) = self.authorize_publication(repository, branch, source, &identity, read)?;
        if mode != "local_unprotected" {
            return Err(blocked(
                "旧式推进只能在隔离的无保护分支运行；正式目标请改用受保护 PR 合入",
            ));
        }
        Ok((token, source))
    }

    fn with_publication<T>(
        &self,
        request: &ChangeRequestParams,
        operation: impl FnOnce(&DeliveryClient<'_>) -> Result<T>,
    ) -> Result<(T, GitHubPublicationEvidence)> {
        Self::validate_repository_branch(&request.repository, &request.base_branch)?;
        require(
            request.valid_delivery_branch(),
            "PR 源分支和目标不属于同一交付范围",
        )?;
        let (token, revision, source) = self.effective_credential()?;
        let call = |method: &str, endpoint: &str, input| {
            let mut command = Self::github_api();
            Self::bind_token(&mut command, token.as_deref(), source)?;
            execute_api(command, method, endpoint, input)
        };
        let identity = call("GET", "user", None)
            .ok()
            .as_ref()
            .and_then(actor)
            .ok_or_else(|| {
                blocked("无法确认 GitHub 账号 ID，请在 DevDesk 核对保存的发布凭据和网络")
            })?;
        let evidence = RefCell::new(GitHubPublicationEvidence {
            credential_source: source.into(),
            credential_revision: revision,
            authenticated_actor: identity,
            applied_rulesets: vec![],
            mode: "observed".into(),
        });
        let result = operation(&DeliveryClient {
            api: &|method, endpoint, input| {
                if method != "GET" {
                    let (mode, ids) = self.authorize_publication(
                        &request.repository,
                        &request.base_branch,
                        source,
                        &evidence.borrow().authenticated_actor,
                        |path| {
                            let evidence = if path
                                .starts_with(&format!("repos/{}/rulesets/", request.repository))
                            {
                                if let Some(command) = self.policy_reader_command()? {
                                    execute_api(command, "GET", path, None)
                                } else {
                                    call("GET", path, None)
                                }
                            } else {
                                call("GET", path, None)
                            };
                            evidence.map_err(|error| rule_read_error(error,
                                "无法读取 GitHub 分支或规则详情，请核对发布凭据及只读规则核验凭据",
                            ))
                        },
                    )?;
                    if (method == "PUT" && mode != "protected")
                        || (endpoint == "graphql" && mode != "local_unprotected")
                    {
                        return Err(blocked(
                            "GitHub 分支保护状态已改变，请重新核对发布策略和候选",
                        ));
                    }
                    let target = call(
                        "GET",
                        &format!(
                            "repos/{}/branches/{}",
                            request.repository,
                            segment(&request.base_branch),
                        ),
                        None,
                    )
                    .map_err(|_| blocked("写入前无法重新确认 GitHub 目标分支"))?;
                    if target["commit"]["sha"] != request.expected_target {
                        return Err(
                            err("stale_target", "发布前目标已更新，须重新验证候选与批准")
                                .technical_not_applied(),
                        );
                    }
                    let mut evidence = evidence.borrow_mut();
                    evidence.mode = mode;
                    evidence.applied_rulesets = ids;
                }
                call(method, endpoint, input)
            },
        })?;
        Ok((result, evidence.into_inner()))
    }

    pub(crate) fn legacy_delivery(
        &self,
        request: &ChangeRequestParams,
        inspect: bool,
    ) -> Result<Option<ChangeRequestReceipt>> {
        let (receipt, evidence) =
            self.with_publication(request, |client| client.legacy_request(request, inspect))?;
        attach_evidence(receipt, evidence, false)
    }

    pub fn diagnose_connection(
        &self,
        repository: &str,
        branch: &str,
    ) -> Result<GitHubRepositoryPolicy> {
        let mut policy = self.diagnose(repository, branch)?;
        // These are restrictions of the legacy direct-push path, not reasons
        // to reject a normal PR. Existing rules stay on GitHub and are enforced there.
        policy.blocked_reasons.retain(|reason| {
            !matches!(
                reason.as_str(),
                "仓库存在传统分支保护；本轮本地 CAS 策略不支持，不会修改或绕过规则"
                    | "存在分支/推送规则集；本轮策略保守阻塞，不使用管理员 bypass 或平台合入替代"
            )
        });
        policy.compatible = policy.blocked_reasons.is_empty();
        Ok(policy)
    }
    pub(crate) fn observe_delivery_target(&self, context: &RepositoryContext) -> Result<Value> {
        self.with_delivery(|client| {
            client.delivery_target(&context.workspace.repository, &context.target.branch)
        })
    }
    pub(crate) fn delivery_ensure(
        &self,
        request: &ChangeRequestParams,
        inspect: bool,
        creation: Option<&ChangeRequestCreation>,
    ) -> Result<Option<ChangeRequestReceipt>> {
        let (receipt, evidence) = self.with_publication(request, |client| {
            client.delivery_ensure(request, inspect, creation)
        })?;
        attach_evidence(receipt, evidence, false)
    }
    pub(crate) fn observe_delivery_candidate(
        &self,
        request: &ChangeRequestParams,
    ) -> Result<Option<ChangeRequestMergeCandidate>> {
        self.with_delivery(|client| client.delivery_candidate(request))
    }
    pub(crate) fn delivery_report_status(
        &self,
        request: &ChangeRequestMergeRequest,
        inspect: bool,
    ) -> Result<Option<Value>> {
        let (status, evidence) = self.with_publication(&request.request, |client| {
            client.delivery_report_status(request, inspect)
        })?;
        status
            .map(|mut value| {
                if actor(&value["creator"])
                    .is_none_or(|author| author.id != evidence.authenticated_actor.id)
                {
                    return Err(err(
                        "needs_reconciliation",
                        "GitHub 状态回执的写入者无法与当前发布账号核对",
                    )
                    .technical_unknown());
                }
                value["publication"] = json!(evidence);
                Ok(value)
            })
            .transpose()
    }
    pub(crate) fn delivery_ready(&self, request: &ChangeRequestMergeRequest) -> Result<bool> {
        self.with_delivery(|client| client.delivery_ready(request))
    }
    pub(crate) fn delivery_merge(
        &self,
        request: &ChangeRequestMergeRequest,
        inspect: bool,
    ) -> Result<Option<ChangeRequestReceipt>> {
        let (receipt, evidence) = self.with_publication(&request.request, |client| {
            client.delivery_merge(request, inspect)
        })?;
        attach_evidence(receipt, evidence, true)
    }
    /// `delivered_by`: the pull request (head branch, number) that brought
    /// `revision` to `branch`, when known.
    pub(crate) fn final_domain_ci(
        &self,
        repository: &str,
        branch: &str,
        revision: &str,
        delivered_by: Option<(&str, u64)>,
    ) -> Result<Option<Value>> {
        self.with_delivery(|client| {
            client.domain_ci(
                repository,
                revision,
                actions::CiSubject::Published {
                    branch,
                    delivered_by,
                },
            )
        })
    }
    fn with_delivery<T>(
        &self,
        operation: impl FnOnce(&DeliveryClient<'_>) -> Result<T>,
    ) -> Result<T> {
        operation(&DeliveryClient {
            api: &|method, endpoint, input| self.delivery_api(method, endpoint, input),
        })
    }
}

fn attach_evidence(
    receipt: Option<ChangeRequestReceipt>,
    evidence: GitHubPublicationEvidence,
    merge: bool,
) -> Result<Option<ChangeRequestReceipt>> {
    receipt
        .map(|mut receipt| {
            if evidence.mode == "protected" {
                let actual = if merge {
                    &receipt.merged_by
                } else {
                    &receipt.author
                };
                if actual
                    .as_ref()
                    .is_none_or(|actor| actor.id != evidence.authenticated_actor.id)
                {
                    return Err(err(
                        "needs_reconciliation",
                        "GitHub PR 回执未确认实际发布账号，请核对原 PR",
                    )
                    .technical_unknown());
                }
            }
            receipt.publication = Some(evidence);
            Ok(receipt)
        })
        .transpose()
}

type DeliveryApi<'a> = dyn Fn(&str, &str, Option<Value>) -> Result<Value> + 'a;
struct DeliveryClient<'a> {
    api: &'a DeliveryApi<'a>,
}
impl DeliveryClient<'_> {
    fn delivery_api(&self, method: &str, endpoint: &str, input: Option<Value>) -> Result<Value> {
        (self.api)(method, endpoint, input)
    }
    fn receipt(
        &self,
        request: &ChangeRequestParams,
        value: &Value,
    ) -> Result<ChangeRequestReceipt> {
        GitHubPullRequests::receipt(request, value)
    }
    fn delivery_target(&self, repository: &str, branch: &str) -> Result<Value> {
        GitHubPullRequests::validate_repository_branch(repository, branch)?;
        self.delivery_api(
            "GET",
            &format!("repos/{repository}/branches/{}", segment(branch)),
            None,
        )
    }

    fn advance_unprotected_target(
        &self,
        request: &ChangeRequestParams,
        revision: &str,
    ) -> Result<()> {
        let repository =
            self.delivery_api("GET", &format!("repos/{}", request.repository), None)?;
        let repository_id = repository["node_id"].as_str().ok_or_else(|| {
            err("adapter_contract", "GitHub 仓库缺少 node_id").technical_not_applied()
        })?;
        // updateRefs compares beforeOid atomically; force=false permits only a
        // fast-forward and GitHub still enforces any rules added concurrently.
        let result = self.delivery_api("POST","graphql",Some(json!({
            "query":"mutation($input:UpdateRefsInput!){updateRefs(input:$input){clientMutationId}}",
            "variables":{"input":{"repositoryId":repository_id,"clientMutationId":request.merge,
                "refUpdates":[{"name":format!("refs/heads/{}",request.base_branch),"beforeOid":request.expected_target,"afterOid":revision,"force":false}]}}
        })))?;
        if let Some(errors) = result["errors"]
            .as_array()
            .filter(|errors| !errors.is_empty())
        {
            let rejected = errors.iter().all(|error| {
                matches!(
                    error["type"].as_str(),
                    Some(
                        "FORBIDDEN"
                            | "UNPROCESSABLE"
                            | "STALE_DATA"
                            | "NOT_FOUND"
                            | "INSUFFICIENT_SCOPES"
                    )
                )
            });
            let error = err(if rejected {"remote_gate_blocked"} else {"needs_reconciliation"},"GitHub 未确认目标分支的原子推进")
                .with_context("GitHub updateRefs",json!({"repository":request.repository,"branch":request.base_branch,"expected_target":request.expected_target,"candidate":request.candidate,"errors":errors}));
            return Err(if rejected {
                error.technical_not_applied()
            } else {
                error.technical_unknown()
            });
        }
        require(
            !result["data"]["updateRefs"].is_null(),
            "GitHub 缺少目标推进回执",
        )?;
        Ok(())
    }
    fn delivery_request(&self, r: &ChangeRequestParams) -> Result<Value> {
        require(
            uuid::Uuid::parse_str(&r.project).is_ok()
                && uuid::Uuid::parse_str(&r.merge).is_ok()
                && r.valid_delivery_branch()
                && [r.candidate.as_str(), r.expected_target.as_str()]
                    .iter()
                    .all(|v| v.len() == 40 && v.bytes().all(|b| b.is_ascii_hexdigit())),
            "精简 PR 归属或版本无效",
        )?;
        GitHubPullRequests::validate_repository_branch(&r.repository, &r.base_branch)?;
        if let Some(projection) = &r.projection {
            projection.validate()?;
            require(
                DeliveryBranch::is(&r.head_branch, WorkspaceSlotKind::Candidate)
                    && projection.target_revision == r.expected_target,
                "投影 PR 的候选分支或冻结目标不符",
            )?;
        }
        let commit = self.delivery_api(
            "GET",
            &format!("repos/{}/git/commits/{}", r.repository, r.candidate),
            None,
        )?;
        if DeliveryBranch::is(&r.head_branch, WorkspaceSlotKind::Candidate) {
            require(
                commit["parents"]
                    .as_array()
                    .is_some_and(|p| p.len() == 1 && p[0]["sha"] == r.expected_target),
                "历史候选父提交与冻结目标不符",
            )?;
        }
        Ok(commit)
    }
    fn delivery_candidate(
        &self,
        request: &ChangeRequestParams,
    ) -> Result<Option<ChangeRequestMergeCandidate>> {
        self.delivery_request(request)?;
        let row = self.delivery_pr(request)?;
        self.receipt(request, &row)?;
        let actual = self.delivery_target_head(request)?;
        if actual != request.expected_target {
            return Err(err("stale_target","PR 目标基线已变化，需要重新生成合并候选")
                .technical_not_applied().with_context("PR candidate target",json!({"expected":request.expected_target,"actual":actual,"number":request.number})));
        }
        if row["mergeable"].is_null() {
            return Ok(None);
        }
        require(
            row["mergeable"] == true,
            "GitHub 拒绝为当前 PR 生成试合并候选，需核对 PR 状态",
        )
        .map_err(|error| error.technical_not_applied())?;
        let Some(revision) = row["merge_commit_sha"].as_str() else {
            return Ok(None);
        };
        let commit = self.delivery_api(
            "GET",
            &format!("repos/{}/git/commits/{revision}", request.repository),
            None,
        )?;
        require(
            commit["parents"].as_array().is_some_and(|parents| {
                parents.len() == 2
                    && parents[0]["sha"] == request.expected_target
                    && parents[1]["sha"] == request.candidate
            }),
            "PR 试合并的源或目标版本不符",
        )
        .map_err(|error| error.technical_not_applied())?;
        let tree = commit["tree"]["sha"]
            .as_str()
            .ok_or_else(|| err("adapter_contract", "PR 试合并缺少 tree"))?;
        require(
            [revision, tree]
                .iter()
                .all(|sha| sha.len() == 40 && sha.bytes().all(|c| c.is_ascii_hexdigit())),
            "PR 试合并对象无效",
        )?;
        Ok(Some(ChangeRequestMergeCandidate {
            revision: revision.into(),
            tree: tree.into(),
            source_revision: request.candidate.clone(),
            target_revision: request.expected_target.clone(),
        }))
    }
    fn validate_merge_candidate(&self, request: &ChangeRequestMergeRequest) -> Result<()> {
        let source = self.delivery_request(&request.request)?;
        let commit = match &request.merge_revision {
            Some(revision) => {
                require(
                    revision.len() == 40 && revision.bytes().all(|c| c.is_ascii_hexdigit()),
                    "缺少冻结试合并版本",
                )?;
                self.delivery_api(
                    "GET",
                    &format!(
                        "repos/{}/git/commits/{revision}",
                        request.request.repository
                    ),
                    None,
                )?
            }
            None => source,
        };
        require(
            commit["tree"]["sha"] == request.tree
                && commit["parents"].as_array().is_some_and(|parents| {
                    parents
                        .first()
                        .is_some_and(|p| p["sha"] == request.request.expected_target)
                        && match request.merge_revision {
                            Some(_) => {
                                parents.len() == 2 && parents[1]["sha"] == request.request.candidate
                            }
                            None => parents.len() == 1,
                        }
                }),
            "冻结合并候选与已测试源、目标或 tree 不符",
        )
        .map_err(|error| error.technical_not_applied())
    }
    fn delivery_pr(&self, r: &ChangeRequestParams) -> Result<Value> {
        let number = r
            .number
            .ok_or_else(|| err("blocked", "交付 PR 缺少 number"))?;
        self.delivery_api(
            "GET",
            &format!("repos/{}/pulls/{number}", r.repository),
            None,
        )
    }
    // A list entry can omit merge fields. Bind its number before retrieving
    // and validating the definitive PR so a changed detail cannot be adopted.
    fn listed_receipt(
        &self,
        request: &ChangeRequestParams,
        row: &Value,
    ) -> Result<ChangeRequestReceipt> {
        let mut original = request.clone();
        original.number = Some(
            row["number"]
                .as_u64()
                .filter(|number| *number > 0)
                .ok_or_else(|| err("adapter_contract", "GitHub PR number 缺失"))?,
        );
        self.receipt(&original, &self.delivery_pr(&original)?)
    }

    fn delivery_target_head(&self, r: &ChangeRequestParams) -> Result<String> {
        // PR.base.sha can remain the creation snapshot while the branch moves.
        // Read the actual branch. Unprotected targets additionally compare
        // beforeOid on the server; protected targets retain their merge rules.
        let branch = self.delivery_target(&r.repository, &r.base_branch)?;
        Ok(Self::delivery_branch_head(&branch)?.into())
    }
    fn delivery_branch_head(branch: &Value) -> Result<&str> {
        let head = branch["commit"]["sha"]
            .as_str()
            .ok_or_else(|| err("adapter_contract", "目标分支缺少实际提交"))?;
        require(
            head.len() == 40 && head.bytes().all(|v| v.is_ascii_hexdigit()),
            "目标分支实际提交无效",
        )?;
        Ok(head)
    }
    pub(crate) fn delivery_ensure(
        &self,
        r: &ChangeRequestParams,
        inspect: bool,
        creation: Option<&ChangeRequestCreation>,
    ) -> Result<Option<ChangeRequestReceipt>> {
        self.delivery_request(r)?;
        if let Some(creation) = creation {
            creation.validate(r)?;
        }
        if r.number.is_some() {
            return self.receipt(r, &self.delivery_pr(r)?).map(Some);
        }
        let rows = self.delivery_api("GET", &pulls_query(r), None)?;
        let rows = rows
            .as_array()
            .ok_or_else(|| err("adapter_contract", "PR 列表无效"))?;
        require(rows.len() < 100, "交付 PR 列表未完整读取，不推测归属")?;
        let marker = r.marker();
        let mut matching = None;
        for row in rows {
            let body = match row.get("body") {
                Some(Value::String(s)) => s.as_str(),
                Some(Value::Null) => "",
                _ => return Err(err("adapter_contract", "PR 列表缺少正文，无法核对归属")),
            };
            if body.contains(&marker) {
                require(
                    r.owns_body(body) && matching.is_none(),
                    "当前交付的 PR 标记有歧义，不推测归属",
                )?;
                matching = Some(row);
            }
        }
        if let Some(row) = matching {
            return self.listed_receipt(r, row).map(Some);
        }
        if inspect {
            return Ok(None);
        }
        let row = {
            require(
                !DeliveryBranch::is(&r.head_branch, WorkspaceSlotKind::Candidate)
                    || r.projection.is_some(),
                "历史 candidates 发布不能新建 PR；请以原开发分支重新发布",
            )
            .map_err(|error| error.technical_not_applied())?;
            require(
                rows.iter().all(|row| row["state"] == "closed"),
                "此源分支存在未确认关闭的其他 PR，请先核对归属",
            )
            .map_err(|error| error.technical_not_applied())?;
            let branch = self.delivery_api(
                "GET",
                &format!(
                    "repos/{}/branches/{}",
                    r.repository,
                    segment(&r.head_branch)
                ),
                None,
            )?;
            require(
                branch["commit"]["sha"] == r.candidate,
                "源分支已变化，不能用旧版本创建 PR",
            )
            .map_err(|error| error.technical_not_applied())?;
            let body = if let Some(creation) = creation {
                json!(creation)
            } else {
                let source = r
                    .projection
                    .as_ref()
                    .map_or(r.candidate.as_str(), |p| p.source_revision.as_str());
                let publication = r.projection.as_ref().map_or_else(
                || "The Task source branch is used directly; its exact PR test-merge commit is retained in the owning DevDesk workflow.".to_owned(),
                |p| format!("A code-only Feature delivery is used. Workflow validation changes are excluded at: {}. The original Feature and Task branches retain their materials.", p.validation_paths.join(", ")));
                json!({"title":format!("DevDesk delivery {}",r.merge),
                "head":r.head_branch,"base":r.base_branch,"body":format!("{}\n\nSource revision: `{source}`\nDelivery revision: `{}`\nValidated target: `{}`\n\n{publication}\n\nReviews, exact test receipts and the final Human decision remain bound to these versions. Existing repository merge requirements apply.",r.marker(),r.candidate,r.expected_target)})
            };
            self.delivery_api("POST", &format!("repos/{}/pulls", r.repository), Some(body))?
        };
        self.receipt(r, &row).map(Some)
    }
    fn legacy_request(
        &self,
        request: &ChangeRequestParams,
        inspect: bool,
    ) -> Result<Option<ChangeRequestReceipt>> {
        if request.number.is_some() {
            return self.receipt(request, &self.delivery_pr(request)?).map(Some);
        }
        let rows = self.delivery_api("GET", &pulls_query(request), None)?;
        let rows = rows
            .as_array()
            .ok_or_else(|| blocked("GitHub PR 列表结构不完整"))?;
        require(rows.len() <= 1, "旧版发布 PR 列表不唯一或分页不完整")?;
        if let Some(row) = rows.first() {
            return self.listed_receipt(request, row).map(Some);
        }
        if inspect {
            return Ok(None);
        }
        require(
            !DeliveryBranch::is(&request.head_branch, WorkspaceSlotKind::Candidate),
            "历史 candidates PR 仅支持核对；请从原开发分支发布",
        )
        .map_err(|error| error.technical_not_applied())?;
        let source = self.delivery_target(&request.repository, &request.head_branch)?;
        let base = self.delivery_target(&request.repository, &request.base_branch)?;
        require(
            source["name"] == request.head_branch
                && base["name"] == request.base_branch
                && source["commit"]["sha"] == request.candidate
                && base["commit"]["sha"] == request.expected_target,
            "GitHub 源或目标已改变；请重新验证原候选",
        )
        .map_err(|error| error.technical_not_applied())?;
        let row = self.delivery_api(
            "POST",
            &format!("repos/{}/pulls", request.repository),
            Some(json!({
                "title": format!("DevDesk delivery {}", request.merge),
                "head": request.head_branch, "base": request.base_branch,
                "body": format!("{}\n\nFrozen candidate: {}", request.marker(), request.candidate),
            })),
        )?;
        let receipt = self.receipt(request, &row)?;
        require(
            receipt.base == request.expected_target,
            "创建时目标发生变化；请在 GitHub 核对原 PR",
        )
        .map_err(|error| error.technical_unknown())?;
        Ok(Some(receipt))
    }

    pub(crate) fn delivery_report_status(
        &self,
        r: &ChangeRequestMergeRequest,
        inspect: bool,
    ) -> Result<Option<Value>> {
        self.validate_merge_candidate(r)?;
        let pr = self.delivery_pr(&r.request)?;
        let receipt = self.receipt(&r.request, &pr)?;
        let awaiting_merge_receipt = if receipt.merged {
            false
        } else {
            let target = self.delivery_target_head(&r.request)?;
            if target != r.request.expected_target && target != tested_merge_revision(r) {
                return Err(
                    err("stale_target", "目标已变化，旧回归和批准失效").technical_not_applied()
                );
            }
            target == tested_merge_revision(r)
        };
        let description = r.merge_revision.as_ref().map_or_else(
            || format!("DevDesk tested tree {}", r.tree),
            |revision| format!("DevDesk tested merge {revision} tree {}", r.tree),
        );
        if inspect || awaiting_merge_receipt {
            let rows = self.delivery_api(
                "GET",
                &format!(
                    "repos/{}/commits/{}/statuses?per_page=100",
                    r.request.repository, r.request.candidate
                ),
                None,
            )?;
            let rows = rows
                .as_array()
                .ok_or_else(|| err("adapter_contract", "状态列表无效"))?;
            let found = rows.iter().find(|v| v["context"] == CHECK);
            return Ok(found
                .filter(|v| v["state"] == "success" && v["description"] == description)
                .cloned());
        }
        self.delivery_api(
            "POST",
            &format!(
                "repos/{}/statuses/{}",
                r.request.repository, r.request.candidate
            ),
            Some(json!({"state":"success","context":CHECK,"description":description})),
        )
        .map(Some)
    }
    pub(crate) fn delivery_ready(&self, r: &ChangeRequestMergeRequest) -> Result<bool> {
        self.validate_merge_candidate(r)?;
        let row = self.delivery_pr(&r.request)?;
        let receipt = self.receipt(&r.request, &row)?;
        if receipt.merged {
            return Ok(true);
        }
        let target = self.delivery_target_head(&r.request)?;
        if target == tested_merge_revision(r) {
            // Fast-forward has applied. Wait for GitHub to report the PR as merged.
            return Ok(false);
        }
        if target != r.request.expected_target {
            return Err(
                err("stale_target", "目标已推进，必须重新合并回归及审核").technical_not_applied()
            );
        }
        Ok(self.candidate_ci_ready(&r.request)?
            && row["mergeable"] == true
            && ["clean", "unstable"].contains(&row["mergeable_state"].as_str().unwrap_or("")))
    }
    pub(crate) fn delivery_merge(
        &self,
        r: &ChangeRequestMergeRequest,
        inspect: bool,
    ) -> Result<Option<ChangeRequestReceipt>> {
        self.validate_merge_candidate(r)?;
        let mut row = self.delivery_pr(&r.request)?;
        let mut receipt = self.receipt(&r.request, &row)?;
        let previously_merged = receipt.merged;
        let linear = r.merge_revision.is_none();
        if !receipt.merged {
            let branch = self.delivery_target(&r.request.repository, &r.request.base_branch)?;
            let target = Self::delivery_branch_head(&branch)?;
            if target == tested_merge_revision(r) {
                // The exact CAS may already be committed while GitHub is still
                // updating the PR's indirect-merge observation. Never write again.
                return Ok(None);
            }
            if target != r.request.expected_target {
                return Err(err(
                    "stale_target",
                    format!(
                        "PR {} 未合入，候选 {} 的目标已从 {} 变为 {}",
                        receipt.number, receipt.head, r.request.expected_target, target
                    ),
                )
                .technical_not_applied());
            }
            if inspect {
                return Ok(None);
            }
            // A new run can supersede a green result between polling and the write grant.
            if !self.candidate_ci_ready(&r.request)? {
                return Err(err(
                    "domain_ci_blocked",
                    "GitHub Actions 已重新运行，待通过后重试本次合入",
                )
                .technical_not_applied());
            }
            require(row["mergeable"] == true && ["clean","unstable"].contains(&row["mergeable_state"].as_str().unwrap_or("")),"GitHub 现有合并规则尚未满足；等待 required checks、评审或其他仓库门禁")
                .map_err(|error|error.technical_not_applied().with_context("GitHub PR merge gates",json!({"repository":r.request.repository,"number":receipt.number,"mergeable":row["mergeable"],"mergeable_state":row["mergeable_state"]})))?;
            if branch["protected"] == false {
                self.advance_unprotected_target(&r.request,tested_merge_revision(r)).map_err(|error| {
                    if error.code == "remote_gate_blocked"
                        && let Ok(target) = self.delivery_target_head(&r.request)
                        && target != r.request.expected_target && target != tested_merge_revision(r)
                    {
                        return err("stale_target", "目标分支在原子推进前已变化，需要刷新合并回归及审核")
                            .technical_not_applied().with_context("GitHub target CAS rejection",json!({"original_error":error,"expected_target":r.request.expected_target,"actual_target":target,"candidate":r.request.candidate}));
                    }
                    error
                })?;
                row = self.delivery_pr(&r.request)?;
                receipt = self.receipt(&r.request, &row)?;
                if !receipt.merged {
                    return Ok(None);
                }
            } else {
                require(branch["protected"] == true, "不能确认目标分支的保护状态")
                    .map_err(|error| error.technical_not_applied())?;
                let reply = self
                    .delivery_api(
                        "PUT",
                        &format!(
                            "repos/{}/pulls/{}/merge",
                            r.request.repository, receipt.number
                        ),
                        Some(json!({"sha":r.request.candidate,"merge_method":if linear { "rebase" } else { "merge" }})),
                    )
                    .map_err(|error| {
                        if error.code == "remote_gate_blocked"
                            && let Ok(current) = self.delivery_pr(&r.request)
                            && let Ok(observed) = self.receipt(&r.request, &current)
                            && let Ok(target) = self.delivery_target_head(&r.request)
                            && !observed.merged
                            && target != r.request.expected_target
                        {
                            return err("stale_target", "服务端拒绝了目标竞争后的陈旧合入")
                                .technical_not_applied();
                        }
                        error
                    })?;
                require(reply["merged"] == true, "GitHub 没有确认合入")?;
                row = self.delivery_pr(&r.request)?;
                receipt = self.receipt(&r.request, &row)?;
            }
        }
        require(receipt.merged, "PR 合入观察未确认")?;
        let revision = receipt
            .merge_commit
            .as_ref()
            .ok_or_else(|| err("needs_reconciliation", "合入缺少实际提交"))?;
        let commit = self.delivery_api(
            "GET",
            &format!("repos/{}/git/commits/{revision}", r.request.repository),
            None,
        )?;
        let parents = commit["parents"]
            .as_array()
            .ok_or_else(|| err("adapter_contract", "合入父提交缺失"))?;
        // GitHub rebase recreates the commit. The observed PR receipt binds
        // the new SHA to this candidate; parent and tree prove the tested diff.
        let rebased = linear && parents.len() == 1;
        // Read old completed merge-commit receipts across upgrades.
        let merge_commit = (!linear || previously_merged)
            && parents.len() == 2
            && parents[1]["sha"] == r.request.candidate;
        require(
            commit["tree"]["sha"] == r.tree
                && parents
                    .first()
                    .is_some_and(|p| p["sha"] == r.request.expected_target)
                && (rebased || merge_commit),
            "远端合入的父提交/tree 与已验候选不一致，保留原始事实",
        )
        .map_err(|error| error.technical_unknown())?;
        Ok(Some(receipt))
    }
}

fn tested_merge_revision(request: &ChangeRequestMergeRequest) -> &str {
    request
        .merge_revision
        .as_deref()
        .unwrap_or(&request.request.candidate)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn branch_rules_plan_error_is_distinct_from_permission_failure() {
        let endpoint = "repos/owner/repo/rules/branches/main?per_page=100";
        let mut body = json!({"status":"403",
            "message":"Upgrade to GitHub Pro or make this repository public to enable this feature."});
        assert!(private_rules_unavailable("GET", endpoint, &body));
        assert!(!private_rules_unavailable("PUT", endpoint, &body));
        assert!(!private_rules_unavailable(
            "GET",
            "repos/owner/repo/rulesets/1",
            &body
        ));
        body["message"] = json!("Resource not accessible by personal access token");
        assert!(!private_rules_unavailable("GET", endpoint, &body));
    }
    use std::cell::{Cell, RefCell};
    fn request() -> ChangeRequestParams {
        let merge = uuid::Uuid::new_v4().to_string();
        ChangeRequestParams {
            repository: "owner/repo".into(),
            project: uuid::Uuid::new_v4().to_string(),
            head_branch: format!("devdesk/candidates/{merge}"),
            merge,
            base_branch: "main".into(),
            candidate: "a".repeat(40),
            expected_target: "b".repeat(40),
            number: Some(7),
            projection: None,
        }
    }
    #[test]
    fn scoped_publication_is_bound_to_the_exact_connected_target_before_any_remote_call() {
        let mut r = request();
        let target = "sandbox/rehearsal-a";
        let other = "sandbox/rehearsal-b";
        assert!(DeliveryBranch::namespace_for(&json!({"branch_namespace":target}), other).is_err());
        assert!(DeliveryBranch::namespace_for(&json!({"branch_namespace":target}), target).is_ok());
        for invalid in [
            "main",
            "owner/../other",
            "test/.private",
            "team/test.lock",
            "team/*",
        ] {
            assert!(!DeliveryBranch::valid_namespace(invalid));
        }
        let feature =
            DeliveryBranch::named(target, WorkspaceSlotKind::Primary, &r.project).unwrap();
        let task = DeliveryBranch::named(target, WorkspaceSlotKind::Child, &r.merge).unwrap();
        let projection =
            DeliveryBranch::named(target, WorkspaceSlotKind::Candidate, &r.merge).unwrap();
        let api = |_: &str, _: &str, _: Option<Value>| {
            panic!("cross-scope request must never reach the remote")
        };
        for (head, base) in [
            (&feature, target),
            (&task, feature.as_str()),
            (&projection, target),
        ] {
            r.head_branch = head.clone();
            r.base_branch = base.into();
            assert!(r.valid_delivery_branch());
            for wrong in ["main", other, &base.replace(target, other)] {
                r.base_branch = wrong.into();
                assert!(!r.valid_delivery_branch());
                assert!(DeliveryClient { api: &api }.delivery_request(&r).is_err());
            }
        }
    }
    fn pr(request: &ChangeRequestParams, merged: bool, state: &str) -> Value {
        json!({"number":7,"state":if merged {"closed"} else {"open"},"draft":false,"html_url":"https://github.com/owner/repo/pull/7","body":request.marker(),"head":{"repo":{"full_name":request.repository},"ref":request.head_branch,"sha":request.candidate},"base":{"repo":{"full_name":request.repository},"ref":request.base_branch,"sha":request.expected_target},"merged":merged,"merge_commit_sha":if merged {Some(request.candidate.clone())} else {None},"mergeable":true,"mergeable_state":state})
    }
    fn candidate(request: &ChangeRequestParams) -> Value {
        json!({"parents":[{"sha":request.expected_target}],"tree":{"sha":"tested-tree"}})
    }
    fn domain_merge() -> ChangeRequestMergeRequest {
        let mut request = request();
        request.projection = Some(DeliveryProjection {
            source_revision: "f".repeat(40),
            target_revision: request.expected_target.clone(),
            validation_paths: vec![],
            domain_package_path: Some(".".into()),
        });
        ChangeRequestMergeRequest {
            request,
            tree: "tested-tree".into(),
            merge_revision: None,
        }
    }
    fn ci_run(id: u64, branch: &str, sha: &str, event: &str) -> Value {
        json!({"id":id,"run_attempt":2,"status":"completed","conclusion":"success",
          "event":event,"head_branch":branch,"head_sha":sha,"pull_requests":[],
          "head_repository":{"full_name":"owner/repo"},"path":".github/workflows/devdesk.yml"})
    }
    fn ci_job(run: u64, sha: &str) -> Value {
        json!({"id":42,"name":"ci","run_id":run,"run_attempt":2,"head_sha":sha,"status":"completed","conclusion":"success"})
    }

    #[test]
    fn one_successful_candidate_run_is_enough_and_is_rechecked_before_writing() {
        let merge = domain_merge();
        let r = &merge.request;
        let push = ci_run(1, &r.head_branch, &r.candidate, "push");
        let pull = ci_run(2, &r.head_branch, &r.candidate, "pull_request");
        let runs = RefCell::new(Vec::<Value>::new());
        let state = Cell::new("unstable");
        let api = |method: &str, path: &str, _: Option<Value>| {
            assert_eq!(method, "GET", "no remote write permitted: {path}");
            match path {
                p if p.contains("/git/commits/") => Ok(candidate(r)),
                "repos/owner/repo/pulls/7" => Ok(pr(r, false, state.get())),
                "repos/owner/repo/branches/main" => {
                    Ok(json!({"protected":false,"commit":{"sha":r.expected_target}}))
                }
                p if p.contains("/actions/runs?") => {
                    assert!(p.contains(&format!("head_sha={}&", r.candidate)));
                    Ok(json!({"total_count":runs.borrow().len(),"workflow_runs":*runs.borrow()}))
                }
                "repos/owner/repo/actions/runs/1/attempts/2/jobs" => {
                    Ok(json!({"jobs":[ci_job(1,&r.candidate)]}))
                }
                "repos/owner/repo/actions/runs/2/attempts/2/jobs" => {
                    Ok(json!({"jobs":[ci_job(2,&r.candidate)]}))
                }
                _ => panic!("unexpected {path}"),
            }
        };
        let client = DeliveryClient { api: &api };
        // No run yet: wait. Either event alone is one successful run.
        assert!(!client.delivery_ready(&merge).unwrap());
        for only in [&push, &pull] {
            *runs.borrow_mut() = vec![only.clone()];
            assert!(client.delivery_ready(&merge).unwrap());
        }
        // A check required by branch protection still blocks a green run.
        state.set("blocked");
        assert!(!client.delivery_ready(&merge).unwrap());
        state.set("unstable");
        // Another pull request, branch, workflow or repository does not count.
        for (key, value) in [
            ("pull_requests", json!([{"number":8}])),
            ("head_branch", json!("devdesk/candidates/other")),
            ("path", json!(".github/workflows/unrelated.yml")),
            ("head_repository", json!({"full_name":"fork/repo"})),
        ] {
            let mut other = pull.clone();
            other[key] = value;
            *runs.borrow_mut() = vec![other];
            assert!(!client.delivery_ready(&merge).unwrap(), "{key}");
        }
        // The pull request run decides when both exist, and its rerun
        // supersedes the earlier result.
        let mut newer = pull.clone();
        newer["id"] = json!(3);
        newer["status"] = json!("in_progress");
        *runs.borrow_mut() = vec![push.clone(), pull, newer.clone()];
        assert!(!client.delivery_ready(&merge).unwrap());
        assert_eq!(
            client.delivery_merge(&merge, false).unwrap_err().code,
            "domain_ci_blocked"
        );
        for conclusion in ["failure", "cancelled", "skipped", "timed_out", "neutral"] {
            newer["status"] = json!("completed");
            newer["conclusion"] = json!(conclusion);
            runs.borrow_mut()[2] = newer.clone();
            let e = client.delivery_ready(&merge).unwrap_err();
            assert!(e.message.contains(conclusion));
            assert_eq!(
                e.execution_failure.unwrap().effect,
                ExecutionFailureEffect::NotApplied
            );
            assert_eq!(
                client.delivery_merge(&merge, false).unwrap_err().code,
                "domain_ci_blocked"
            );
        }
        // A superseded branch run neither blocks nor repeats the pull request's.
        runs.borrow_mut().pop();
        runs.borrow_mut()[0]["conclusion"] = json!("failure");
        assert!(client.delivery_ready(&merge).unwrap());
    }

    #[test]
    fn published_ci_accepts_any_successful_run_of_the_exact_commit() {
        let revision = "e".repeat(40);
        let head = "devdesk/candidates/a";
        let check = |rows: Vec<Value>, job: Option<Value>, by: Option<(&str, u64)>| {
            let api = |method: &str, path: &str, _: Option<Value>| {
                assert_eq!(method, "GET");
                if path == format!("repos/owner/repo/actions/runs?head_sha={revision}&per_page=100")
                {
                    return Ok(json!({"workflow_runs":rows,"total_count":rows.len()}));
                }
                let run = path
                    .strip_prefix("repos/owner/repo/actions/runs/")
                    .and_then(|p| p.strip_suffix("/attempts/2/jobs"))
                    .unwrap()
                    .parse()
                    .unwrap();
                Ok(json!({"jobs":[job.clone().unwrap_or_else(|| ci_job(run, &revision))]}))
            };
            DeliveryClient { api: &api }.domain_ci(
                "owner/repo",
                &revision,
                actions::CiSubject::Published {
                    branch: "main",
                    delivered_by: by,
                },
            )
        };
        let target = ci_run(9, "main", &revision, "push");
        let pull = ci_run(7, head, &revision, "pull_request");
        let by = Some((head, 7));
        // A fast-forwarded target is the tested commit: its pull request run
        // counts whatever the target's own duplicate run is doing.
        for state in ["queued", "completed"] {
            let mut duplicate = target.clone();
            duplicate["status"] = json!(state);
            duplicate["conclusion"] = json!("failure");
            let proof = check(vec![duplicate, pull.clone()], None, by)
                .unwrap()
                .unwrap();
            assert_eq!(proof["branch"], "main");
            assert_eq!(proof["runs"][0]["event"], "pull_request");
            assert_eq!(proof["runs"][0]["branch"], head);
        }
        // A merge that made a new commit has only the target branch's run.
        let proof = check(vec![target.clone()], None, by).unwrap().unwrap();
        assert_eq!(proof["sha"], revision);
        assert_eq!(proof["runs"][0]["attempt"], 2);
        let mut waiting = target.clone();
        waiting["status"] = json!("in_progress");
        assert!(check(vec![waiting], None, by).unwrap().is_none());
        let mut failed = target.clone();
        failed["conclusion"] = json!("failure");
        assert_eq!(
            check(vec![failed], None, by).unwrap_err().code,
            "domain_ci_failed"
        );
        assert!(check(vec![], None, by).unwrap().is_none());
        // Without a known pull request its run needs the target as its base.
        assert!(check(vec![pull.clone()], None, None).unwrap().is_none());
        let mut based = pull;
        based["pull_requests"] = json!([{"number":7,"base":{"ref":"main"}}]);
        assert!(check(vec![based], None, None).unwrap().is_some());
        for (key, value) in [
            ("head_sha", json!("a".repeat(40))),
            ("head_branch", json!("devdesk/candidates/other")),
            ("event", json!("schedule")),
            ("path", json!(".github/workflows/unrelated.yml")),
            ("head_repository", json!({"full_name":"fork/repo"})),
        ] {
            let mut row = target.clone();
            row[key] = value;
            assert!(check(vec![row], None, by).unwrap().is_none(), "{key}");
        }
        for (key, value) in [
            ("name", json!("other")),
            ("conclusion", json!("skipped")),
            ("head_sha", json!("a".repeat(40))),
            ("run_id", json!(8)),
            ("run_attempt", json!(1)),
        ] {
            let mut invalid = ci_job(9, &revision);
            invalid[key] = value;
            assert!(
                check(vec![target.clone()], Some(invalid), by).is_err(),
                "{key}"
            );
        }
    }

    #[test]
    fn unreadable_domain_ci_fails_closed_but_does_not_block_merge_observation_or_generic_delivery()
    {
        let merge = domain_merge();
        let r = &merge.request;
        let api = |method: &str, path: &str, _: Option<Value>| match (method, path) {
            ("GET", p) if p.contains("/actions/") => Err(err("forbidden", "denied")),
            ("GET", p) if p.contains("/git/commits/") => Ok(candidate(r)),
            ("GET", "repos/owner/repo/pulls/7") => Ok(pr(r, true, "clean")),
            _ => panic!("unexpected {method} {path}"),
        };
        let client = DeliveryClient { api: &api };
        assert_eq!(
            client.candidate_ci_ready(r).unwrap_err().code,
            "domain_ci_blocked"
        );
        assert!(client.delivery_merge(&merge, true).unwrap().unwrap().merged);
        let mut ordinary = r.clone();
        ordinary.projection.as_mut().unwrap().domain_package_path = None;
        assert!(client.candidate_ci_ready(&ordinary).unwrap());
    }
    #[test]
    fn d10_ambiguous_or_inactive_pr_details_never_reach_a_write() {
        let request = request();
        let marker = request.marker();
        let merge = ChangeRequestMergeRequest {
            request: request.clone(),
            tree: "tested-tree".into(),
            merge_revision: None,
        };
        for (field, value) in [
            ("body", json!(format!("quoted {marker}"))),
            ("body", json!(format!("{marker} appended"))),
            ("body", json!(format!("{marker}\n{marker}"))),
            (
                "body",
                json!(format!(
                    "{marker}\n<!-- devdesk:project=other:merge=other -->"
                )),
            ),
            ("number", json!(0)),
            ("draft", json!(true)),
            ("draft", Value::Null),
            ("state", json!("closed")),
            ("state", Value::Null),
            ("merged", Value::Null),
            ("merged", json!("false")),
            ("merged", json!(true)),
            ("merged_at", json!("2026-01-01T00:00:00Z")),
        ] {
            let mut row = pr(&request, false, "clean");
            if value.is_null() {
                row.as_object_mut().unwrap().remove(field);
            } else {
                row[field] = value;
            }
            let api = |method: &str, endpoint: &str, _: Option<Value>| match (method, endpoint) {
                ("GET", path) if path.contains("/git/commits/") => Ok(candidate(&request)),
                ("GET", "repos/owner/repo/pulls/7") => Ok(row.clone()),
                _ => panic!("ambiguous {field} must stop before {method} {endpoint}"),
            };
            let client = DeliveryClient { api: &api };
            assert!(client.delivery_ensure(&request, false, None).is_err());
            assert!(client.delivery_candidate(&request).is_err());
            assert!(client.delivery_ready(&merge).is_err());
            assert!(client.delivery_merge(&merge, false).is_err());
            assert!(client.delivery_report_status(&merge, false).is_err());
        }
        let mut merged = pr(&request, true, "clean");
        merged["merge_commit_sha"] = Value::Null;
        assert!(GitHubPullRequests::receipt(&request, &merged).is_err());
    }

    #[test]
    fn d10_pr_list_only_locates_one_marker_and_detail_must_confirm_the_same_number() {
        let mut request = request();
        request.number = None;
        request.head_branch = format!("devdesk/features/{}", uuid::Uuid::new_v4());
        let marker = request.marker();
        let listed = json!({"number":7,"body":format!("title\r\n{marker}\r\nnotes")});
        let read = |rows: Value, detail: Value| {
            let api = |method: &str, endpoint: &str, _: Option<Value>| match (method, endpoint) {
                ("GET", path) if path.contains("/git/commits/") => Ok(candidate(&request)),
                ("GET", path) if path.contains("/pulls?") => Ok(rows.clone()),
                ("GET", "repos/owner/repo/pulls/7") => Ok(detail.clone()),
                _ => panic!("list reconciliation must not attempt {method} {endpoint}"),
            };
            DeliveryClient { api: &api }.delivery_ensure(&request, false, None)
        };
        let open = pr(&request, false, "clean");
        let closed = pr(&request, true, "clean");
        assert!(!read(json!([listed]), open.clone()).unwrap().unwrap().merged);
        assert!(read(json!([listed]), closed).unwrap().unwrap().merged);
        let mut replaced = open.clone();
        replaced["number"] = json!(8);
        assert!(read(json!([listed]), replaced).is_err());
        let mut withdrawn = open.clone();
        withdrawn["state"] = json!("closed");
        assert!(read(json!([listed]), withdrawn).is_err());
        for rows in [
            json!([listed, listed]),
            json!([{"number":7,"body":format!("{marker}\n{marker}"),"state":"closed"}]),
            json!([{"number":7,"body":format!("note: {marker}"),"state":"closed"}]),
            json!([{"number":7,"body":"other"}]),
            json!([{"number":7,"state":"closed"}]),
        ] {
            assert!(read(rows, open.clone()).is_err());
        }
    }

    #[test]
    fn legacy_pr_encodes_query_checks_exact_refs_and_recovers_without_reposting() {
        let mut request = request();
        request.number = None;
        request.head_branch = format!("devdesk/features/{}", uuid::Uuid::new_v4());
        request.base_branch = "release/A&B+%#".into();
        let created = Cell::new(false);
        let gets = RefCell::new(Vec::new());
        let expected_query = format!(
            "repos/owner/repo/pulls?state=all&head=owner%3Adevdesk%2Ffeatures%2F{}&base=release%2FA%26B%2B%25%23&per_page=100",
            request.head_branch.split('/').next_back().unwrap(),
        );
        let api = |method: &str, endpoint: &str, body: Option<Value>| match (method, endpoint) {
            ("GET", path) if path == expected_query => {
                if created.get() {
                    Ok(json!([{"number":7}]))
                } else {
                    Ok(json!([]))
                }
            }
            ("GET", "repos/owner/repo/pulls/7") => {
                let mut row = pr(&request, false, "clean");
                row["user"] = json!({"login":"release-robot","id":17});
                Ok(row)
            }
            ("GET", path) => {
                gets.borrow_mut().push(path.to_owned());
                if path.ends_with("release%2FA%26B%2B%25%23") {
                    Ok(json!({"name":request.base_branch,"commit":{"sha":request.expected_target}}))
                } else {
                    Ok(json!({"name":request.head_branch,"commit":{"sha":request.candidate}}))
                }
            }
            ("POST", "repos/owner/repo/pulls") => {
                assert!(!created.replace(true));
                let body = body.unwrap();
                assert_eq!(body["head"], request.head_branch);
                assert_eq!(body["base"], request.base_branch);
                Err(err("needs_reconciliation", "response lost").technical_unknown())
            }
            _ => panic!("unexpected {method} {endpoint}"),
        };
        let client = DeliveryClient { api: &api };
        assert!(client.legacy_request(&request, true).unwrap().is_none());
        assert_eq!(
            client.legacy_request(&request, false).unwrap_err().code,
            "needs_reconciliation"
        );
        assert_eq!(gets.borrow().len(), 2);
        let receipt = client.legacy_request(&request, true).unwrap().unwrap();
        assert_eq!(receipt.number, 7);
        assert_eq!(receipt.author.unwrap().login, "release-robot");
        let mut wrong = pr(&request, false, "clean");
        wrong["base"]["ref"] = json!("release/other");
        assert!(client.receipt(&request, &wrong).is_err());
    }

    #[test]
    fn pr_creation_and_lost_receipt_recovery_never_require_or_write_branch_protection() {
        for protected in [false, true] {
            let mut request = request();
            request.number = None;
            request.head_branch = format!("devdesk/features/{}", uuid::Uuid::new_v4());
            let exists = Cell::new(false);
            let writes = RefCell::new(Vec::new());
            let creation = ChangeRequestCreation {
                title: "Packaged delivery".into(),
                body: format!("{}\n\nFrozen candidate", request.marker()),
                head: request.head_branch.clone(),
                base: request.base_branch.clone(),
            };
            let api = |method: &str, endpoint: &str, input: Option<Value>| match (method, endpoint)
            {
                ("GET", "repos/owner/repo/branches/main") => {
                    Ok(json!({"protected":protected,"commit":{"sha":request.expected_target}}))
                }
                ("GET", endpoint) if endpoint.contains("/branches/devdesk%2Ffeatures%2F") => {
                    Ok(json!({"commit":{"sha":request.candidate}}))
                }
                ("GET", endpoint) if endpoint.contains("/git/commits/") => Ok(candidate(&request)),
                ("GET", endpoint) if endpoint.contains("pulls?state=all") => Ok(if exists.get() {
                    json!([pr(&request, false, "blocked")])
                } else {
                    json!([])
                }),
                ("GET", "repos/owner/repo/pulls/7") => Ok(pr(&request, false, "blocked")),
                ("POST", "repos/owner/repo/pulls") => {
                    assert_eq!(input.unwrap(), json!(creation));
                    writes.borrow_mut().push(endpoint.to_owned());
                    exists.set(true);
                    Ok(pr(&request, false, "blocked"))
                }
                _ => panic!("unexpected request {method} {endpoint}"),
            };
            let client = DeliveryClient { api: &api };
            assert_eq!(
                client.delivery_target("owner/repo", "main").unwrap()["protected"],
                protected
            );
            assert!(
                client
                    .delivery_ensure(&request, true, Some(&creation))
                    .unwrap()
                    .is_none()
            );
            let created = client
                .delivery_ensure(&request, false, Some(&creation))
                .unwrap()
                .unwrap();
            let recovered = client
                .delivery_ensure(&request, true, Some(&creation))
                .unwrap()
                .unwrap();
            let repeated = client
                .delivery_ensure(&request, false, Some(&creation))
                .unwrap()
                .unwrap();
            assert_eq!(created.number, recovered.number);
            assert_eq!(created.number, repeated.number);
            assert_eq!(writes.borrow().as_slice(), &["repos/owner/repo/pulls"]);
        }
    }
    #[test]
    fn reused_source_branch_recovers_only_its_own_delivery_pr() {
        let mut request = request();
        request.number = None;
        request.head_branch = format!("devdesk/features/{}", uuid::Uuid::new_v4());
        let mut unrelated = pr(&request, true, "clean");
        unrelated["number"] = json!(6);
        unrelated["body"] = json!("A historical delivery with a different marker");
        unrelated["state"] = json!("closed");
        let api = |method: &str, endpoint: &str, _: Option<Value>| match (method, endpoint) {
            ("GET", endpoint) if endpoint.contains("/git/commits/") => Ok(candidate(&request)),
            ("GET", endpoint) if endpoint.contains("pulls?state=all") => {
                Ok(json!([unrelated, pr(&request, false, "clean")]))
            }
            ("GET", "repos/owner/repo/pulls/7") => Ok(pr(&request, false, "clean")),
            _ => panic!("recovery must not write: {method} {endpoint}"),
        };
        let client = DeliveryClient { api: &api };
        assert_eq!(
            client
                .delivery_ensure(&request, true, None)
                .unwrap()
                .unwrap()
                .number,
            7
        );
    }
    #[test]
    fn an_existing_required_gate_blocks_merge_without_changing_rules_or_using_a_bypass() {
        let request = request();
        let api = |method: &str, endpoint: &str, _: Option<Value>| match (method, endpoint) {
            ("GET", endpoint) if endpoint.contains("/git/commits/") => Ok(candidate(&request)),
            ("GET", "repos/owner/repo/pulls/7") => Ok(pr(&request, false, "blocked")),
            ("GET", "repos/owner/repo/branches/main") => {
                Ok(json!({"protected":true,"commit":{"sha":request.expected_target}}))
            }
            _ => panic!("gate must prevent {method} {endpoint}"),
        };
        let client = DeliveryClient { api: &api };
        let merge = ChangeRequestMergeRequest {
            request: request.clone(),
            tree: "tested-tree".into(),
            merge_revision: None,
        };
        assert!(!client.delivery_ready(&merge).unwrap());
        let error = client.delivery_merge(&merge, false).unwrap_err();
        assert_eq!(
            error.execution_failure.unwrap().effect,
            ExecutionFailureEffect::NotApplied
        );
    }
    #[test]
    fn unprotected_merge_is_an_atomic_fast_forward_and_recovers_without_a_second_write() {
        let request = request();
        let merged = Cell::new(false);
        let writes = Cell::new(0);
        let api = |method: &str, endpoint: &str, input: Option<Value>| match (method, endpoint) {
            ("GET", endpoint) if endpoint.contains("/git/commits/") => Ok(candidate(&request)),
            ("GET", "repos/owner/repo/pulls/7") => Ok(pr(&request, merged.get(), "clean")),
            ("GET", "repos/owner/repo/branches/main") => Ok(
                json!({"protected":false,"commit":{"sha":if merged.get(){&request.candidate}else{&request.expected_target}}}),
            ),
            ("GET", "repos/owner/repo") => Ok(json!({"node_id":"repository-id"})),
            ("POST", "graphql") => {
                let input = input.unwrap();
                let update = &input["variables"]["input"]["refUpdates"][0];
                assert_eq!(update["beforeOid"], request.expected_target);
                assert_eq!(update["afterOid"], request.candidate);
                assert_eq!(update["force"], false);
                assert_eq!(update["name"], "refs/heads/main");
                writes.set(writes.get() + 1);
                merged.set(true);
                Ok(json!({"data":{"updateRefs":{"clientMutationId":request.merge}}}))
            }
            _ => panic!("unexpected request {method} {endpoint}"),
        };
        let client = DeliveryClient { api: &api };
        let merge = ChangeRequestMergeRequest {
            request: request.clone(),
            tree: "tested-tree".into(),
            merge_revision: None,
        };
        assert!(
            client
                .delivery_merge(&merge, false)
                .unwrap()
                .unwrap()
                .merged
        );
        assert!(client.delivery_merge(&merge, true).unwrap().unwrap().merged);
        assert_eq!(writes.get(), 1);
    }
    #[test]
    fn protected_merge_uses_existing_pr_rules_and_preserves_the_remote_rejection() {
        let request = request();
        let writes = Cell::new(0);
        let api = |method: &str, endpoint: &str, input: Option<Value>| match (method, endpoint) {
            ("GET", endpoint) if endpoint.contains("/git/commits/") => Ok(candidate(&request)),
            ("GET", "repos/owner/repo/pulls/7") => Ok(pr(&request, false, "clean")),
            ("GET", "repos/owner/repo/branches/main") => {
                Ok(json!({"protected":true,"commit":{"sha":request.expected_target}}))
            }
            ("PUT", "repos/owner/repo/pulls/7/merge") => {
                let input = input.unwrap();
                assert_eq!(
                    input,
                    json!({"sha":request.candidate,"merge_method":"rebase"})
                );
                writes.set(writes.get() + 1);
                Err(err(
                    "remote_gate_blocked",
                    "A repository rule requires another review",
                )
                .technical_not_applied())
            }
            _ => panic!("must not bypass a protected merge using {method} {endpoint}"),
        };
        let client = DeliveryClient { api: &api };
        let merge = ChangeRequestMergeRequest {
            request: request.clone(),
            tree: "tested-tree".into(),
            merge_revision: None,
        };
        let error = client.delivery_merge(&merge, false).unwrap_err();
        assert_eq!(error.code, "remote_gate_blocked");
        assert!(error.message.contains("another review"));
        assert_eq!(writes.get(), 1);
    }
    #[test]
    fn a_target_race_rejects_the_original_cas_without_a_force_push() {
        let request = request();
        let api = |method: &str, endpoint: &str, input: Option<Value>| match (method, endpoint) {
            ("GET", endpoint) if endpoint.contains("/git/commits/") => Ok(candidate(&request)),
            ("GET", "repos/owner/repo/pulls/7") => Ok(pr(&request, false, "clean")),
            ("GET", "repos/owner/repo/branches/main") => {
                Ok(json!({"protected":false,"commit":{"sha":request.expected_target}}))
            }
            ("GET", "repos/owner/repo") => Ok(json!({"node_id":"repository-id"})),
            ("POST", "graphql") => {
                let input = input.unwrap();
                assert_eq!(
                    input["variables"]["input"]["refUpdates"][0]["beforeOid"],
                    request.expected_target
                );
                Ok(
                    json!({"data":{"updateRefs":null},"errors":[{"type":"UNPROCESSABLE","message":"beforeOid no longer matches"}]}),
                )
            }
            _ => panic!("unexpected request {method} {endpoint}"),
        };
        let client = DeliveryClient { api: &api };
        let merge = ChangeRequestMergeRequest {
            request: request.clone(),
            tree: "tested-tree".into(),
            merge_revision: None,
        };
        let error = client.delivery_merge(&merge, false).unwrap_err();
        assert_eq!(error.code, "remote_gate_blocked");
        assert_eq!(
            error.execution_failure.as_ref().unwrap().effect,
            ExecutionFailureEffect::NotApplied
        );
        assert!(!error.context.is_empty());
    }
    #[test]
    fn main_advancing_after_validation_blocks_old_candidate_and_reuses_owned_pr() {
        let approved = request();
        let mut refreshed = approved.clone();
        refreshed.expected_target = "c".repeat(40);
        refreshed.candidate = "d".repeat(40);
        let opened = Cell::new(false);
        let writes = Cell::new(0);
        let api = |method: &str, endpoint: &str, _: Option<Value>| match (method, endpoint) {
            ("GET", "repos/owner/repo/branches/main") => {
                Ok(json!({"protected":false,"commit":{"sha":refreshed.expected_target}}))
            }
            ("GET", "repos/owner/repo/pulls/7") => Ok(pr(
                if opened.get() { &refreshed } else { &approved },
                false,
                "clean",
            )),
            ("GET", endpoint)
                if endpoint.ends_with(&format!("/git/commits/{}", approved.candidate)) =>
            {
                Ok(candidate(&approved))
            }
            ("GET", endpoint)
                if endpoint.ends_with(&format!("/git/commits/{}", refreshed.candidate)) =>
            {
                Ok(candidate(&refreshed))
            }
            ("POST" | "PUT" | "PATCH", _) => {
                writes.set(writes.get() + 1);
                panic!("stale approval or duplicate PR attempted {method} {endpoint}");
            }
            _ => panic!("unexpected {method} {endpoint}"),
        };
        let client = DeliveryClient { api: &api };
        let merge = ChangeRequestMergeRequest {
            request: approved.clone(),
            tree: "tested-tree".into(),
            merge_revision: None,
        };
        assert_eq!(
            client.delivery_merge(&merge, false).unwrap_err().code,
            "stale_target"
        );
        opened.set(true);
        let updated = client
            .delivery_ensure(&refreshed, false, None)
            .unwrap()
            .unwrap();
        assert_eq!(updated.number, approved.number.unwrap());
        assert_eq!(updated.marker, approved.marker());
        assert_eq!(updated.head, refreshed.candidate);
        assert_eq!(updated.base, refreshed.expected_target);
        assert_eq!(writes.get(), 0);
    }

    #[test]
    fn an_already_applied_fast_forward_waits_for_the_pr_receipt_without_writing_again() {
        let request = request();
        for merge_revision in [None, Some("c".repeat(40))] {
            let merge = ChangeRequestMergeRequest {
                request: request.clone(),
                tree: "tested-tree".into(),
                merge_revision,
            };
            let tested = tested_merge_revision(&merge);
            let merged = Cell::new(false);
            let description = merge.merge_revision.as_ref().map_or_else(
                || "DevDesk tested tree tested-tree".to_string(),
                |revision| format!("DevDesk tested merge {revision} tree tested-tree"),
            );
            let api = |method: &str, endpoint: &str, _: Option<Value>| match (method, endpoint) {
                ("GET", endpoint) if endpoint.contains("/git/commits/") => {
                    if merge.merge_revision.is_some() && endpoint.ends_with(tested) {
                        Ok(json!({"tree":{"sha":"tested-tree"},"parents":[
                            {"sha":request.expected_target},{"sha":request.candidate}
                        ]}))
                    } else {
                        Ok(candidate(&request))
                    }
                }
                ("GET", "repos/owner/repo/pulls/7") => {
                    let mut row = pr(&request, merged.get(), "clean");
                    if merged.get() {
                        row["merge_commit_sha"] = json!(tested);
                    }
                    Ok(row)
                }
                ("GET", "repos/owner/repo/branches/main") => {
                    Ok(json!({"protected":false,"commit":{"sha":tested}}))
                }
                ("GET", endpoint) if endpoint.ends_with("/statuses?per_page=100") => {
                    Ok(json!([{"state":"success","context":CHECK,"description":description}]))
                }
                _ => {
                    panic!("waiting for the confirmed receipt must not write: {method} {endpoint}")
                }
            };
            let client = DeliveryClient { api: &api };
            for inspect in [true, false] {
                assert!(
                    client
                        .delivery_report_status(&merge, inspect)
                        .unwrap()
                        .is_some()
                );
                assert!(!client.delivery_ready(&merge).unwrap());
                assert!(client.delivery_merge(&merge, inspect).unwrap().is_none());
            }

            merged.set(true);
            assert!(client.delivery_ready(&merge).unwrap());
            let receipt = client.delivery_merge(&merge, false).unwrap().unwrap();
            assert!(receipt.merged);
            assert_eq!(receipt.merge_commit.as_deref(), Some(tested));
        }
    }
    #[test]
    fn protected_rebase_records_and_reconciles_the_new_sha_with_the_tested_target_and_tree() {
        let request = request();
        let merged = Cell::new(false);
        let writes = Cell::new(0);
        let api = |method: &str, endpoint: &str, input: Option<Value>| match (method, endpoint) {
            ("GET", endpoint)
                if endpoint.ends_with(&format!("/git/commits/{}", request.candidate)) =>
            {
                Ok(candidate(&request))
            }
            ("GET", endpoint)
                if endpoint.ends_with(&format!("/git/commits/{}", "c".repeat(40))) =>
            {
                Ok(
                    json!({"tree":{"sha":"tested-tree"},"parents":[{"sha":request.expected_target}]}),
                )
            }
            ("GET", "repos/owner/repo/pulls/7") => {
                let mut row = pr(&request, merged.get(), "clean");
                if merged.get() {
                    row["merge_commit_sha"] = json!("c".repeat(40));
                }
                Ok(row)
            }
            ("GET", "repos/owner/repo/branches/main") => {
                Ok(json!({"protected":true,"commit":{"sha":request.expected_target}}))
            }
            ("PUT", "repos/owner/repo/pulls/7/merge") => {
                assert_eq!(
                    input.unwrap(),
                    json!({"sha":request.candidate,"merge_method":"rebase"})
                );
                writes.set(writes.get() + 1);
                merged.set(true);
                Ok(json!({"merged":true}))
            }
            _ => panic!("must preserve repository policy: {method} {endpoint}"),
        };
        let client = DeliveryClient { api: &api };
        let merge = ChangeRequestMergeRequest {
            request: request.clone(),
            tree: "tested-tree".into(),
            merge_revision: None,
        };
        for inspect in [false, true] {
            let receipt = client.delivery_merge(&merge, inspect).unwrap().unwrap();
            assert!(receipt.merged);
            assert_eq!(receipt.merge_commit, Some("c".repeat(40)));
        }
        assert_eq!(writes.get(), 1);
    }
    #[test]
    fn protected_rebase_on_an_unverified_target_requires_reconciliation_without_replaying() {
        let request = request();
        let revision = "c".repeat(40);
        let concurrent_target = "d".repeat(40);
        let writes = Cell::new(0);
        let api = |method: &str, endpoint: &str, _: Option<Value>| match (method, endpoint) {
            ("GET", endpoint) if endpoint.ends_with(&format!("/git/commits/{revision}")) => {
                Ok(json!({"tree":{"sha":"tested-tree"},"parents":[{"sha":concurrent_target}]}))
            }
            ("GET", endpoint) if endpoint.contains("/git/commits/") => Ok(candidate(&request)),
            ("GET", "repos/owner/repo/pulls/7") => {
                let mut row = pr(&request, writes.get() == 1, "clean");
                row["merge_commit_sha"] = json!(revision);
                Ok(row)
            }
            ("GET", "repos/owner/repo/branches/main") => {
                Ok(json!({"protected":true,"commit":{"sha":request.expected_target}}))
            }
            ("PUT", "repos/owner/repo/pulls/7/merge") => {
                writes.set(writes.get() + 1);
                Ok(json!({"merged":true}))
            }
            _ => panic!("unexpected request {method} {endpoint}"),
        };
        let client = DeliveryClient { api: &api };
        let merge = ChangeRequestMergeRequest {
            request: request.clone(),
            tree: "tested-tree".into(),
            merge_revision: None,
        };
        for inspect in [false, true] {
            let error = client.delivery_merge(&merge, inspect).unwrap_err();
            assert_eq!(
                error.execution_failure.unwrap().effect,
                ExecutionFailureEffect::Unknown
            );
        }
        assert_eq!(writes.get(), 1);
    }
    #[test]
    fn graphql_internal_failures_keep_the_unknown_effect_and_complete_error() {
        let request = request();
        let api = |method: &str, endpoint: &str, _: Option<Value>| match (method, endpoint) {
            ("GET", "repos/owner/repo") => Ok(json!({"node_id":"repository-id"})),
            ("POST", "graphql") => Ok(
                json!({"data":{"updateRefs":null},"errors":[{"type":"INTERNAL","message":"result unknown"}]}),
            ),
            _ => panic!("unexpected request {method} {endpoint}"),
        };
        let error = DeliveryClient { api: &api }
            .advance_unprotected_target(&request, &request.candidate)
            .unwrap_err();
        assert_eq!(
            error.execution_failure.unwrap().effect,
            ExecutionFailureEffect::Unknown
        );
        assert!(
            error
                .context
                .iter()
                .any(|context| context.details.to_string().contains("result unknown"))
        );
    }
    #[test]
    fn source_branch_candidate_waits_for_github_and_freezes_both_parents_and_tree() {
        let mut request = request();
        request.head_branch = format!("devdesk/features/{}", uuid::Uuid::new_v4());
        let ready = Cell::new(false);
        let candidate_sha = "c".repeat(40);
        let tree = "d".repeat(40);
        let api = |method: &str, endpoint: &str, _: Option<Value>| match (method, endpoint) {
            ("GET", endpoint)
                if endpoint.ends_with(&format!("/git/commits/{}", request.candidate)) =>
            {
                Ok(candidate(&request))
            }
            ("GET", endpoint) if endpoint.ends_with(&format!("/git/commits/{candidate_sha}")) => {
                Ok(
                    json!({"parents":[{"sha":request.expected_target},{"sha":request.candidate}],"tree":{"sha":tree}}),
                )
            }
            ("GET", "repos/owner/repo/pulls/7") => {
                let mut row = pr(&request, false, "clean");
                row["mergeable"] = if ready.get() {
                    json!(true)
                } else {
                    Value::Null
                };
                row["merge_commit_sha"] = json!(candidate_sha);
                Ok(row)
            }
            ("GET", "repos/owner/repo/branches/main") => {
                Ok(json!({"protected":false,"commit":{"sha":request.expected_target}}))
            }
            _ => panic!("candidate observation cannot publish refs: {method} {endpoint}"),
        };
        let client = DeliveryClient { api: &api };
        assert!(client.delivery_candidate(&request).unwrap().is_none());
        ready.set(true);
        let frozen = client.delivery_candidate(&request).unwrap().unwrap();
        assert_eq!(frozen.revision, candidate_sha);
        assert_eq!(frozen.tree, tree);
        assert_eq!(frozen.source_revision, request.candidate);
        assert_eq!(frozen.target_revision, request.expected_target);
    }
    #[test]
    fn direct_source_merge_advances_only_the_frozen_test_merge_and_recovers_once() {
        let feature = format!("team/example-features/{}", uuid::Uuid::new_v4());
        for (source, target) in [
            (format!("devdesk/features/{}", uuid::Uuid::new_v4()), "main"),
            (feature.clone(), "team/example"),
            (
                format!("team/example-tasks/{}", uuid::Uuid::new_v4()),
                &feature,
            ),
        ] {
            verify_direct_delivery(source, target);
        }
    }
    fn verify_direct_delivery(source: String, target: &str) {
        let mut request = request();
        request.head_branch = source;
        request.base_branch = target.into();
        let candidate_sha = "c".repeat(40);
        let tree = "d".repeat(40);
        let merged = Cell::new(false);
        let writes = Cell::new(0);
        let api = |method: &str, endpoint: &str, input: Option<Value>| match (method, endpoint) {
            ("GET", endpoint)
                if endpoint.ends_with(&format!("/git/commits/{}", request.candidate)) =>
            {
                Ok(candidate(&request))
            }
            ("GET", endpoint) if endpoint.ends_with(&format!("/git/commits/{candidate_sha}")) => {
                Ok(
                    json!({"parents":[{"sha":request.expected_target},{"sha":request.candidate}],"tree":{"sha":tree}}),
                )
            }
            ("GET", "repos/owner/repo/pulls/7") => {
                let mut row = pr(&request, merged.get(), "clean");
                row["merge_commit_sha"] = json!(candidate_sha);
                Ok(row)
            }
            ("GET", path) if path == format!("repos/owner/repo/branches/{}", segment(target)) => {
                Ok(
                    json!({"protected":false,"commit":{"sha":if merged.get(){&candidate_sha}else{&request.expected_target}}}),
                )
            }
            ("GET", "repos/owner/repo") => Ok(json!({"node_id":"repository-id"})),
            ("POST", "graphql") => {
                let update = &input.as_ref().unwrap()["variables"]["input"]["refUpdates"][0];
                assert_eq!(update["beforeOid"], request.expected_target);
                assert_eq!(update["afterOid"], candidate_sha);
                assert_eq!(update["force"], false);
                assert_eq!(update["name"], format!("refs/heads/{target}"));
                writes.set(writes.get() + 1);
                merged.set(true);
                Ok(json!({"data":{"updateRefs":{"clientMutationId":request.merge}}}))
            }
            _ => panic!(
                "direct source delivery cannot create candidates branches: {method} {endpoint}"
            ),
        };
        let client = DeliveryClient { api: &api };
        let merge = ChangeRequestMergeRequest {
            request: request.clone(),
            tree: tree.clone(),
            merge_revision: Some(candidate_sha.clone()),
        };
        let receipt = client.delivery_merge(&merge, false).unwrap().unwrap();
        assert_eq!(receipt.head, request.candidate);
        assert_eq!(
            receipt.merge_commit.as_deref(),
            Some(candidate_sha.as_str())
        );
        assert!(client.delivery_merge(&merge, true).unwrap().unwrap().merged);
        assert_eq!(writes.get(), 1);
    }
    #[test]
    fn legacy_candidate_pr_is_readable_but_cannot_be_newly_created() {
        let mut request = request();
        request.number = None;
        let exists = Cell::new(true);
        let api = |method: &str, endpoint: &str, _: Option<Value>| match (method, endpoint) {
            ("GET", endpoint) if endpoint.contains("/git/commits/") => Ok(candidate(&request)),
            ("GET", endpoint) if endpoint.contains("pulls?state=all") => Ok(if exists.get() {
                json!([pr(&request, true, "clean")])
            } else {
                json!([])
            }),
            ("GET", "repos/owner/repo/pulls/7") => Ok(pr(&request, true, "clean")),
            _ => panic!("legacy recovery is read-only: {method} {endpoint}"),
        };
        let client = DeliveryClient { api: &api };
        assert!(
            client
                .delivery_ensure(&request, false, None)
                .unwrap()
                .unwrap()
                .merged
        );
        exists.set(false);
        let error = client.delivery_ensure(&request, false, None).unwrap_err();
        assert_eq!(
            error.execution_failure.unwrap().effect,
            ExecutionFailureEffect::NotApplied
        );
    }
    #[test]
    fn reviewed_feature_projection_can_create_a_mainline_pr_with_its_original_source() {
        let mut request = request();
        request.number = None;
        request.projection = Some(DeliveryProjection {
            source_revision: "c".repeat(40),
            target_revision: request.expected_target.clone(),
            domain_package_path: None,
            validation_paths: vec!["tests/.devdesk".into(), "evidence/.devdesk".into()],
        });
        let writes = Cell::new(0);
        let api = |method: &str, endpoint: &str, body: Option<Value>| match (method, endpoint) {
            ("GET", endpoint) if endpoint.contains("/git/commits/") => Ok(candidate(&request)),
            ("GET", endpoint) if endpoint.contains("pulls?state=all") => Ok(json!([])),
            ("GET", endpoint) if endpoint.contains("/branches/devdesk%2Fcandidates%2F") => {
                Ok(json!({"commit":{"sha":request.candidate}}))
            }
            ("POST", "repos/owner/repo/pulls") => {
                let body = body.unwrap();
                assert_eq!(body["head"], request.head_branch);
                assert_eq!(body["base"], "main");
                let text = body["body"].as_str().unwrap();
                assert!(text.contains(&"c".repeat(40)));
                assert!(text.contains(&request.candidate));
                assert!(text.contains("code-only Feature delivery"));
                assert!(text.contains("tests/.devdesk"));
                writes.set(writes.get() + 1);
                Ok(pr(&request, false, "clean"))
            }
            _ => panic!("unexpected projection action: {method} {endpoint}"),
        };
        let client = DeliveryClient { api: &api };
        assert_eq!(
            client
                .delivery_ensure(&request, false, None)
                .unwrap()
                .unwrap()
                .head,
            request.candidate
        );
        assert_eq!(writes.get(), 1);
        let mut invalid = request.clone();
        invalid.projection.as_mut().unwrap().target_revision = "d".repeat(40);
        assert!(client.delivery_ensure(&invalid, false, None).is_err());
        assert_eq!(writes.get(), 1);
    }
    #[test]
    fn changed_source_or_tested_tree_is_rejected_before_direct_merge() {
        let mut request = request();
        request.head_branch = format!("devdesk/features/{}", uuid::Uuid::new_v4());
        let revision = "c".repeat(40);
        for changed_source in [false, true] {
            let api = |method: &str, endpoint: &str, _: Option<Value>| match (method, endpoint) {
                ("GET", endpoint)
                    if endpoint.ends_with(&format!("/git/commits/{}", request.candidate)) =>
                {
                    Ok(candidate(&request))
                }
                ("GET", endpoint) if endpoint.ends_with(&format!("/git/commits/{revision}")) => Ok(
                    json!({"parents":[{"sha":request.expected_target},{"sha":if changed_source{"e".repeat(40)}else{request.candidate.clone()}}],"tree":{"sha":if changed_source{"d".repeat(40)}else{"f".repeat(40)}}}),
                ),
                _ => panic!("changed evidence cannot authorize {method} {endpoint}"),
            };
            let merge = ChangeRequestMergeRequest {
                request: request.clone(),
                tree: "d".repeat(40),
                merge_revision: Some(revision.clone()),
            };
            let error = DeliveryClient { api: &api }
                .delivery_merge(&merge, false)
                .unwrap_err();
            assert_eq!(
                error.execution_failure.unwrap().effect,
                ExecutionFailureEffect::NotApplied
            );
        }
    }
    #[test]
    fn gate_rejection_accepts_numeric_and_string_status_without_hiding_unknowns() {
        for code in [403, 405, 409, 422] {
            assert!(rejected_by_remote_gate(&json!({"status":code})));
            assert!(rejected_by_remote_gate(&json!({"status":code.to_string()})));
        }
        for value in [
            json!({}),
            json!({"status":500}),
            json!({"status":"timeout"}),
            json!({"status":null}),
        ] {
            assert!(!rejected_by_remote_gate(&value));
        }
    }
}
