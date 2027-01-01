//! The SDK owns this workflow. Commit statuses (including our own regression
//! status) and successful checks from other workflows cannot satisfy it.
//!
//! One successful run per commit is enough. Before the merge the pull request
//! run decides, or the branch run when no pull request run exists. After the
//! merge any successful run of the merged commit counts, so a target that was
//! fast-forwarded to the tested commit is not tested again; a merge that made a
//! new commit needs the target branch's own run. Checks the repository requires
//! through branch protection are GitHub's merge gate and stay in force.
use super::*;

pub(crate) const WORKFLOW: &str = ".github/workflows/devdesk.yml";

/// The run finished and refused the commit.
const CI_FAILED: &str = "domain_ci_failed";
/// The run ended without a verdict: cancelled, timed out, skipped or incomplete.
const CI_UNDECIDED: &str = "domain_ci_undecided";
/// Enough for a test runner's closing summary of what failed.
const LOG_LINES: usize = 40;

/// Which runs of a commit may speak for it.
#[derive(Clone, Copy)]
pub(crate) enum CiSubject<'a> {
    /// A pull request head that is about to be merged.
    Candidate { branch: &'a str, number: u64 },
    /// A commit on the target branch, with the pull request that delivered it
    /// when it is known.
    Published {
        branch: &'a str,
        delivered_by: Option<(&'a str, u64)>,
    },
}

enum Observed {
    Passed(Value),
    Pending,
    Failed(Error),
}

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
            &request.candidate,
            CiSubject::Candidate {
                branch: &request.head_branch,
                number,
            },
        )
        .map(|proof| proof.is_some())
        .map_err(|error| {
            // A run that finished with a failure judged the candidate, so the
            // work goes back to the step that wrote it. Anything else never
            // reached a verdict and only this step is repeated.
            let (code, next) = if error.code == CI_FAILED {
                (
                    "candidate_check_failed",
                    "代码或测试的问题请退回对应的上游步骤修改；日志表明只是运行环境的问题时，在 GitHub 重跑这次 CI，通过后重试原合入步骤",
                )
            } else {
                ("domain_ci_blocked", "通过后重试原合入步骤")
            };
            let (headline, log) = error.message.split_once('\n').unwrap_or((&error.message, ""));
            err(code, format!("{headline}。{next}\n{log}").trim_end())
                .technical_not_applied()
                .with_context("domain candidate CI", json!({"cause":error}))
        })
    }

    pub(super) fn domain_ci(
        &self,
        repo: &str,
        sha: &str,
        subject: CiSubject<'_>,
    ) -> Result<Option<Value>> {
        let (CiSubject::Candidate { branch, .. } | CiSubject::Published { branch, .. }) = subject;
        GitHubPullRequests::validate_repository_branch(repo, branch)?;
        require(
            sha.len() == 40 && sha.bytes().all(|b| b.is_ascii_hexdigit()),
            "领域 CI 需要确切提交",
        )?;
        let list = self.actions(repo, sha, &format!("runs?head_sha={sha}&per_page=100"))?;
        let runs = list["workflow_runs"]
            .as_array()
            .ok_or_else(|| err("adapter_contract", "GitHub Actions 缺少运行列表"))?;
        require(
            list["total_count"] == runs.len(),
            "GitHub Actions 运行列表不完整，无法核对最新结果",
        )?;
        let own = |run: &&Value| {
            run["path"] == WORKFLOW
                && run["head_sha"] == sha
                && run["head_repository"]["full_name"]
                    .as_str()
                    .is_some_and(|name| name.eq_ignore_ascii_case(repo))
        };
        let pushed = |name: &str| {
            latest(
                runs.iter()
                    .filter(own)
                    .filter(|run| run["event"] == "push" && run["head_branch"] == name),
            )
        };
        // GitHub drops the association of closed and some same-repository pull
        // requests; the head branch then identifies the pull request.
        let pulled = |head: Option<&str>, number: Option<u64>| {
            latest(runs.iter().filter(own).filter(|run| {
                run["event"] == "pull_request"
                    && head.is_none_or(|name| run["head_branch"] == name)
                    && run["pull_requests"].as_array().is_some_and(|prs| {
                        (head.is_some() && prs.is_empty())
                            || prs.iter().any(|pr| match number {
                                Some(number) => pr["number"].as_u64() == Some(number),
                                None => pr["base"]["ref"] == branch,
                            })
                    })
            }))
        };
        let evidence = match subject {
            CiSubject::Candidate { number, .. } => {
                match pulled(Some(branch), Some(number)).or_else(|| pushed(branch)) {
                    None => None,
                    Some(run) => match self.observe_run(repo, sha, run)? {
                        Observed::Passed(proof) => Some(proof),
                        Observed::Pending => None,
                        Observed::Failed(error) => return Err(error),
                    },
                }
            }
            CiSubject::Published { delivered_by, .. } => {
                let head = delivered_by.map(|(head, _)| head);
                let candidates = [
                    pulled(head, delivered_by.map(|(_, number)| number)),
                    head.and_then(pushed),
                    pushed(branch),
                ];
                let (mut passed, mut pending, mut failed) = (None, false, None);
                for run in candidates.into_iter().flatten() {
                    match self.observe_run(repo, sha, run)? {
                        Observed::Passed(proof) => {
                            passed = Some(proof);
                            break;
                        }
                        Observed::Pending => pending = true,
                        Observed::Failed(error) => failed = Some(error),
                    }
                }
                match (passed, pending, failed) {
                    (None, false, Some(error)) => return Err(error),
                    (passed, _, _) => passed,
                }
            }
        };
        Ok(evidence.map(|run| {
            json!({
                "repository": repo, "branch": branch, "sha": sha, "workflow": WORKFLOW, "runs": [run]
            })
        }))
    }

    fn actions(&self, repo: &str, sha: &str, path: &str) -> Result<Value> {
        self.delivery_api("GET", &format!("repos/{repo}/actions/{path}"), None)
            .map_err(|error| {
                err(
                    "domain_ci_unavailable",
                    format!(
                        "无法读取 {repo} {sha} 的 GitHub Actions，请检查 Actions 读取权限和网络"
                    ),
                )
                .with_context("GitHub Actions", json!({"cause":error}))
            })
    }

    fn observe_run(&self, repo: &str, sha: &str, run: &Value) -> Result<Observed> {
        let (Some(id), Some(attempt)) = (run["id"].as_u64(), run["run_attempt"].as_u64()) else {
            return Err(err(
                "adapter_contract",
                "GitHub Actions 缺少运行编号或尝试次数",
            ));
        };
        if run["status"] != "completed" {
            return Ok(Observed::Pending);
        }
        let (event, branch) = (&run["event"], &run["head_branch"]);
        let failed = |code: &str, reason: &str| {
            err(
                code,
                format!(
                    "GitHub Actions {} {sha} 的 {} CI 未通过（{reason}），请检查 https://github.com/{repo}/actions/runs/{id}/attempts/{attempt}",
                    branch.as_str().unwrap_or_default(),
                    event.as_str().unwrap_or_default(),
                ),
            )
        };
        match run["conclusion"].as_str().unwrap_or("unknown") {
            "success" => (),
            "failure" => {
                let mut error = failed(CI_FAILED, "failure");
                error.message.push('\n');
                error
                    .message
                    .push_str(&self.failed_job(repo, sha, id, attempt));
                return Ok(Observed::Failed(error));
            }
            other => return Ok(Observed::Failed(failed(CI_UNDECIDED, other))),
        }
        // A skipped job can leave a green workflow. Pin the job to the
        // observed attempt rather than accepting a previous run's success.
        let jobs = self.actions(repo, sha, &format!("runs/{id}/attempts/{attempt}/jobs"))?;
        let job = jobs["jobs"].as_array().and_then(|rows| {
            rows.iter().find(|j| {
                j["id"].is_u64()
                    && j["name"] == "ci"
                    && j["run_id"] == id
                    && j["run_attempt"] == attempt
                    && j["head_sha"] == sha
                    && j["status"] == "completed"
                    && j["conclusion"] == "success"
            })
        });
        Ok(match job {
            Some(job) => Observed::Passed(json!({
                "event": event, "branch": branch, "run_id": id, "attempt": attempt,
                "job_id": job["id"], "conclusion": "success"
            })),
            None => Observed::Failed(failed(CI_UNDECIDED, "本次 ci 作业缺少成功回执")),
        })
    }

    /// What the failed job printed last. The log explains the failure and does
    /// not decide it, so an unreadable one is said and changes nothing else.
    fn failed_job(&self, repo: &str, sha: &str, run: u64, attempt: u64) -> String {
        let read = || -> Result<Option<String>> {
            let jobs = self.actions(repo, sha, &format!("runs/{run}/attempts/{attempt}/jobs"))?;
            let Some(job) = jobs["jobs"]
                .as_array()
                .and_then(|rows| rows.iter().find(|job| job["conclusion"] == "failure"))
            else {
                return Ok(None);
            };
            let log = self.actions(repo, sha, &format!("jobs/{}/logs", job["id"]))?;
            Ok(log.as_str().map(|log| {
                let name = job["name"].as_str().unwrap_or_default();
                format!("失败作业 {name} 的日志末尾：\n{}", log_tail(log))
            }))
        };
        match read() {
            Ok(Some(text)) => text,
            Ok(None) => "没有找到失败的作业".into(),
            Err(error) => format!("没有读到失败作业的日志：{}", error.message),
        }
    }
}

/// The last lines up to the runner's own error, without its timestamps, colours
/// and the clean-up that follows.
pub(super) fn log_tail(log: &str) -> String {
    let lines: Vec<String> = log
        .lines()
        .map(|line| {
            let text = line
                .split_once(' ')
                .filter(|(stamp, _)| stamp.ends_with('Z') && stamp.contains('T'))
                .map_or(line, |(_, text)| text);
            let mut plain = String::new();
            let mut chars = text.chars();
            while let Some(char) = chars.next() {
                if char == '\u{1b}' {
                    chars.by_ref().find(char::is_ascii_alphabetic);
                } else {
                    plain.push(char);
                }
            }
            plain.trim_end().to_owned()
        })
        .filter(|line| !line.is_empty())
        .collect();
    let end = lines
        .iter()
        .rposition(|line| line.starts_with("##[error]"))
        .map_or(lines.len(), |last| last + 1);
    lines[end.saturating_sub(LOG_LINES)..end].join("\n")
}

/// A rerun supersedes the earlier result of the same event and branch.
fn latest<'a>(runs: impl Iterator<Item = &'a Value>) -> Option<&'a Value> {
    runs.max_by_key(|run| (run["id"].as_u64(), run["run_attempt"].as_u64()))
}
