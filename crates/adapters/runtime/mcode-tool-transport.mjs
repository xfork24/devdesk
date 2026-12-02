import { denial, permitted, readPolicy } from '/run/devdesk/tool-policy.mjs';

try {
  const policy = readPolicy();
  const bridgeTools = new Set(JSON.parse(Buffer.from(process.argv[1], 'base64').toString('utf8')));
  let input = '';
  for await (const chunk of process.stdin) {
    input += chunk;
    if (input.length > 1024 * 1024) throw new Error('Hook input exceeds policy budget');
  }
  const event = JSON.parse(input);
  const name = event.tool_name;
  // Discovery reads tool metadata. Every invoked bridge tool must be present in
  // this worker's frozen tool list and remains subject to the Host's checks.
  const allowed = event.hook_event_name === 'PreToolUse' && (
    (name === 'tool_search' && bridgeTools.size > 0) ||
    (name === 'mcp_invoke'
      ? bridgeTools.has(event.tool_input?.tool_name)
      : permitted(policy, name, event.tool_input))
  );
  if (!allowed) {
    console.log(JSON.stringify({ hookSpecificOutput: {
      hookEventName: 'PreToolUse', permissionDecision: 'deny', permissionDecisionReason: denial,
    } }));
  }
} catch {
  console.error(denial);
  process.exitCode = 2;
}
