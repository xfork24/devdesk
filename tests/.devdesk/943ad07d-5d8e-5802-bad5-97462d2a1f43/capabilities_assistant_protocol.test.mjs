/**
 * 独立行为测试（Task 943ad07d-5d8e-5802-bad5-97462d2a1f43）
 * Feature: GET /capabilities?detail=1 暴露顶层整数 assistant_protocol=1（后继 Feature）
 *
 * 运行器：node_test（冻结 test_configuration.independent_runner），Node 24（仓库 .nvmrc）。
 * 零第三方依赖、无网络、无子进程、无临时文件写入；全程进程内同步执行，由 recipe timeout 兜底。
 *
 * 方案（冻结 Task 指令 Leg A）：对冻结源码 crates/host/src/main.rs 的 capabilities
 * 处理函数（main.rs:848-876）做结构化提取——
 *   1) detail 判定规则（main.rs:864，仅字面量 "1" 为 true）；
 *   2) 响应 json! 字面量顶层键集合 K（main.rs:870，20 个既有顶层键）；
 *   3) 字面量之后的条件插入（main.rs:871-873 的 discovery 模式，以及实现后按同一
 *      detail 条件新增的 assistant_protocol 插入）——
 * 并在进程内执行提取出的规则，对缺省 / detail=0 / detail=1（及非 "1" 其他取值）
 * 三类请求情形断言 AC-1..AC-5 的键集合与取值契约。不虚构服务、不做字符串搜寻式断言。
 *
 * 边界：HTTP 状态码 200 与认证中间件路径属 Leg B 外部验收与既有回归，不在本用例断言范围。
 * 有效性约定：以 [fixture] 开头的错误为源码提取/环境故障，不构成业务 Red；
 * 因响应契约缺少 assistant_protocol 或取值形态不符而失败的业务断言才是有效 Red。
 */

import { test } from 'node:test';
import assert from 'node:assert/strict';
import { existsSync, readFileSync } from 'node:fs';
import { dirname, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';

// ———— 夹具：定位并解析冻结基线源码 ————

function fixtureError(message) {
  return new Error(`[fixture] ${message}（属环境/夹具故障，不构成业务 Red）`);
}

function locateMainRs() {
  let dir = dirname(fileURLToPath(import.meta.url));
  for (let level = 0; level < 8; level += 1) {
    const candidate = resolve(dir, 'crates', 'host', 'src', 'main.rs');
    if (existsSync(candidate)) return candidate;
    const parent = dirname(dir);
    if (parent === dir) break;
    dir = parent;
  }
  throw fixtureError('未找到 crates/host/src/main.rs（从测试文件位置向上搜索失败）');
}

// 跳过注释 / 字符串 / 字符字面量 / 生命周期，返回跳过后的索引；非噪音返回 -1。
function skipNoise(text, i) {
  const ch = text[i];
  if (ch === '"') {
    let j = i + 1;
    while (j < text.length) {
      if (text[j] === '\\') { j += 2; continue; }
      if (text[j] === '"') return j + 1;
      j += 1;
    }
    return text.length;
  }
  if (ch === '/' && text[i + 1] === '/') {
    const nl = text.indexOf('\n', i + 2);
    return nl === -1 ? text.length : nl + 1;
  }
  if (ch === '/' && text[i + 1] === '*') {
    const end = text.indexOf('*/', i + 2);
    return end === -1 ? text.length : end + 2;
  }
  if (ch === "'") {
    const charLiteral = /^'(\\u\{[0-9a-fA-F_]{1,6}\}|\\.|[^\\'])'/.exec(text.slice(i, i + 14));
    if (charLiteral) return i + charLiteral[0].length;
    const lifetime = /^'[A-Za-z_][A-Za-z0-9_]*/.exec(text.slice(i, i + 40));
    if (lifetime) return i + lifetime[0].length;
    return i + 1;
  }
  return -1;
}

