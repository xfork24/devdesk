/**
 * 独立 Node 契约检查 — Task 98814ba4-74c8-5dd9-8d9f-e0716c098f19
 *（host-gate-actionable-rejections · 设计 G1：Host 签署稿 lint 门禁拒绝报错可行动化与 ports 透传）
 *
 * 运行环境契约：冻结 node_test 运行器；无外部网络；源码只读；仅使用 Node 内建模块。
 * 被检对象（只读）：
 *   crates/host/src/domains/release/lifecycle/draft_lint.rs
 *   crates/host/src/domains/release/lifecycle.rs
 *
 * 断言内容（对应 Task AC）：
 *   TC-1…TC-5（AC-A-1 / AC-A-2，PRD AC-2.3、AC-10.1/10.2/10.3/10.4/10.6）：
 *     五类拒绝（标记取值非布尔 true、端口不符、标记与原稿字段同传/未知字段、覆盖已复核字段、
 *     无稿可引）的报错均含确切键名 "$reviewed_draft" 与至少一种可行修正（调用示例）；
 *     端口不符报错列出本步骤签署稿输出端口列表（ports 参数贯通 prepare 签名与调用方）；
 *     无稿报错给出「先以完整全文（不带标记）建立草稿并正常校验」指引。
 *     基线（draft_lint.rs 三处既有拒绝文案）不含键名/示例/端口列表/指引 → TC-1/2/3/5 在基线失败（有效 Red）。
 *   TC-6（AC-A-3，PRD AC-6 / AC-11.4）：源码级兼容不变量 — issues()/notes/放行与展开逻辑、
 *     prepare 返回结构、draft 资格过滤、非签署稿步骤早退等契约文本未被改动（基线即应通过）。
 *
 * Rust 真实行为验证不在本检查范围（由仓内单测 + 受信 CI 承载，见 Task AC-A-2）。
 */

import { test } from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const ROOT = fileURLToPath(new URL('../../..', import.meta.url));
const DRAFT_LINT_PATH = path.join(ROOT, 'crates/host/src/domains/release/lifecycle/draft_lint.rs');
const LIFECYCLE_PATH = path.join(ROOT, 'crates/host/src/domains/release/lifecycle.rs');

// ---------- 词法感知扫描（跳过字符串/原始字符串/字符字面量/注释） ----------

function forEachToken(src, start, end, cb) {
  let i = start;
  while (i < end && i < src.length) {
    const c = src[i];
    let j = i + 1;
    let type = 'code';
    if (c === '"') {
      j = i + 1;
      while (j < src.length) {
        if (src[j] === '\\') { j += 2; continue; }
        if (src[j] === '"') { j++; break; }
        j++;
      }
      type = 'string';
    } else if (c === 'r') {
      let k = i + 1;
      let hashes = 0;
      while (src[k] === '#') { hashes++; k++; }
      if (src[k] === '"') {
        const term = '"' + '#'.repeat(hashes);
        const e = src.indexOf(term, k + 1);
        j = e === -1 ? end : e + term.length;
        type = 'raw';
      }
    } else if (c === "'") {
      const m = /^'(\\.|[^\\'])'/.exec(src.slice(i, i + 12));
      if (m) { j = i + m[0].length; type = 'char'; }
    } else if (c === '/' && src[i + 1] === '/') {
      const nl = src.indexOf('\n', i);
      j = nl === -1 ? end : nl + 1;
      type = 'comment';
    } else if (c === '/' && src[i + 1] === '*') {
      const e = src.indexOf('*/', i + 2);
      j = e === -1 ? end : e + 2;
      type = 'comment';
    }
    if (cb(type, i, j) === false) return;
    i = j;
  }
}

function unescapeRust(s) {
  return s.replace(/\\(.)/g, (m, ch) => {
    switch (ch) {
      case 'n': return '\n';
      case 't': return '\t';
      case 'r': return '\r';
      case '0': return '\0';
      default: return ch;
    }
  });
}

