/**
 * 离线 Node 契约检查：配置同步幂等修复（同内容不可变记录保留既有行）。
 *
 * Task: 181d57f6-bd7f-5b91-a8f0-251cf52b98dd（sync_immutable_idempotency_fix / 211fb7a 最小单 Task）。
 * 绑定：已批准设计文档「接口与数据 · 判定真值表」（AC-1/AC-2/AC-3 判定契约）与冻结样例对
 *       （harness_materialization：global created_at=1798262504512，project created_at=1798248040111，
 *        内容+摘要完全相同）。
 *
 * 运行（冻结 independent_runner=node_test，Node 24，见 .nvmrc）：
 *   node --test tests/independent/configuration_sync_immutable_contract.mjs
 *
 * 约束：仅用 Node 内建模块（node:test / node:assert / node:fs / node:path / node:url），
 *       不联网、不安装依赖、不依赖 Rust 工具链；临时产物不写入仓库。
 * 绑定方式：设计真值表的可执行规范性 oracle（JS 侧逐行求值）+ 设计声明判定谓词
 *       「命名与位置」的源码级稳定绑定。实现岗不得修改本文件；断言口径以设计文档为唯一权威。
 *
 * 红/绿判准：对冻结基线（revision 955e93f5a384c6055b2c479d5885566f9efc546c）运行时，
 *       源码绑定用例必须红在业务断言上（基线缺少 same_immutable_content 判定谓词与不可变
 *       归一化分支，把同内容不可变对判为「变更」并触发 SQLite 1811——即缺陷本体），
 *       而非语法/装载/环境错误；实现完成后同一套用例必须全部通过（绿）。
 */

import { test } from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const REPO_ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..', '..');

function readSource(relativePath) {
  return readFileSync(path.join(REPO_ROOT, relativePath), 'utf8');
}

const PUBLICATION_PATH = 'crates/core/src/configuration/catalog/configuration_publication.rs';
const CATALOG_SYNC_PATH = 'crates/core/src/configuration/catalog/catalog_sync.rs';
const CATALOG_PATH = 'crates/core/src/configuration/catalog/configuration_catalog.rs';
const GOVERNANCE_PATH = 'crates/domain/src/configuration/governance.rs';
const TRIGGER_PATHS = [
  'sql/project/schema.sql',
  'sql/global/schema.sql',
  'sql/project/schema-v64.sql',
];

const publicationSrc = readSource(PUBLICATION_PATH);
const catalogSyncSrc = readSource(CATALOG_SYNC_PATH);
const catalogSrc = readSource(CATALOG_PATH);
const governanceSrc = readSource(GOVERNANCE_PATH);

// ---------- 源码抽取辅助 ----------

function extractFnBody(src, defRegex) {
  const m = src.match(defRegex);
  if (!m) return null;
  const open = src.indexOf('{', m.index + m[0].length - 1);
  if (open < 0) return null;
  let depth = 0;
  for (let i = open; i < src.length; i += 1) {
    const c = src[i];
    if (c === '{') depth += 1;
    else if (c === '}') {
      depth -= 1;
      if (depth === 0) return src.slice(open + 1, i);
    }
  }
  return null;
}

