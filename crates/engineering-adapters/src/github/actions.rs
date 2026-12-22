//! The SDK owns this workflow. Commit statuses (including our own regression
//! status) and successful checks from other workflows cannot satisfy it.
use super::*;

pub(crate) const WORKFLOW: &str = ".github/workflows/devdesk.yml";

impl DeliveryClient<'_> {
    pub(super) fn candidate_ci_ready(&self, request: &ChangeRequestParams) -> Result<bool> {
        if !request
            .projection
            .as_ref()
            .is_some_and(|p| p.domain_package_path.is_some())
        {
            return Ok(true);
        }
        let number = request
            .number
            .ok_or_else(|| err("adapter_contract", "领域交付缺少 PR 编号"))?;
        self.domain_ci(
            &request.repository,
            &request.head_branch,
            &request.candidate,
            Some(number),
        )
        .map(|proof| proof.is_some())
        .map_err(|error| {
            err(
                "domain_ci_blocked",
                format!("{}。通过后重试原合入步骤", error.message),
            )
            .technical_not_applied()
            .with_context("domain candidate CI", json!({"cause":error}))
        })
    }

    pub(super) fn domain_ci(
        &self,
        repo: &str,
        branch: &str,
        sha: &str,
        pr: Option<u64>,
    ) -> Result<Option<Value>> {
        GitHubPullRequests::validate_repository_branch(repo, branch)?;
        require(
            sha.len() == 40 && sha.bytes().all(|b| b.is_ascii_hexdigit()),
            "领域 CI 需要确切提交",
        )?;
        let read = |path: &str| {
            self.delivery_api("GET", &format!("repos/{repo}/actions/{path}"), None)
                .map_err(|error| {
                    err("domain_ci_unavailable", format!(
                        "无法读取 {repo} {branch} {sha} 的 GitHub Actions，请检查 Actions 读取权限和网络"
                    )).with_context("GitHub Actions",json!({"cause":error}))
                })
        };
        let list = read(&format!(
            "runs?head_sha={sha}&branch={}&per_page=100",
            segment(branch)
        ))?;
        let runs = list["workflow_runs"]
            .as_array()
            .ok_or_else(|| err("adapter_contract", "GitHub Actions 缺少运行列表"))?;
        require(
            list["total_count"] == runs.len(),
            "GitHub Actions 运行列表不完整，无法核对最新结果",
        )?;
        let mut evidence = Vec::new();
        let mut pending = false;
        for event in ["push", "pull_request"] {
            if event == "pull_request" && pr.is_none() {
                continue;
            }
            let latest = runs
                .iter()
                .filter(|run| {
                    run["path"] == WORKFLOW
                        && run["head_sha"] == sha
                        && run["head_branch"] == branch
                        && run["head_repository"]["full_name"].as_str()
                            .is_some_and(|name| name.eq_ignore_ascii_case(repo))
                        && run["event"] == event
                        // GitHub sometimes omits associations for same-repo PRs.
                        && (event == "push" || run["pull_requests"].as_array().is_some_and(|prs| {
                            prs.is_empty() || prs.iter().any(|p| p["number"].as_u64() == pr)
                        }))
                })
                .max_by_key(|run| (run["id"].as_u64(), run["run_attempt"].as_u64()));
            let Some(run) = latest else {
                pending = true;
                continue;
            };
            let (Some(id), Some(attempt)) = (run["id"].as_u64(), run["run_attempt"].as_u64())
            else {
                return Err(err(
                    "adapter_contract",
                    "GitHub Actions 缺少运行编号或尝试次数",
                ));
            };
            if run["status"] != "completed" {
                pending = true;
                continue;
            }
            let failed = |reason: &str| {
                err(
                    "domain_ci_failed",
                    format!(
                        "GitHub Actions {branch} {sha} 的 {event} CI 未通过（{reason}），请检查 https://github.com/{repo}/actions/runs/{id}/attempts/{attempt}"
                    ),
                )
            };
            if run["conclusion"] != "success" {
                return Err(failed(run["conclusion"].as_str().unwrap_or("unknown")));
            }
            // A skipped job can leave a green workflow. Pin the job to the
            // observed attempt rather than accepting a previous run's success.
            let jobs = read(&format!("runs/{id}/attempts/{attempt}/jobs"))?;
            let job = jobs["jobs"]
                .as_array()
                .and_then(|rows| {
                    rows.iter().find(|j| {
                        j["id"].is_u64()
                            && j["name"] == "ci"
                            && j["run_id"] == id
                            && j["run_attempt"] == attempt
                            && j["head_sha"] == sha
                            && j["status"] == "completed"
                            && j["conclusion"] == "success"
                    })
                })
                .ok_or_else(|| failed("本次 ci 作业缺少成功回执"))?;
            evidence.push(json!({
                "event": event, "run_id": id, "attempt": attempt, "job_id": job["id"],
                "conclusion": "success"
            }));
        }
        Ok((!pending).then(|| json!({
            "repository": repo, "branch": branch, "sha": sha, "workflow": WORKFLOW, "runs": evidence
        })))
    }
}
