// 试装验收场景夹具（项目回归用，正式测试位于 plugins/domain-onboarding/shared/trial-rules/tests/）。
// 业务条件只出现在夹具里：签署项文本与试装记录均为合成数据，不进入岗位技能或流程控制。

export const SIGNED_BRIEF = [
  { id: "S1", text: "在改码前核对并保存锁定基线记录，基线记录需绑定本候选。" },
  { id: "S2", text: "在同一隔离项目按 v1→v2→v1 办理合成样例并依次取得序号，随后按原文件 ID 回读，与原始记录逐份核对名称、摘要和列数。" },
  { id: "S3", text: "由试点人交互提交正式首单并确认执行结果。" },
];

export const SIGNED_BRIEF_B = [
  { id: "P1", text: "由试点人交互提交正式首单并确认执行结果。" },
  { id: "P2", text: "试装中办理一个合成样例并保留执行记录。" },
  { id: "P3", text: "上线前保留的样例执行记录完整可核对。" },
];

/** 证据完整且逐项绑定的试装记录集：改码前基线（可信原件、改码前时点、绑定本候选）、
 *  版本往返序号 1/2/3 且轨迹与条款箭头链一致、按原文件 ID 回读且逐维对照一致、均关联本候选。 */
export function fullRecords(project = "proj-iso-1") {
  return [
    { id: "ev-base-1", kind: "pre_change_baseline", project, candidate: "bld-1", timing: "before_change", source: "original", files: [{ id: "orig-1" }, { id: "orig-2" }, { id: "orig-3" }] },
    { id: "ev-round-1", kind: "version_roundtrip", project, candidate: "bld-1", sequence: 1, version: "v1" },
    { id: "ev-round-2", kind: "version_roundtrip", project, candidate: "bld-1", sequence: 2, version: "v2" },
    { id: "ev-round-3", kind: "version_roundtrip", project, candidate: "bld-1", sequence: 3, version: "v1" },
    { id: "ev-read-1", kind: "readback", project, candidate: "bld-1", source_id: "orig-1", match: true, compared: ["名称", "摘要", "列数"] },
    { id: "ev-read-2", kind: "readback", project, candidate: "bld-1", source_id: "orig-2", match: true, compared: ["名称", "摘要", "列数"] },
  ];
}

export function baseCandidate(records, project = "proj-iso-1", brief = SIGNED_BRIEF) {
  return {
    build_id: "bld-1",
    evidence: { receipts: [{ id: "rcpt-reg-1" }, { id: "rcpt-t3-1" }, { id: "rcpt-restart-1" }], open: brief },
    trial: { project, records },
  };
}

export function baseReport(opinions) {
  return { receipts: ["rcpt-reg-1", "rcpt-t3-1", "rcpt-restart-1"], opinions };
}

export const s3Deferred = () => ({
  id: "S3",
  verdict: "not_reviewed",
  evidence: "只有正式首单才能观察试点人交互提交与执行结果；首单核验内容：核对试点人交互提交与执行结果",
  defer: { reason: "已签条款约定由试点人在正式首单交互确认", first_order_check: "核对试点人交互提交与执行结果" },
});

export const s2Passed = () => ({
  id: "S2",
  verdict: "passed",
  evidence: "依据 ev-round-1、ev-round-2、ev-round-3 依次取得序号 1、2、3；ev-read-1、ev-read-2 按原文件 ID 回读并逐份核对名称、摘要、列数一致",
});

export const s1Passed = () => ({ id: "S1", verdict: "passed", evidence: "依据 ev-base-1 改码前基线记录，绑定本候选" });

export const fullPassReport = () => baseReport([s1Passed(), s2Passed(), s3Deferred()]);

export function structuredScenario() {
  const candidate = baseCandidate(fullRecords(), "proj-iso-1", [
    { id: "combined", text: SIGNED_BRIEF.map(({ text }) => text).slice(0, 2).join(" ") },
    { id: "handover", text: "由正式首单确认权限与结果。" },
  ]);
  candidate.archive = { sha256: "example-archive" };
  candidate.sample = { sha256: "example-sample" };
  const report = {
    ...baseReport([
      {
        id: "combined", verdict: "passed", evidence: "复核了已签现场义务。",
        obligations: [
          { id: "baseline", type: "pre_change_baseline", owner: "研发岗", credentials: ["ev-base-1"] },
          {
            id: "trace", type: "version_roundtrip", owner: "授权运维岗",
            credentials: ["ev-round-1", "ev-round-2", "ev-round-3"],
            chain: ["v1", "v2", "v1"], sequences: [1, 2, 3],
          },
          {
            id: "files", type: "readback", owner: "授权运维岗",
            credentials: ["ev-read-1", "ev-read-2"],
            source_ids: ["orig-1", "orig-2"], dimensions: ["名称", "摘要", "列数"],
          },
        ],
      },
      {
        id: "handover", verdict: "not_reviewed", evidence: "复核了首单依赖。",
        defer: { reason: "需要正式首单", first_order_check: "核对提交与结果" },
        obligations: ["核对提交", "核对结果"].map((check, i) => ({
          id: `first-order-${i}`, type: "first_order", owner: "试点人",
          reason: "需要正式首单", first_order_check: check,
        })),
      },
    ]),
    build_id: candidate.build_id,
    archive_sha256: candidate.archive.sha256,
    sample_sha256: candidate.sample.sha256,
  };
  return { candidate, report };
}
