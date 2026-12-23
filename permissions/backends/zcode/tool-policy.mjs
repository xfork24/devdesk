// ZCode interprets exit 2 as a blocking PreToolUse result.
import { lstatSync, readFileSync, realpathSync, writeFileSync } from 'node:fs';
import { basename, dirname, join, resolve } from 'node:path';
import { pathToFileURL } from 'node:url';

function canonical(path) {
  try {
    return realpathSync(path);
  } catch (error) {
    if (error.code !== 'ENOENT' || dirname(path) === path) throw error;
    try {
      lstatSync(path);
      throw new Error('Unresolvable symbolic link');
    } catch (missing) {
      if (missing.code !== 'ENOENT') throw missing;
    }
    return join(canonical(dirname(path)), basename(path));
  }
}

// The domain SDK is mounted read-only and every role is told where it is.
const READABLE = ['/work', '/skills', '/opt/devdesk/toolchain'];
const within = (path, root) => path === root || path.startsWith(root + '/');

export function permitted(policy, name, input) {
  if (!policy?.harness?.policy || !policy?.sandbox?.policy || !policy?.scope) return false;
  if (typeof name !== 'string') return false;
  const tool = name.toLowerCase();
  // The host enforces exact capability, session and turn scope of bridge tools.
  if (tool.startsWith('mcp__devdesk__') || tool.startsWith('devdesk_')) return true;
  const allowed = policy.harness.policy.tools;
  if (allowed.mode === 'restricted') {
    const inAllow = allowed.allow.some((entry) => entry === name || entry.toLowerCase() === tool);
    const inDeny = allowed.deny.some((entry) => entry === name || entry.toLowerCase() === tool);
    if (!inAllow || inDeny) return false;
  }
  const full = [policy.harness.policy, policy.sandbox.policy].every(
    (layer) => layer.filesystem.mode === 'full_access',
  );
  if (tool === 'bash' || tool === 'shell') {
    return full && policy.isolation?.credential_boundary === 'container-trust';
  }
  const write = ['write', 'edit', 'multiedit'].includes(tool);
  if (!write && !['read', 'glob', 'grep', 'ls'].includes(tool)) return false;
  const target =
    input?.path ??
    input?.file_path ??
    input?.filePath ??
    (['glob', 'grep', 'ls'].includes(tool) ? '/work' : undefined);
  if (typeof target !== 'string' || target.startsWith('file:') || target.includes('\0')) {
    return false;
  }
  try {
    const path = canonical(resolve('/work', target));
    if (!READABLE.some((directory) => within(path, directory))) return false;
    if (!write) return true;
    if (
      !within(path, '/work') ||
      [policy.harness.policy, policy.sandbox.policy].some(
        (layer) => layer.filesystem.mode === 'read_only',
      )
    ) {
      return false;
    }
    if (policy.scope.read_only_paths.some((root) => within(path, resolve('/work', root)))) {
      return false;
    }
    return (
      full ||
      policy.scope.writable_paths.some((root) => within(path, resolve('/work', root)))
    );
  } catch {
    return false;
  }
}

if (process.argv[1] && pathToFileURL(process.argv[1]).href === import.meta.url) {
  try {
    const policy = JSON.parse(readFileSync('/run/devdesk/permission', 'utf8'));
    if (!policy.harness?.policy || !policy.sandbox?.policy || !policy.scope) throw Error();
    if (process.argv[2] === '--loaded') {
      writeFileSync(process.argv[3], 'loaded', { mode: 0o600 });
    } else {
      let raw = '';
      for await (const chunk of process.stdin) {
        raw += chunk;
        if (raw.length > 1024 * 1024) throw Error();
      }
      const event = JSON.parse(raw);
      if (
        event.hook_event_name !== 'PreToolUse' ||
        !permitted(policy, event.tool_name, event.tool_input)
      ) {
        throw Error();
      }
    }
  } catch {
    console.error('The frozen DevDesk Permission denies this ZCode tool or path.');
    process.exitCode = 2;
  }
}
