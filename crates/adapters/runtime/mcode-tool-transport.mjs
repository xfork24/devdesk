import { denial, permitted, readPolicy } from '/run/devdesk/tool-policy.mjs';
import { realpathSync } from 'node:fs';
import { resolve } from 'node:path';

function permissionInput(name, input, skillRoot) {
  if (typeof name !== 'string' || !['read', 'glob', 'grep', 'ls'].includes(name.toLowerCase())) return input;
  const target = input?.path ?? input?.filePath ?? input?.file_path;
  if (typeof target !== 'string' || (target !== skillRoot && !target.startsWith(skillRoot + '/'))) return input;
  try {
    const path = realpathSync(resolve('/work', target));
    if (path === skillRoot || path.startsWith(skillRoot + '/')) {
      // Both mounts expose the same read-only package. The shared policy
      // checks the canonical alias and the selected tool permissions.
      return { ...input, path: '/skills' + path.slice(skillRoot.length) };
    }
  } catch {
    // Missing or unresolvable skill paths will be denied by the shared policy.
  }
  return input;
}

try {
  const policy = readPolicy();
  const bridgeTools = new Set(JSON.parse(Buffer.from(process.argv[1], 'base64').toString('utf8')));
  const skillRoot = process.argv[2];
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
      : permitted(policy, name, permissionInput(name, event.tool_input, skillRoot)))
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