function stripComments(src) {
  return src.replace(/\/\/[^\n]*/g, ' ').replace(/\/\*[\s\S]*?\*\//g, ' ');
}

function functionNamesWhoseBodyUses(src, needle) {
  const names = [];
  const re = /\bfn\s+([A-Za-z_][A-Za-z0-9_]*)/g;
  let m;
  while ((m = re.exec(src)) !== null) {
    const body = extractFnBody(src.slice(m.index), new RegExp(`fn\\s+${m[1]}\\s*\\(`));
    if (body !== null && body.includes(needle)) names.push(m[1]);
  }
  return names;
}

// ---------- 判定真值表 oracle（规范性语义，与设计文档「判定真值表」逐行对应） ----------

// ConfigurationRecord（governance.rs）结构字段：真值表口径的唯一权威来源。
const structBody =
  governanceSrc.match(/pub struct ConfigurationRecord\s*\{([\s\S]*?)\n\}/)?.[1] ?? null;
const structFields =
  structBody === null
    ? []
    : [...structBody.matchAll(/\bpub\s+((?:r#)?[A-Za-z_][A-Za-z0-9_]*)\s*:/g)].map((m) => m[1]);
const EXPECTED_STRUCT_FIELDS = [
  'id',
  'r#type',
  'definition_id',
  'scope',
  'name',
  'version',
  'supersedes',
  'content_hash',
  'refs',
  'data',
  'immutable',
  'revision',
  'created_at',
];
// per-store 元列：设计不变量 3——判定不得把 revision/created_at 当作内容差异。
const META_COLUMNS = ['revision', 'created_at'];
const CONTENT_FIELDS_RUST = EXPECTED_STRUCT_FIELDS.filter(
  (f) => !META_COLUMNS.includes(f) && f !== 'id',
);
const FIELD_MAP = (f) => (f === 'r#type' ? 'type' : f);
const CONTENT_FIELDS_JS = CONTENT_FIELDS_RUST.map(FIELD_MAP);

// is_source_definition / source() 语义（governance.rs / source.rs），oracle 需与现行实现一致。
const defListBody =
  governanceSrc.match(/pub fn is_definition\(&self\) -> bool \{\s*\[([\s\S]*?)\]/)?.[1] ?? '';
const DEFINITION_KINDS = [...defListBody.matchAll(/"([^"]+)"/g)].map((m) => m[1]);
const srcDefBody =
  governanceSrc.match(/pub fn is_source_definition\(&self\) -> bool \{([\s\S]*?)\n    \}/)?.[1] ??
  '';
const SOURCE_ONLY_KINDS = [...srcDefBody.matchAll(/"([^"]+)"/g)].map((m) => m[1]);

function isSourceDefinition(record) {
  return (
    DEFINITION_KINDS.includes(record.type) || SOURCE_ONLY_KINDS.includes(record.type)
  );
}

// source()（source.rs）：仅含 type/identity(=definition_id)/revision(=version)/name/scope/refs/data。
function sourceOf(record) {
  return {
    type: record.type,
    identity: record.definition_id,
    revision: record.version,
    name: record.name,
    scope: record.scope,
    refs: record.refs,
    data: record.data,
  };
}

function deepEqual(a, b) {
  if (a === b) return true;
  if (typeof a !== typeof b) return false;
  if (a === null || b === null || typeof a !== 'object') return false;
  if (Array.isArray(a) !== Array.isArray(b)) return false;
  const ka = Object.keys(a);
  const kb = Object.keys(b);
  if (ka.length !== kb.length) return false;
  return ka.every((k) => Object.prototype.hasOwnProperty.call(b, k) && deepEqual(a[k], b[k]));
}

// 设计声明判定谓词：前置 a.id==b.id 且双方 immutable；除 per-store 元列外全字段相等 → true。
function sameImmutableContent(a, b) {
  return CONTENT_FIELDS_JS.every((f) => deepEqual(a[f], b[f]));
}

function fullRecordEqual(a, b) {
  return deepEqual(a, b);
}

// 设计声明 content_changed 修改后语义（伪码）：
//   is_source_definition → source() 比较（不变）；
//   双 immutable → !same_immutable_content（新增归一化）；
//   否则 → 现行规则（old != new 且 old != new{revision: old.revision}）。
function contentChanged(oldRec, newRec) {
  if (oldRec === null) return true; // 真值表：本库无该 ID → 变更（新增 INSERT 路径）
  if (isSourceDefinition(newRec)) return !deepEqual(sourceOf(oldRec), sourceOf(newRec));
  if (oldRec.immutable && newRec.immutable) return !sameImmutableContent(oldRec, newRec);
  return (
    !fullRecordEqual(oldRec, newRec) &&
    !fullRecordEqual(oldRec, { ...newRec, revision: oldRec.revision })
  );
}

// 冻结样例对（AC-1 实例）：harness_materialization 同 ID，内容+摘要相同，仅 created_at 不同。
const FROZEN_PAIR = {
  id: 'harness_materialization:shared',
  globalCreatedAt: 1798262504512,
  projectCreatedAt: 1798248040111,
  contentHash: `sha256:${'a'.repeat(64)}`,
};

function makeRecord(overrides = {}) {
  return {
    id: FROZEN_PAIR.id,
    type: 'harness_materialization',
    definition_id: 'harness.core.default',
    scope: 'global',
    name: '默认 Harness 物化',
    version: 1,
    supersedes: null,
    content_hash: FROZEN_PAIR.contentHash,
    refs: { harness_ref: 'harness.core.default' },
    data: { provider: 'builtin', materialization: 'default' },
    immutable: true,
    revision: 3,
    created_at: FROZEN_PAIR.projectCreatedAt,
    ...overrides,
  };
}

const globalRow = makeRecord({ created_at: FROZEN_PAIR.globalCreatedAt });
const projectRow = makeRecord({ created_at: FROZEN_PAIR.projectCreatedAt });

// ---------- 测试设施自检（先验证测试设施，再验证业务行为） ----------

test('测试设施自检：ConfigurationRecord 字段与真值表口径、目录同步范围一致', () => {
  assert.ok(structBody !== null, 'governance.rs 必须声明 ConfigurationRecord 结构');
  assert.deepEqual(
    [...structFields].sort(),
    [...EXPECTED_STRUCT_FIELDS].sort(),
    'ConfigurationRecord 字段清单与真值表口径不一致：若新增 per-store 元列，须按设计「已知局限」扩展归一化清单',
  );
  assert.ok(DEFINITION_KINDS.length > 0, 'is_definition 清单必须可解析（governance.rs）');
  assert.deepEqual(
    SOURCE_ONLY_KINDS,
    ['project_configuration', 'integration_project_configuration'],
    'is_source_definition 的额外类型清单必须与现行实现一致',
  );
  assert.ok(
    catalogSrc.includes('"harness_materialization"'),
    '冻结样例类型 harness_materialization 必须在 CATALOG_RECORD_KINDS 目录同步范围内',
  );
});

// ---------- 真值表（规范性 oracle，红/绿两轮均须通过） ----------

test('AC-1 真值表：同 ID 双不可变、仅 created_at/revision 不同 → 判未变更，保留既有行', () => {
  assert.equal(globalRow.id, projectRow.id, '冻结样例对必须同 ID');
  assert.deepEqual(
    {
      content_hash: globalRow.content_hash,
      refs: globalRow.refs,
      data: globalRow.data,
      immutable: globalRow.immutable,
    },
    {
      content_hash: projectRow.content_hash,
      refs: projectRow.refs,
      data: projectRow.data,
      immutable: projectRow.immutable,
    },
    '冻结样例对：内容+摘要完全相同',
  );
  assert.notEqual(
    globalRow.created_at,
    projectRow.created_at,
    '冻结样例对仅 created_at 不同（global=1798262504512，project=1798248040111）',
  );
  assert.equal(
    sameImmutableContent(globalRow, projectRow),
    true,
    'same_immutable_content(冻结样例对) 必须为 true',
  );
  assert.equal(sameImmutableContent(projectRow, globalRow), true, '判定必须对称');
  assert.equal(
    contentChanged(projectRow, globalRow),
    false,
    '同内容不可变对必须判未变更：保留既有行（含 created_at 不被改写）、不产生无效写事务、同步完成、不再报 SQLite 1811',
  );
  assert.equal(contentChanged(globalRow, projectRow), false, '反方向同样判未变更');
  assert.equal(
    contentChanged(projectRow, { ...projectRow, revision: projectRow.revision + 1 }),
    false,
    '仅 revision 不同 → 未变更',
  );
  assert.equal(
    contentChanged(projectRow, { ...projectRow, created_at: projectRow.created_at + 1 }),
    false,
    '仅 created_at 不同 → 未变更',
  );
  assert.equal(
    contentChanged(projectRow, {
      ...projectRow,
      revision: projectRow.revision + 1,
      created_at: projectRow.created_at + 7,
    }),
    false,
    'revision 与 created_at 同时不同 → 仍判未变更',
  );
});

test('AC-2 真值表：同 ID 双不可变、任一非元列字段不同 → 照旧判变更（拒绝路径不放宽）', () => {
  const variants = {
    type: 'harness_materialization_retirement',
    definition_id: 'harness.core.other',
    scope: 'global-other',
    name: '其他名称',
    version: 2,
    supersedes: 'harness.core.default:1',
    content_hash: `sha256:${'f'.repeat(64)}`,
    refs: { harness_ref: 'harness.core.other' },
    data: { provider: 'other', materialization: 'default' },
  };
  for (const [field, value] of Object.entries(variants)) {
    const incoming = { ...projectRow, [field]: value };
    assert.equal(
      sameImmutableContent(projectRow, incoming),
      false,
      `字段 ${field} 不同 → same_immutable_content 必须为 false`,
    );
    assert.equal(
      contentChanged(projectRow, incoming),
      true,
      `字段 ${field} 不同 → 必须判变更：照旧走既有拒绝路径、不写入，既有数据保持不变`,
    );
  }
});

test('AC-3 真值表：可变行仅元列差异照旧判变更（revision+1 推进，现行规则不回归）', () => {
  const mutableIncoming = { ...projectRow, immutable: false, created_at: projectRow.created_at + 5 };
  assert.equal(
    contentChanged(projectRow, mutableIncoming),
    true,
    '任一侧可变、仅 created_at 不同 → 照旧判变更（推进 revision+1，与修复前一致）',
  );
  const mutableOld = { ...projectRow, immutable: false };
  assert.equal(
    contentChanged(mutableOld, { ...mutableOld, revision: mutableOld.revision + 1 }),
    false,
    '双方可变、仅 revision 不同 → 现行规则照旧不判变更（不回归）',
  );
  assert.equal(
    contentChanged(mutableOld, { ...mutableOld, created_at: mutableOld.created_at + 9 }),
    true,
    '双方可变、仅 created_at 不同 → 照旧判变更（现行规则保留，不归一化可变行元时间）',
  );
});

test('AC-3 真值表：源定义记录对保持现行 source() 比较（分支在前、完全不变）', () => {
  const wfOld = makeRecord({
    type: 'workflow',
    definition_id: 'wf.demo',
    content_hash: `sha256:${'1'.repeat(64)}`,
    refs: { role_ref: 'role.demo' },
    data: { steps: [] },
    created_at: 1000,
    revision: 1,
  });
  assert.equal(isSourceDefinition(wfOld), true, 'workflow 属源定义记录');
  const wfSame = { ...wfOld, revision: 2, created_at: 2000 };
  assert.equal(
    contentChanged(wfOld, wfSame),
    false,
    '源定义对仅元列不同 → source() 相等 → 照旧不判变更（既有行为保持）',
  );
  assert.equal(
    contentChanged(wfOld, { ...wfSame, data: { steps: [{ changed: true }] } }),
    true,
    '源定义对 data 不同 → source() 不同 → 判变更',
  );
  assert.equal(
    contentChanged(wfOld, { ...wfSame, version: wfOld.version + 1 }),
    true,
    '源定义对 version 不同 → source() 不同 → 判变更',
  );
  const pcOld = makeRecord({
    type: 'project_configuration',
    definition_id: 'pc.demo',
    content_hash: `sha256:${'2'.repeat(64)}`,
    created_at: 1000,
    revision: 1,
  });
  assert.equal(
    contentChanged(pcOld, { ...pcOld, created_at: 2000 }),
    false,
    'project_configuration 同属源定义分支：源定义分支必须保持在不可变归一化分支之前',
  );
});

test('AC-3 真值表：本库无该 ID → 照旧判新增（INSERT 路径保留）', () => {
  assert.equal(
    contentChanged(null, projectRow),
    true,
    '无既有行 → 视为变更（新增）；合并点追加路径由源码绑定用例保障',
  );
});

// ---------- 源码级契约绑定（修复前基线在此红：缺少目标功能 = 缺陷本体） ----------

test('契约绑定：configuration_publication.rs 按设计声明提供 pub(crate) fn same_immutable_content', () => {
  assert.ok(
    /pub\(crate\)\s+fn\s+same_immutable_content\s*\(\s*\w+\s*:\s*&ConfigurationRecord\s*,\s*\w+\s*:\s*&ConfigurationRecord\s*,?\s*\)\s*->\s*bool/.test(
      publicationSrc,
    ),
    '设计声明的判定谓词必须以 pub(crate) fn same_immutable_content(a: &ConfigurationRecord, b: &ConfigurationRecord) -> bool 落在 configuration_publication.rs（命名与位置不得偏离设计声明）',
  );
});

test('契约绑定：content_changed 对不可变对归一化元时间（权威防线；基线红 = 复现「同内容对被判变更」缺陷）', () => {
  const body = extractFnBody(publicationSrc, /fn\s+content_changed\s*\(/);
  assert.ok(body !== null, 'content_changed 必须存在于 configuration_publication.rs');
  assert.ok(
    /content_changed\(v,\s*r\)/.test(publicationSrc),
    '发布判定过滤器必须继续经 content_changed 汇聚全部调用方（后台同步、RPC 回写、领域源采纳——权威防线）',
  );
  const clean = stripComments(body);
  assert.ok(
    clean.includes('same_immutable_content'),
    '同 ID 双不可变、仅 revision/created_at 不同必须判未变更：content_changed 必须对不可变对调用 same_immutable_content 归一化。修复前基线仅归一化 revision，把同内容不可变对判为变更并触发 SQLite 1811 中断回写——本断言失败即复现该缺陷',
  );
  const iSource = clean.indexOf('is_source_definition');
  const iPredicate = clean.indexOf('same_immutable_content');
  assert.ok(
    iSource >= 0 && iPredicate > iSource,
    '源定义分支（is_source_definition → source() 比较）必须保持在不可变归一化分支之前且不被移除',
  );
  assert.ok(
    clean.includes('old.immutable') && clean.includes('new.immutable'),
    '归一化必须仅作用于双方均不可变的记录对（可变行语义不变，AC-3 不回归）',
  );
  assert.ok(
    clean.includes('revision: old.revision'),
    '可变行现行规则（仅归一化 revision 的 old != new 且 old != new{revision: old.revision}）必须原样保留',
  );
});

test('契约绑定：same_immutable_content 覆盖全部内容字段，且不把元列当作内容差异', () => {
  const body = extractFnBody(publicationSrc, /pub\(crate\)\s+fn\s+same_immutable_content\s*\(/);
  assert.ok(body !== null, '谓词体必须存在于 configuration_publication.rs');
  const clean = stripComments(body);
  assert.ok(
    !/return\s+(true|false)\s*;?\s*$/.test(clean.trim()),
    '谓词不得退化为常量判定：只有内容确实相同才允许保留既有行',
  );
  const coversAll = CONTENT_FIELDS_RUST.every((f) => clean.includes(f));
  const metaFree = !clean.includes('created_at') && !clean.includes('revision');
  const metaPresent = clean.includes('created_at') && clean.includes('revision');
  const normalizeEvidence =
    /\.\./.test(clean) ||
    /clone\(\)/.test(clean) ||
    /(revision|created_at)\s*=[^=]/.test(clean);
  assert.ok(
    (coversAll && metaFree) || (metaPresent && normalizeEvidence),
    '谓词必须比较除 revision/created_at 外的全部内容字段（r#type、definition_id、scope、name、version、supersedes、content_hash、refs、data、immutable），或先归一化元列再整行比较；不得忽略任何内容字段差异，也不得把元列当作内容差异（设计不变量 3）',
  );
});

test('契约绑定：catalog_sync.rs 两处合并点对同内容不可变对保留既有行（幂等语义源头）', () => {
  const helpers = functionNamesWhoseBodyUses(catalogSyncSrc, 'same_immutable_content');
  const appliesJudgmentAt = (idx) => {
    const win = catalogSyncSrc.slice(Math.max(0, idx - 900), Math.min(catalogSyncSrc.length, idx + 900));
    return (
      win.includes('same_immutable_content') || helpers.some((name) => win.includes(name))
    );
  };
  const siteRoleDirectory = catalogSyncSrc.indexOf(
    'directory.governance.iter_mut().find(|r| r.id == role.id)',
  );
  assert.ok(
    siteRoleDirectory >= 0,
    'role-directory 合并点必须保留既有定位（现行替换/追加逻辑不变）',
  );
  assert.ok(
    appliesJudgmentAt(siteRoleDirectory),
    'role-directory 合并点：同 ID 且 same_immutable_content 成立时必须保留本库既有行（候选不改写，既有 created_at 不被覆盖）。修复前基线无条件整体替换来件——本断言失败即复现缺陷',
  );
  const siteProjectCopy = catalogSyncSrc.indexOf(
    'next.governance.iter_mut().find(|r| r.id == record.id)',
  );
  assert.ok(siteProjectCopy >= 0, '项目侧全局记录拷贝合并点必须保留既有定位');
  assert.ok(
    appliesJudgmentAt(siteProjectCopy),
    '项目侧拷贝合并点：同 ID 且 same_immutable_content 成立时必须保留既有行（候选与库态收敛，指纹/空 changes 短路生效，不再发起无效写事务）',
  );
  assert.ok(
    catalogSyncSrc.includes('next.governance.push(record.clone())'),
    '本库无该 ID 的追加（INSERT）路径必须原样保留（AC-3 不回归）',
  );
});

test('AC-2 边界：不可变拒绝路径（SQL 触发器）必须原样保留，禁止放宽', () => {
  for (const rel of TRIGGER_PATHS) {
    const src = readSource(rel);
    assert.ok(
      /CREATE TRIGGER governance_immutable_update BEFORE UPDATE ON governance_records WHEN OLD\.immutable=1 BEGIN SELECT RAISE\(ABORT,'immutable configuration'\); END;/.test(
        src,
      ),
      `${rel} 的 governance_immutable_update 触发器必须原样保留：真实冲突照旧 RAISE(ABORT) 拒绝，不得放宽或绕过`,
    );
  }
});
