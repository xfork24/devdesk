//! Read-only candidate identity checks. A candidate is the exact parent pair
//! and tested tree. Publication, mutation and lost-receipt recovery stay in
//! the delivery client and must recheck this identity before any write.
use super::*;

fn valid_oid(value: &str) -> bool {
    value.len() == 40 && value.bytes().all(|c| c.is_ascii_hexdigit())
}

impl DeliveryClient<'_> {
    pub(super) fn delivery_request(&self, r: &ChangeRequestParams) -> Result<Value> {
        require(
            uuid::Uuid::parse_str(&r.project).is_ok()
                && uuid::Uuid::parse_str(&r.merge).is_ok()
                && r.valid_delivery_branch()
                && [r.candidate.as_str(), r.expected_target.as_str()]
                    .iter()
                    .all(|v| valid_oid(v)),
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
    pub(super) fn delivery_candidate(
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
        require(valid_oid(revision), "PR 试合并版本无效")?;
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
        require(valid_oid(tree), "PR 试合并对象无效")?;
        Ok(Some(ChangeRequestMergeCandidate {
            revision: revision.into(),
            tree: tree.into(),
            source_revision: request.candidate.clone(),
            target_revision: request.expected_target.clone(),
        }))
    }
    pub(super) fn validate_merge_candidate(
        &self,
        request: &ChangeRequestMergeRequest,
    ) -> Result<()> {
        let source = self.delivery_request(&request.request)?;
        let commit = match &request.merge_revision {
            Some(revision) => {
                require(valid_oid(revision), "缺少冻结试合并版本")?;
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
}
