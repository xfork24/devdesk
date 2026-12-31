// Only the latest runs for this exact source event and commit authorize e2e.
module.exports = async ({ github, context, core }) => {
  const trigger = context.payload.workflow_run;
  const repository = context.payload.repository.full_name;
  if (trigger.conclusion !== "success" || trigger.head_repository?.full_name !== repository) {
    core.setOutput("ready", "false");
    return;
  }
  const required = ["rust.yml", "web.yml"];
  if (["merge_group", "push"].includes(trigger.event))
    required.push("domain-release.yml", "quality-pilots.yml");
  const latest = await Promise.all(required.map(async (workflow_id) => {
    const { data } = await github.rest.actions.listWorkflowRuns({
      ...context.repo,
      workflow_id,
      head_sha: trigger.head_sha,
      event: trigger.event,
      per_page: 100,
    });
    const run = data.workflow_runs
      .filter(run => run.head_repository?.full_name === repository &&
        run.head_sha === trigger.head_sha && run.event === trigger.event &&
        run.head_branch === trigger.head_branch)
      .sort((a, b) => b.run_number - a.run_number)[0];
    core.info(`${workflow_id}: ${run?.status}/${run?.conclusion} (${trigger.head_sha}, ${trigger.event})`);
    return run;
  }));
  // A push or pull request starts a workflow only when it touches files that workflow reads,
  // and starts all of them together. One without a run has nothing to say about this commit.
  // A merge candidate has no such filter and needs every run.
  const filtered = ["push", "pull_request"].includes(trigger.event);
  const current = latest.find(run => run?.workflow_id === trigger.workflow_id);
  const ready = current?.id === trigger.id &&
    current.run_attempt === trigger.run_attempt &&
    latest.every(run => run ? run.status === "completed" && run.conclusion === "success" : filtered);
  if (ready) {
    const links = latest.flatMap((run, index) => run ? [{
      workflow: required[index], run: run.id, attempt: run.run_attempt,
      sha: run.head_sha, event: run.event, conclusion: run.conclusion,
    }] : []);
    core.setOutput("upstream", JSON.stringify(links));
  }
  core.setOutput("ready", String(ready));
};