function matchDelim(text, openIdx, open, close, label) {
  let depth = 0;
  for (let i = openIdx; i < text.length; i += 1) {
    const skipped = skipNoise(text, i);
    if (skipped !== -1) { i = skipped - 1; continue; }
    if (text[i] === open) depth += 1;
    else if (text[i] === close) {
      depth -= 1;
      if (depth === 0) return i;
    }
  }
  throw fixtureError(`括号匹配失败：${label}`);
}

function escapeRegExp(text) {
  return text.replace(/[.*+?^${}()|[\]\\]/g, '\\$&');
}

const normalize = (text) => text.replace(/\s+/g, ' ');

const MAIN_RS = locateMainRs();
const source = readFileSync(MAIN_RS, 'utf8');

// capabilities 处理函数体（main.rs:848 起）
const signatureIdx = source.indexOf('async fn capabilities(');
if (signatureIdx === -1) throw fixtureError('源码中未找到 async fn capabilities(');
const handlerOpen = source.indexOf('{', signatureIdx);
const handlerClose = matchDelim(source, handlerOpen, '{', '}', 'capabilities 函数体');
const handlerBody = source.slice(handlerOpen + 1, handlerClose);

// 1) detail 判定规则（冻结容错语义：仅字面量 "1" 为 true；缺省/0/空/其他取值均 false）
const PREDICATE_RE =
  /query\s*\.\s*get\(\s*"detail"\s*\)\s*\.\s*(?:(is_some_and)|map_or\(\s*false\s*)\(\s*\|\s*([^|]+)\|\s*([^()]*?)\s*\)/;
const predicateMatch = PREDICATE_RE.exec(handlerBody);
if (!predicateMatch) {
  throw fixtureError('未能提取 detail 判定规则（query.get("detail") 的 is_some_and/map_or 表达式）');
}
const predicateText = predicateMatch[0];
const paramWord = /\b([A-Za-z_][A-Za-z0-9_]*)\b/.exec(predicateMatch[2])[1];
const simpleInner =
  new RegExp(`^\\s*${paramWord}\\s*(===|==|!==|!=)\\s*"([^"]*)"\\s*$`).exec(predicateMatch[3]);
if (!simpleInner) {
  throw fixtureError(`detail 判定内部表达式非简单字符串比较形态："${predicateMatch[3]}"`);
}
const [, compareOp, compareLiteral] = simpleInner;
const positiveCompare = !compareOp.startsWith('!');
const detailPredicate = (value) =>
  value !== undefined &&
  value !== null &&
  (positiveCompare ? value === compareLiteral : value !== compareLiteral);

// detail bool 变量（实现后将判定结果提取为 bool 的形态）
const detailVarMatch = new RegExp(
  `let\\s+(?:mut\\s+)?([A-Za-z_][A-Za-z0-9_]*)\\s*(?::\\s*bool\\s*)?=\\s*${escapeRegExp(predicateText)}\\s*;`
).exec(handlerBody);
const detailVar = detailVarMatch ? detailVarMatch[1] : null;

// 2) 由 detail 条件分支解构出的变量（如 discovery）：
//    let <模式> = if <detail 条件> { ... Some(..) ... } else { ... None ... };
function collectDetailDerivedVars(body) {
  const names = new Set();
  const letRe = /\blet\b/g;
  let match;
  while ((match = letRe.exec(body)) !== null) {
    // 从 let 之后读绑定模式（允许元组解构）直到顶层 '='（排除 ==/复合赋值）
    let depth = 0;
    let pattern = '';
    let eqIdx = -1;
    let i = match.index + 3;
    for (; i < body.length; i += 1) {
      const skipped = skipNoise(body, i);
      if (skipped !== -1) { i = skipped - 1; pattern += ' '; continue; }
      const ch = body[i];
      if (ch === '(' || ch === '[') depth += 1;
      else if (ch === ')' || ch === ']') depth -= 1;
      else if (ch === '=' && depth === 0) {
        const prev = body[i - 1];
        if ('=!<>+-*/&|'.includes(prev)) continue;
        eqIdx = i;
        break;
      }
      pattern += ch === '\n' ? ' ' : ch;
    }
    if (eqIdx === -1) continue;
    let j = eqIdx + 1;
    while (j < body.length && /\s/.test(body[j])) j += 1;
    if (!body.startsWith('if', j)) continue;
    j += 2;
    while (j < body.length && /\s/.test(body[j])) j += 1;
    const conditionBrace = (() => {
      for (let k = j; k < body.length; k += 1) {
        const skipped = skipNoise(body, k);
        if (skipped !== -1) { k = skipped - 1; continue; }
        if (body[k] === '{') return k;
      }
      return -1;
    })();
    if (conditionBrace === -1) continue;
    const condition = normalize(body.slice(j, conditionBrace));
    let thenClose;
    try {
      thenClose = matchDelim(body, conditionBrace, '{', '}', 'if 分支');
    } catch {
      continue;
    }
    let k = thenClose + 1;
    while (k < body.length && /\s/.test(body[k])) k += 1;
    if (!body.startsWith('else', k)) continue;
    k += 4;
    while (k < body.length && /\s/.test(body[k])) k += 1;
    if (body[k] !== '{') continue;
    let elseClose;
    try {
      elseClose = matchDelim(body, k, '{', '}', 'else 分支');
    } catch {
      continue;
    }
    const thenArm = body.slice(conditionBrace + 1, thenClose);
    const elseArm = body.slice(k + 1, elseClose);
    const conditionIsDetail =
      normalize(condition).includes(normalize(predicateText)) ||
      (detailVar !== null &&
        new RegExp(`(^|[^A-Za-z0-9_])${escapeRegExp(detailVar)}([^A-Za-z0-9_]|$)`).test(condition));
    if (!conditionIsDetail) continue;
    if (!/\bSome\s*\(/.test(thenArm) || !/\bNone\b/.test(elseArm)) continue;
    for (const raw of pattern.trim().replace(/^\(/, '').replace(/\)$/, '').split(',')) {
      const name = /\b([A-Za-z_][A-Za-z0-9_]*)\b/.exec(raw.trim());
      if (name) names.add(name[1]);
    }
    letRe.lastIndex = elseClose;
  }
  return names;
}
const derivedVars = collectDetailDerivedVars(handlerBody);
if (!derivedVars.has('discovery')) {
  throw fixtureError(
    'discovery 变量未被识别为 detail 条件分支派生（源码结构超出本用例支持的提取模式）'
  );
}

// 3) 响应 json! 字面量（main.rs:870）与顶层键集合 K
const literalMatch =
  /\blet\s+(?:mut\s+)?([A-Za-z_][A-Za-z0-9_]*)\s*=\s*json!\s*\(\s*\{/.exec(handlerBody);
if (!literalMatch) throw fixtureError('未能定位响应构造 let ... = json!({...}) 字面量');
const literalOpen = literalMatch.index + literalMatch[0].length - 1;
const literalClose = matchDelim(handlerBody, literalOpen, '{', '}', '响应 json! 字面量');
const literalInner = handlerBody.slice(literalOpen + 1, literalClose);

function splitTopLevel(text) {
  const parts = [];
  let depth = 0;
  let start = 0;
  for (let i = 0; i < text.length; i += 1) {
    const skipped = skipNoise(text, i);
    if (skipped !== -1) { i = skipped - 1; continue; }
    const ch = text[i];
    if ('{[('.includes(ch)) depth += 1;
    else if ('}])'.includes(ch)) depth -= 1;
    else if (ch === ',' && depth === 0) {
      parts.push(text.slice(start, i));
      start = i + 1;
    }
  }
  if (text.slice(start).trim()) parts.push(text.slice(start));
  return parts;
}

function parseEntry(part) {
  let depth = 0;
  for (let i = 0; i < part.length; i += 1) {
    const skipped = skipNoise(part, i);
    if (skipped !== -1) { i = skipped - 1; continue; }
    const ch = part[i];
    if ('{[('.includes(ch)) depth += 1;
    else if ('}])'.includes(ch)) depth -= 1;
    else if (ch === ':' && depth === 0) {
      return {
        key: part.slice(0, i).trim().replace(/^"(.*)"$/, '$1'),
        valueText: part.slice(i + 1).trim(),
      };
    }
  }
  return null;
}

const K = [];
for (const part of splitTopLevel(literalInner)) {
  const entry = parseEntry(part);
  if (entry && entry.key) K.push(entry);
}
if (K.length === 0) throw fixtureError('响应字面量顶层键解析为空');
const K_KEYS = K.map((entry) => entry.key);
if (new Set(K_KEYS).size !== K_KEYS.length) throw fixtureError('响应字面量顶层键存在重复');

// 4) 字面量之后的条件插入（discovery 模式及实现后同模式的 assistant_protocol）
function classifyLiteral(text) {
  const t = text.trim();
  if (/^-?\d+(\.\d+)?(?:i8|i16|i32|i64|u8|u16|u32|u64|usize|isize|f32|f64)?$/.test(t)) return 'number';
  if (/^"(?:[^"\\]|\\.)*"$/.test(t)) return 'string';
  if (t === 'true' || t === 'false') return 'boolean';
  if (t === 'None' || t === 'null') return 'null';
  if (t.startsWith('{')) return 'object';
  if (t.startsWith('[')) return 'array';
  if (/^(?:env|concat|format|join|String)!\s*\(\s*"/.test(t)) return 'string';
  return 'dynamic';
}

function evaluateJsonArg(text) {
  const t = text.trim();
  const numeric = /^(-?\d+)(\.\d+)?(?:i8|i16|i32|i64|u8|u16|u32|u64|usize|isize|f32|f64)?$/.exec(t);
  if (numeric) return Number(numeric[1] + (numeric[2] || ''));
  if (t === 'true' || t === 'false') return t === 'true';
  if (t === 'None' || t === 'null') return null;
  const str = /^"((?:[^"\\]|\\.)*)"$/.exec(t);
  if (str) {
    try {
      return JSON.parse(`"${str[1]}"`);
    } catch {
      return str[1];
    }
  }
  return { __dynamic: t };
}

function placeholderFor(text) {
  const kind = classifyLiteral(text);
  if (kind === 'number') return evaluateJsonArg(text);
  if (kind === 'string') return `<string:${text.trim().slice(0, 32)}>`;
  if (kind === 'boolean') return text.trim() === 'true';
  if (kind === 'null') return null;
  if (kind === 'object') return {};
  if (kind === 'array') return [];
  return { __dynamic: text.trim() };
}

function classifyGuard(text) {
  const t = normalize(text).trim();
  const predNorm = normalize(predicateText);
  const mentionsDetail =
    t.includes(predNorm) ||
    (detailVar !== null &&
      new RegExp(`(^|[^A-Za-z0-9_])${escapeRegExp(detailVar)}([^A-Za-z0-9_]|$)`).test(t));
  if (mentionsDetail) {
    if (t.startsWith('!')) return 'negative';
    if (/!=\s*true\b/.test(t) || /==\s*false\b/.test(t)) return 'negative';
    return 'positive';
  }
  const ifLet = /^let\s+(?:mut\s+)?.*?=\s*([A-Za-z_][A-Za-z0-9_]*)\s*$/.exec(t);
  if (ifLet) return derivedVars.has(ifLet[1]) ? 'positive' : 'other';
  return 'other';
}

function resolveGate(guards) {
  let result = 'unconditional';
  for (const guard of guards) {
    const verdict = classifyGuard(guard.text);
    if (verdict === 'negative') return 'negative';
    if (verdict === 'positive') result = 'positive';
  }
  return result;
}

const inserts = [];
{
  const region = handlerBody.slice(literalClose + 1);
  let depth = 0;
  const guards = [];
  for (let i = 0; i < region.length; i += 1) {
    const skipped = skipNoise(region, i);
    if (skipped !== -1) { i = skipped - 1; continue; }
    const ch = region[i];
    if (ch === '{') { depth += 1; continue; }
    if (ch === '}') {
      depth -= 1;
      while (guards.length && guards[guards.length - 1].depth >= depth) guards.pop();
      continue;
    }
    const rest = region.slice(i);
    const atWordBoundary = i === 0 || !/[A-Za-z0-9_]/.test(region[i - 1]);
    if (ch === 'i' && atWordBoundary && /^if[\s(]/.test(rest)) {
      let j = i + 2;
      while (j < region.length && /\s/.test(region[j])) j += 1;
      const braceIdx = (() => {
        for (let k = j; k < region.length; k += 1) {
          const s = skipNoise(region, k);
          if (s !== -1) { k = s - 1; continue; }
          if (region[k] === '{') return k;
        }
        return -1;
      })();
      if (braceIdx !== -1) {
        guards.push({ text: region.slice(j, braceIdx), depth });
        i = braceIdx - 1;
        continue;
      }
    }
    let insertMatch = /^([A-Za-z_][A-Za-z0-9_]*)\s*\[\s*"([^"]+)"\s*\]\s*=\s*json!\s*\(/.exec(rest);
    let keyIndex = 2;
    if (!insertMatch) {
      insertMatch = /^\.insert\(\s*"([^"]+)"(?:\s*\.\s*to_string\s*\(\s*\))?\s*,\s*json!\s*\(/.exec(rest);
      keyIndex = 1;
    }
    if (insertMatch) {
      const jsonOpen = i + insertMatch[0].length - 1;
      const jsonClose = matchDelim(region, jsonOpen, '(', ')', '插入值 json! 参数');
      inserts.push({
        key: insertMatch[keyIndex],
        valueText: region.slice(jsonOpen + 1, jsonClose),
        value: evaluateJsonArg(region.slice(jsonOpen + 1, jsonClose)),
        gate: resolveGate(guards),
      });
      i = jsonClose;
      continue;
    }
  }
}

// ———— 被测契约：按提取出的规则执行，构造三类请求情形的响应根对象 ————

function simulateResponse(detailValue) {
  const flag = detailPredicate(detailValue);
  const response = {};
  for (const entry of K) response[entry.key] = placeholderFor(entry.valueText);
  for (const insert of inserts) {
    const present =
      insert.gate === 'positive' ? flag : insert.gate === 'negative' ? !flag : true;
    if (present) response[insert.key] = insert.value;
  }
  return response;
}

const sortedKeys = (object) => Object.keys(object).sort();
const sortedList = (list) => [...list].sort();

const EXPECTED_K = [
  'version',
  'protocol_version',
  'setup_required',
  'lifecycle',
  'domain_protocol',
  'package_format',
  'platform_handlers',
  'core_inputs',
  'extensions',
  'rpc',
  'worker',
  'project_selection',
  'storage_layout',
  'execution_mode',
  'live',
  'conversations',
  'platform',
  'runtime',
  'harness',
  'sandbox',
];

// ———— 独立行为断言（AC-1..AC-5）————

test('AC-1: detail=1 → 响应根对象含顶层整数 assistant_protocol=1，且由同一 detail 条件正向门控', () => {
  assert.equal(detailPredicate('1'), true, 'I3: detail 规则对字面量 "1" 应判 true（规则执行）');
  const assistantInsert = inserts.find((insert) => insert.key === 'assistant_protocol');
  assert.ok(
    assistantInsert,
    'AC-1: 源码响应构造中应存在 assistant_protocol 的顶层条件插入（冻结基线缺失 → 有效业务 Red）'
  );
  assert.equal(
    assistantInsert.gate,
    'positive',
    'AC-1: assistant_protocol 必须由 detail bool 条件正向门控（不得无条件/取反/其他条件）'
  );
  const response = simulateResponse('1');
  assert.ok(
    Object.hasOwn(response, 'assistant_protocol'),
    'AC-1: detail=1 响应根对象应含顶层键 assistant_protocol'
  );
  const value = response.assistant_protocol;
  assert.equal(value, 1, 'AC-1: assistant_protocol 值应为整数 1（json!(1) 形态）');
  assert.equal(typeof value, 'number', 'AC-1: assistant_protocol 应为 JSON number（非字符串）');
  assert.equal(
    Number.isInteger(value),
    true,
    'AC-1: assistant_protocol 应为整数（serde_json Number(i64)/is_i64 等价），非嵌套对象'
  );
});

test('AC-2: 缺省（无 detail）→ 无 assistant_protocol，根键集合恰为 K', () => {
  assert.equal(detailPredicate(undefined), false, 'I3: detail 缺省应判 false（规则执行）');
  const response = simulateResponse(undefined);
  assert.equal(
    Object.hasOwn(response, 'assistant_protocol'),
    false,
    'AC-2: 缺省响应不得含 assistant_protocol（基线与实现后均须通过）'
  );
  assert.deepEqual(
    sortedKeys(response),
    sortedList(K_KEYS),
    'AC-2: 缺省响应根键集合应恰为既有键集合 K'
  );
});

test('AC-3: detail=0 → 无 assistant_protocol，根键集合与缺省情形一致', () => {
  assert.equal(detailPredicate('0'), false, 'I3: detail="0" 应判 false（规则执行）');
  const response = simulateResponse('0');
  assert.equal(
    Object.hasOwn(response, 'assistant_protocol'),
    false,
    'AC-3: detail=0 响应不得含 assistant_protocol（基线与实现后均须通过）'
  );
  assert.deepEqual(
    sortedKeys(response),
    sortedKeys(simulateResponse(undefined)),
    'AC-3: detail=0 与缺省响应的根键集合应完全一致'
  );
});

test('AC-4: detail=1 → 根键集合 = K ∪ {discovery, assistant_protocol}，既有 20 键无一缺失', () => {
  const response = simulateResponse('1');
  for (const key of K_KEYS) {
    assert.ok(
      Object.hasOwn(response, key),
      `AC-4: 既有顶层键 "${key}" 在 detail=1 响应中不得缺失`
    );
  }
  assert.ok(
    Object.hasOwn(response, 'discovery'),
    'AC-4: detail=1 响应应含既有条件键 discovery（既有行为保持）'
  );
  assert.ok(
    Object.hasOwn(response, 'assistant_protocol'),
    'AC-4: detail=1 响应键集合缺少 assistant_protocol（冻结基线缺失 → 有效业务 Red）'
  );
  assert.deepEqual(
    sortedKeys(response),
    sortedList([...K_KEYS, 'discovery', 'assistant_protocol']),
    'AC-4: detail=1 响应根键集合应恰为 K ∪ {discovery, assistant_protocol}'
  );
});

test('I3/AC-2/AC-3: 非 "1" 其他取值（"2"、""、"true"）与缺省一致 → 无 assistant_protocol', () => {
  for (const detailValue of ['2', '', 'true']) {
    assert.equal(
      detailPredicate(detailValue),
      false,
      `I3: detail="${detailValue}" 应按现有容错规则判 false`
    );
    const response = simulateResponse(detailValue);
    assert.equal(
      Object.hasOwn(response, 'assistant_protocol'),
      false,
      `detail="${detailValue}" 响应不得含 assistant_protocol`
    );
    assert.deepEqual(
      sortedKeys(response),
      sortedList(K_KEYS),
      `detail="${detailValue}" 响应根键集合应恰为 K`
    );
  }
});

test('AC-5: K 恰为既有 20 个顶层键且名称稳定；既有键静态类型不变（version 字符串、protocol_version 数值）', () => {
  assert.deepEqual(
    sortedList(K_KEYS),
    sortedList(EXPECTED_K),
    'AC-5: 响应字面量既有顶层键集合应保持冻结基线的 20 个键（不得改名/增删）'
  );
  assert.equal(
    K_KEYS.includes('discovery'),
    false,
    '既有键集合 K 不应包含条件键 discovery（其按 detail 条件追加）'
  );
  for (const detailValue of [undefined, '0', '1']) {
    const response = simulateResponse(detailValue);
    assert.equal(
      typeof response.version,
      'string',
      'AC-5: 既有键 version 应保持字符串类型'
    );
    assert.equal(
      response.protocol_version,
      1,
      'AC-5: 既有键 protocol_version 应保持数值 1'
    );
    assert.equal(
      typeof response.protocol_version,
      'number',
      'AC-5: 既有键 protocol_version 应保持数值类型'
    );
  }
});
