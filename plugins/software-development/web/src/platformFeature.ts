// A pasted draft is untrusted data. It can only prefill an ordinary local
// Feature for review, never approve a delegation or select a workflow.
export async function platformFeature(
  input: string,
  project: string,
  repository: string,
) {
  if (input.length > 32768) throw new Error("草案过长，请先拆分需求。");
  const doc = JSON.parse(input);
  const ref = /^[a-z0-9_.:-]{1,128}$/i;
  const field = (v: unknown) => typeof v === "string" && ref.test(v);
  if (
    doc?.kind !== "platform-feature/1" ||
    doc.destination !== project ||
    doc.repository !== repository
  )
    throw new Error("请核对草案中的目标项目编号与仓库。");
  if (
    !field(doc.intake) ||
    !field(doc.confirmation) ||
    !field(doc.domain) ||
    !field(doc.base) ||
    !Number.isSafeInteger(doc.revision) ||
    doc.revision <= 0 ||
    !Array.isArray(doc.items) ||
    !doc.items.length
  )
    throw new Error("缺少来源、确认依据或基线。");
  const ids = new Set();
  const requirements = doc.items.map(
    (item: { id: string; title: string; acceptance: string }) => {
      if (
        typeof item?.id !== "string" ||
        !/^D\d\d\.[a-z0-9_-]+$/.test(item.id) ||
        ids.has(item.id) ||
        typeof item.title !== "string" ||
        !item.title.trim() ||
        typeof item.acceptance !== "string" ||
        !item.acceptance.trim()
      )
        throw new Error("请检查定义编号、标题和验收条件。");
      ids.add(item.id);
      return item.id + " " + item.title + "\n验收　" + item.acceptance;
    },
  );
  const encoder = new TextEncoder();
  const key = JSON.stringify([
    doc.kind,
    project,
    doc.intake,
    doc.domain,
    doc.revision,
    doc.confirmation,
  ]);
  const bytes = new Uint8Array(
    await crypto.subtle.digest("SHA-256", encoder.encode(key)),
  );
  bytes[6] = (bytes[6] & 15) | 128;
  bytes[8] = (bytes[8] & 63) | 128;
  const hex = Array.from(bytes.slice(0, 16), (n) =>
    n.toString(16).padStart(2, "0"),
  ).join("");
  const id = [
    hex.slice(0, 8),
    hex.slice(8, 12),
    hex.slice(12, 16),
    hex.slice(16, 20),
    hex.slice(20),
  ].join("-");
  const initial_requirement = [
    doc.domain +
      " v" +
      doc.revision +
      " · 接入项目 " +
      doc.intake +
      " · 确认依据 " +
      doc.confirmation,
    "开发前核实原始确认、适用范围和基线 " +
      repository +
      " @ " +
      doc.base +
      "。本草案不含原始材料或授权。",
    ...requirements,
    "交付平台合入提交、兼容说明、受影响的制品和回归证据。请将结果交回原接入项目核验。",
  ].join("\n\n");
  if (encoder.encode(initial_requirement).length > 14500)
    throw new Error("摘要过长，请先精简平台定义。");
  return {
    id,
    title: "平台能力 · " + doc.domain + " v" + doc.revision,
    initial_requirement,
  };
}
