// Claude Code runs this for SessionStart and for every PreToolUse. It is passed
// inline through --settings, so nothing in the workspace or session state can edit it.
import { realpathSync, writeFileSync } from 'node:fs';
import { denial, permitted, readPolicy } from '/run/devdesk/tool-policy.mjs';

// Runs on the provider's side of the model connection and needs no container network.
const PROVIDER_SIDE = ['WebSearch'];
const NEEDS_APPROVAL = ['Bash', 'Edit', 'Write'];

// The CLI saves a long tool result to its own state and tells the model to read it there.
function ownResult(name, input) {
  if (name !== 'Read' && name !== 'Grep') return false;
  try {
    const path = realpathSync(input?.file_path ?? input?.path ?? '');
    return /^\/state\/claude\/projects\/-work\/[^/]+\/tool-results\/[^/]+$/.test(path);
  } catch {
    return false;
  }
}

function decide(permission, name, input) {
  const tools = permission.harness.policy.tools;
  const granted = tools.mode !== 'restricted' || (tools.allow.includes(name) && !tools.deny.includes(name));
  const allowed = PROVIDER_SIDE.includes(name) || ownResult(name, input)
    ? granted
    : permitted(permission, name, input);
  if (!allowed) return 'deny';
  return permission.approval === 'on_request' && NEEDS_APPROVAL.includes(name) ? 'ask' : 'allow';
}

try {
  const permission = readPolicy();
  let data = '';
  for await (const chunk of process.stdin) data += chunk;
  const event = JSON.parse(data);
  if (event.hook_event_name === 'SessionStart') {
    writeFileSync(process.argv[1], 'devdesk.claude.policy.v1', { mode: 0o600 });
  } else {
    const decision = event.hook_event_name === 'PreToolUse'
      ? decide(permission, event.tool_name, event.tool_input)
      : 'deny';
    console.log(JSON.stringify({ hookSpecificOutput: {
      hookEventName: 'PreToolUse',
      permissionDecision: decision,
      permissionDecisionReason: decision === 'deny' ? denial : 'Frozen DevDesk Permission',
    } }));
  }
} catch {
  // Exit 2 blocks the call.
  console.error(denial);
  process.exitCode = 2;
}
