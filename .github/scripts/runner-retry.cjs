// GitHub cancels a job when no hosted runner picks it up in time. Such a job never ran a step,
// so only it is run again. Jobs that started, failed or were cancelled on request stay as they are.
const MAX_ATTEMPTS = 4;
const UNACQUIRED = /not acquired by Runner/i;

module.exports = async ({ github, context, core }) => {
  const trigger = context.payload.workflow_run;
  const { actions, checks } = github.rest;
  if (trigger.conclusion === "success" ||
      trigger.head_repository?.full_name !== context.payload.repository.full_name) return;
  if (trigger.run_attempt >= MAX_ATTEMPTS) {
    core.info(`run ${trigger.id} already used ${trigger.run_attempt} attempts`);
    return;
  }
  // The workflows cancel older runs of a branch, so a retry of an older run would stop the newer one.
  const { data: { workflow_runs: runs } } = await actions.listWorkflowRuns({
    ...context.repo,
    workflow_id: trigger.workflow_id,
    event: trigger.event,
    branch: trigger.head_branch,
    per_page: 100,
  });
  const latest = [...runs].sort((a, b) => b.run_number - a.run_number)[0];
  if (latest?.id !== trigger.id || latest.run_attempt !== trigger.run_attempt) {
    core.info(`run ${trigger.id} attempt ${trigger.run_attempt} is no longer the latest`);
    return;
  }
  const { data: { jobs } } = await actions.listJobsForWorkflowRun({
    ...context.repo, run_id: trigger.id, filter: "latest", per_page: 100,
  });
  for (const job of jobs.filter(job => job.conclusion === "cancelled" && !job.steps?.length)) {
    const { data: annotations } = await checks.listAnnotations({ ...context.repo, check_run_id: job.id });
    if (!annotations.some(({ message }) => UNACQUIRED.test(message ?? ""))) continue;
    core.info(`run again: ${job.name} (run ${trigger.id}, attempt ${trigger.run_attempt})`);
    // Dependent jobs follow. The run is active from here, so its next completion handles any other job.
    await actions.reRunJobForWorkflowRun({ ...context.repo, job_id: job.id });
    return;
  }
  core.info(`run ${trigger.id} has no job without a runner`);
};