function collectLiterals(text) {
  const out = [];
  forEachToken(text, 0, text.length, (type, i, j) => {
    if (type === 'string') {
      out.push(unescapeRust(text.slice(i + 1, j - 1)));
    } else if (type === 'raw') {
      const m = /^r(#*)"/.exec(text.slice(i, i + 32));
      const hashes = m ? m[1] : '';
      out.push(text.slice(i + 2 + hashes.length, j - (1 + hashes.length)));
    }
    return true;
  });
  return out;
}

function findMatching(src, openIdx, openCh, closeCh) {
  let depth = 0;
  let found = -1;
  forEachToken(src, openIdx, src.length, (type, i, j) => {
    if (found >= 0) return false;
    if (type !== 'code') return true;
    for (let k = i; k < j; k++) {
      const c = src[k];
      if (c === openCh) depth++;
      else if (c === closeCh) {
        depth--;
        if (depth === 0) { found = k; return false; }
      }
    }
    return true;
  });
  return found;
}

function findFunction(src, nameRe) {
  const m = nameRe.exec(src);
  if (!m) return null;
  const open = src.indexOf('{', m.index + m[0].length);
  if (open === -1) return null;
  const close = findMatching(src, open, '{', '}');
  if (close === -1) return null;
  return {
    start: m.index,
    sig: src.slice(m.index, open),
    bodyStart: open + 1,
    bodyEnd: close,
    body: src.slice(open + 1, close),
  };
}

function extractCalls(src, start, end, name) {
  const out = [];
  const needle = name + '(';
  let i = start;
  for (;;) {
    const at = src.indexOf(needle, i);
    if (at === -1 || at >= end) break;
    const prev = at > 0 ? src[at - 1] : '';
    if (/[A-Za-z0-9_]/.test(prev)) { i = at + 1; continue; }
    const openParen = at + needle.length - 1;
    const closeParen = findMatching(src, openParen, '(', ')');
    if (closeParen === -1 || closeParen >= end) { i = at + 1; continue; }
    out.push({ start: at, args: src.slice(openParen + 1, closeParen) });
    i = closeParen + 1;
  }
  return out;
}

function splitTopArgs(text) {
  const parts = [];
  let depth = 0;
  let start = 0;
  forEachToken(text, 0, text.length, (type, i, j) => {
    if (type !== 'code') return true;
    for (let k = i; k < j; k++) {
      const c = text[k];
      if (c === '(' || c === '[') depth++;
      else if (c === ')' || c === ']') depth--;
      else if (c === ',' && depth === 0) {
        parts.push(text.slice(start, k));
        start = k + 1;
      }
    }
    return true;
  });
  parts.push(text.slice(start));
  return parts.map((p) => p.trim());
}

function firstStringLiteral(src, from) {
  let result = null;
  forEachToken(src, from, src.length, (type, i, j) => {
    if (type === 'string') {
      result = unescapeRust(src.slice(i + 1, j - 1));
      return false;
    }
    if (type === 'raw') {
      const m = /^r(#*)"/.exec(src.slice(i, i + 32));
      const hashes = m ? m[1] : '';
      result = src.slice(i + 2 + hashes.length, j - (1 + hashes.length));
      return false;
    }
    return true;
  });
  return result;
}

function extractStrConsts(src) {
  const consts = {};
  const re = /const\s+([A-Za-z_][A-Za-z0-9_]*)\s*:\s*&\s*str\s*=/g;
  let m;
  while ((m = re.exec(src)) !== null) {
    const val = firstStringLiteral(src, m.index + m[0].length);
    if (val !== null) consts[m[1]] = val;
  }
  return consts;
}

/** err(...) 站点没有自身的条件表达式，取其外围最近一层控制结构（if / else if / match）的条件作为守卫。 */
function nearestGuardCond(src, bodyStart, pos) {
  const before = src.slice(bodyStart, pos);
  const re = /(else\s+if|\bif\b|\bmatch\b)/g;
  let last = null;
  let m;
  while ((m = re.exec(before)) !== null) last = m;
  if (!last) return '';
  const condStart = last.index + last[0].length;
  const brace = before.indexOf('{', condStart);
  const condEnd = brace === -1 ? before.length : brace;
  return before.slice(condStart, condEnd).trim();
}

/** 把报错表达式解析为最终文案：收集字符串字面量，并把 {NAME} 占位替换为同文件 const &str 定义。 */
function resolveMessage(expr, consts) {
  let text = collectLiterals(expr).join('\n');
  text = text.replace(/\{(\w+)(?::[^}]*)?\}/g, (whole, name) =>
    Object.prototype.hasOwnProperty.call(consts, name) ? consts[name] : whole
  );
  if (!text.trim()) {
    const bare = expr
      .replace(/^[\s&]+/, '')
      .replace(/\.(to_owned|to_string)\(\)\s*$/, '')
      .trim();
    if (Object.prototype.hasOwnProperty.call(consts, bare)) text = consts[bare];
  }
  return text;
}

// ---------- 装载被检对象（只读） ----------

function readSource(p) {
  try {
    return readFileSync(p, 'utf8');
  } catch (e) {
    throw new Error(`[测试设施] 无法读取被检源文件 ${p}：${e.message}`);
  }
}

const draftSrc = readSource(DRAFT_LINT_PATH);
const lifecycleSrc = readSource(LIFECYCLE_PATH);
const consts = extractStrConsts(draftSrc);

const prepareFn = findFunction(draftSrc, /fn\s+prepare\s*\(/);
if (!prepareFn) throw new Error('[测试设施] 未能在 draft_lint.rs 中定位 prepare 函数');
const callerFn = findFunction(lifecycleSrc, /fn\s+prepare_delivery_lint\s*\(/);
if (!callerFn) throw new Error('[测试设施] 未能在 lifecycle.rs 中定位 prepare_delivery_lint 函数');

const requireSites = extractCalls(draftSrc, prepareFn.bodyStart, prepareFn.bodyEnd, 'require').map((c) => {
  const parts = splitTopArgs(c.args);
  return { kind: 'require', start: c.start, cond: parts[0] ?? '', msgExpr: parts.slice(1).join(',') };
});
const errSites = extractCalls(draftSrc, prepareFn.bodyStart, prepareFn.bodyEnd, 'err').map((c) => ({
  kind: 'err',
  start: c.start,
  cond: nearestGuardCond(draftSrc, prepareFn.bodyStart, c.start),
  msgExpr: splitTopArgs(c.args).slice(1).join(','),
}));
const sites = [...requireSites, ...errSites];
if (sites.length === 0) {
  throw new Error('[测试设施] 未能在 prepare 函数体内定位到任何 require/err 拒绝调用点（提取器与源码结构不匹配）');
}
for (const s of sites) {
  s.rawMsgExpr = s.msgExpr;
  s.msg = resolveMessage(s.msgExpr, consts);
}

const prepareCalls = extractCalls(lifecycleSrc, callerFn.bodyStart, callerFn.bodyEnd, 'draft_lint::prepare');
if (prepareCalls.length === 0) {
  throw new Error('[测试设施] 未能在 prepare_delivery_lint 中定位 draft_lint::prepare 调用');
}

// ---------- 契约元素判定 ----------

function excerpt(s) {
  const cond = (s.cond || '').replace(/\s+/g, ' ').trim();
  const msg = s.msg.replace(/\s+/g, ' ').trim();
  return `站点[${s.kind}] 条件：${cond || '(外围守卫)'}｜报错文案（解析后）：${msg.slice(0, 200)}`;
}

// F1：标记取值判定 — 条件引用 $reviewed_draft 且对取值做布尔 true 判定（而非仅存在性检查）。
function isF1(s) {
  const c = s.cond || '';
  const hasMarker = /REUSE|"\$reviewed_draft"/.test(c);
  const valueEval =
    /(==|!=)\s*true|Bool|as_bool|is_bool|is_boolean/.test(c) ||
    (/value\[REUSE\]|value\.get\(REUSE\)/.test(c) && !/is_some\(\)|is_none\(\)/.test(c));
  return hasMarker && valueEval;
}
// F2：端口不符 — 条件引用 output（output=false 即 delivery_ref 非本步骤签署稿输出端口）。
function isF2(s) {
  return /\boutput\b/.test(s.cond || '');
}
// F3：标记与原稿字段同传/未知字段 — 条件引用准许追加字段白名单。
function isF3(s) {
  const c = s.cond || '';
  return ['"coverage"', '"resolutions"', '"complete"', '"open"'].filter((f) => c.includes(f)).length >= 2;
}
// F4：覆盖已复核字段 — 条件判定字段已存在于 draft。
function isF4(s) {
  return /get\(k\)|contains_key/.test(s.cond || '');
}
// F5：无稿可引 — 报错文案表达「没有可引用的已复核 draft」。缺稿措辞须紧绑「可引用/已复核/稿」，
// 避免误匹配覆盖类报错中的「draft 尚不存在某字段」等字样。
function isF5(s) {
  const absence = /(没有|无|缺|找不到)[^。；\n]{0,10}可引用|(没有|无|缺|找不到)[^。；\n]{0,10}已复核|无稿可引|无稿|不可引用/;
  return absence.test(s.msg) && /draft|设计|稿/.test(s.msg);
}

const hasKeyName = (msg) => /\$reviewed_draft/.test(msg);
const hasExample = (msg) => /"\$reviewed_draft"\s*:\s*true/.test(msg);
const hasRemoveMarkerFix = (msg) =>
  /(去掉|移除|删除|不传|省略|不携带|无需携带|不再携带)/.test(msg) && /完整全文|全文/.test(msg);
const hasProtection = (msg) =>
  /(逐字|复制|保留|保护|不允许覆盖|不可覆盖|不能覆盖|覆盖已复核|已复核字段)/.test(msg);
const hasFourFields = (msg) =>
  ['coverage', 'resolutions', 'complete', 'open'].every((f) => msg.includes(f));
const hasBuildDraftGuidance = (msg) =>
  msg.includes('完整全文') && msg.includes('不带标记') && msg.includes('草稿') && msg.includes('校验');

function runChecks(checks) {
  const failed = checks.filter((c) => !c.ok);
  assert.ok(
    failed.length === 0,
    `共 ${checks.length} 项契约检查，${failed.length} 项未满足：\n` +
      failed.map((c) => `  ✗ ${c.label}${c.detail ? `\n    ${c.detail}` : ''}`).join('\n')
  );
}

// ---------- 用例 ----------

test('TC-1 标记取值非布尔 true：拒绝报错含确切键名、调用示例与替代修正', () => {
  const f1 = sites.filter(isF1);
  assert.ok(
    f1.length >= 1,
    '测试契约：未能在 prepare 中定位「标记取值」拒绝分支（条件应引用 $reviewed_draft 且对取值做布尔 true 判定）'
  );
  const checks = [];
  for (const s of f1) {
    checks.push({ ok: hasKeyName(s.msg), label: '报错含确切键名 "$reviewed_draft"', detail: excerpt(s) });
    checks.push({ ok: hasExample(s.msg), label: '报错含调用示例（value 传 {"$reviewed_draft":true,…}）', detail: excerpt(s) });
    checks.push({ ok: hasRemoveMarkerFix(s.msg), label: '报错含替代修正（去掉该键按完整全文校验）', detail: excerpt(s) });
  }
  runChecks(checks);
});

test('TC-2 端口不符：报错列出本步骤签署稿输出端口（ports 贯通签名与调用方）', () => {
  const checks = [];
  checks.push({
    ok: /ports\s*:/.test(prepareFn.sig),
    label: 'prepare 签名接收 ports 参数（本步骤签署稿输出端口的 delivery_ref 列表）',
    detail: prepareFn.sig.replace(/\s+/g, ' ').trim(),
  });
  const f2 = sites.filter(isF2);
  assert.ok(
    f2.length >= 1,
    '测试契约：未能在 prepare 中定位「端口不符（output=false）」拒绝分支（条件应引用 output）'
  );
  for (const s of f2) {
    checks.push({
      ok: /\bports\b/.test(s.rawMsgExpr),
      label: '端口不符报错引用 ports（运行时列出本步骤签署稿输出端口列表）',
      detail: excerpt(s),
    });
    checks.push({ ok: hasKeyName(s.msg), label: '报错含确切键名 "$reviewed_draft"', detail: excerpt(s) });
    checks.push({ ok: hasExample(s.msg), label: '报错含调用示例（value 传 {"$reviewed_draft":true,…}）', detail: excerpt(s) });
  }
  const call = prepareCalls[0];
  const argCount = splitTopArgs(call.args).filter((p) => p.length > 0).length;
  checks.push({
    ok: argCount >= 4,
    label: '调用方 draft_lint::prepare 传入 4 个实参（draft、output、ports、value）',
    detail: call.args.replace(/\s+/g, ' ').trim(),
  });
  checks.push({
    ok: /(collect\b|Vec<&str>|to_vec\(\)|\bports\b)/.test(callerFn.body),
    label: '调用方从 steps 计算本步骤签署稿输出端口列表（collect/Vec/ports 构造）',
    detail: callerFn.body.replace(/\s+/g, ' ').trim().slice(0, 300),
  });
  runChecks(checks);
});

test('TC-3 标记与原稿字段同传/未知字段：报错含两种可行修正', () => {
  const f3 = sites.filter(isF3);
  assert.ok(
    f3.length >= 1,
    '测试契约：未能在 prepare 中定位「白名单外字段」拒绝分支（条件应引用 coverage/resolutions/complete/open 白名单）'
  );
  const checks = [];
  for (const s of f3) {
    checks.push({ ok: hasKeyName(s.msg), label: '报错含确切键名 "$reviewed_draft"', detail: excerpt(s) });
    checks.push({ ok: hasExample(s.msg), label: '报错含简写调用示例（第二种修正）', detail: excerpt(s) });
    checks.push({ ok: hasRemoveMarkerFix(s.msg), label: '报错含第一种修正（去掉标记按完整全文校验）', detail: excerpt(s) });
  }
  runChecks(checks);
});

test('TC-4 覆盖已复核字段：报错含保护规则与准许追加字段清单', () => {
  const f4 = sites.filter(isF4);
  assert.ok(
    f4.length >= 1,
    '测试契约：未能在 prepare 中定位「覆盖已复核字段」拒绝分支（条件应判定字段已存在于 draft）'
  );
  const checks = [];
  for (const s of f4) {
    checks.push({ ok: hasKeyName(s.msg), label: '报错含确切键名 "$reviewed_draft"', detail: excerpt(s) });
    checks.push({ ok: hasExample(s.msg), label: '报错含调用示例（仅追加准许字段的简写形态）', detail: excerpt(s) });
    checks.push({ ok: hasProtection(s.msg), label: '报错含保护规则说明（已复核字段逐字保留，不允许覆盖）', detail: excerpt(s) });
    checks.push({ ok: hasFourFields(s.msg), label: '报错含准许追加字段清单（coverage/resolutions/complete/open）', detail: excerpt(s) });
  }
  runChecks(checks);
});

test('TC-5 无稿可引：报错给出「先以完整全文（不带标记）建立草稿并正常校验」指引', () => {
  const f5 = sites.filter(isF5);
  assert.ok(
    f5.length >= 1,
    '测试契约：未能在 prepare 中定位「无稿可引」拒绝站点（报错应表达本步骤没有可引用的已复核 draft）'
  );
  const checks = [];
  for (const s of f5) {
    checks.push({ ok: hasKeyName(s.msg), label: '报错含确切键名 "$reviewed_draft"', detail: excerpt(s) });
    checks.push({ ok: hasExample(s.msg), label: '报错含调用示例（value 传 {"$reviewed_draft":true,…}）', detail: excerpt(s) });
    checks.push({
      ok: hasBuildDraftGuidance(s.msg),
      label: '报错含指引：先以完整全文（不带标记）建立草稿并正常校验',
      detail: excerpt(s),
    });
  }
  runChecks(checks);
});

test('TC-6 兼容不变量：issues()/notes/放行与展开逻辑/返回结构/非签署稿早退未被改动', () => {
  const b = prepareFn.body;
  const lc = callerFn.body;
  const checks = [];
  checks.push({ ok: /pub\(super\) fn issues\(/.test(draftSrc), label: 'issues() 保持 pub(super) 可见性与原签名' });
  checks.push({
    ok: /Rule::S13\.issue/.test(draftSrc) && /Rule::S14\.issue/.test(draftSrc) && /Rule::S16\.issue/.test(draftSrc),
    label: 'issues() 的 S13/S14/S16 规则产出保持',
  });
  checks.push({ ok: draftSrc.includes('把应由平台识别的预期格值写进了确认答复'), label: 'S14 契约文案保持' });
  checks.push({ ok: draftSrc.includes('requires_rpc 声明了'), label: 'S16 契约文案保持' });
  checks.push({ ok: /留验/.test(draftSrc), label: 'S13 留验规则文案保持' });
  checks.push({ ok: /const HINT\s*:\s*&str/.test(draftSrc), label: 'notes 文案常量 HINT 保留' });
  checks.push({ ok: /notes\.push\(HINT/.test(b), label: 'notes 提示机制保留' });
  checks.push({
    ok: /value\["verification"\]\["kind"\]\s*==\s*"service"/.test(b),
    label: '放行分支保留（无标记的完整全文照常按原规则校验 / notes 提示）',
  });
  const gate = b.indexOf('value.get(REUSE)');
  checks.push({
    ok: gate >= 0 && sites.every((s) => s.start > prepareFn.bodyStart + gate),
    label: '所有拒绝站点均位于 marker 存在性守卫之后（无标记的 value 不会被新拒绝）',
  });
  checks.push({ ok: /draft\.clone\(\)/.test(b), label: '简写展开保留 draft 逐字复制' });
  checks.push({
    ok: ['"coverage"', '"resolutions"', '"complete"', '"open"'].every((f) => b.includes(f)),
    label: '准许追加字段白名单（coverage/resolutions/complete/open）保留',
  });
  checks.push({ ok: /expanded\s*=\s*Some\(/.test(b), label: '展开结果返回（expanded = Some(…)）保留' });
  checks.push({ ok: /\.is_none\(\)/.test(b), label: '白名单追加仅限 draft 尚不存在的字段' });
  checks.push({
    ok: /Result<\(Option<Value>, Vec<String>\)>/.test(prepareFn.sig),
    label: 'prepare 返回结构 Result<(Option<Value>, Vec<String>)> 不变',
  });
  checks.push({
    ok: /d\["verification"\]\["kind"\]\s*==\s*"service"/.test(b) && /d\["blueprint"\]\["items"\]\.is_array\(\)/.test(b),
    label: 'draft 资格过滤（service + blueprint.items 数组）不变',
  });
  checks.push({
    ok: /if !managed_steps\(steps\)/.test(lc) && /Ok\(\(None, Vec::new\(\)\)\)/.test(lc),
    label: '非签署稿（非 managed）步骤早退不变（五种 lint 形态行为不受影响）',
  });
  checks.push({ ok: /inputs\.get\("draft"\)/.test(lc), label: 'draft 取自 execution.inputs 不变' });
  checks.push({
    ok: /delivery_ref\s*==\s*delivery_ref|delivery_ref/.test(lc),
    label: 'output 由步骤输出端口 delivery_ref 匹配计算不变',
  });
  runChecks(checks);
});
