// 每种材料操作交给处理器的回执格式。编写规则里的说明由这里核对，测试夹具由这里校验：
// 夹具写了平台不会返回的字段，本地测试就会报错，不会等到平台试运行才发现。
//
// 写法："text"、"number"、"boolean"、"any"，末尾加 ? 表示可为 null；[x] 是 x 的数组；
// [a, b] 是定长数组；对象列出平台会返回的全部字段，$open 表示还会带有别的字段。
const FILE = {
  file_id: "text", project_id: "text", material_id: "text", revision: "any", name: "text",
  media_type: "text", purpose: "text", size: "number", sha256: "text", $open: true,
};
const PAIR = ["number", "number"];
const COMMON = { command_id: "text", sources: [{ name: "text", sha256: "text" }] };
const PRODUCT = { ...COMMON, sha256: "text", verified: "boolean", output: FILE };
const IMAGE = {
  format: "text", frames: "number", frame: "number", raw_size: PAIR, orientation: "number", size: PAIR,
};
const CROP = { output_size: PAIR, to_oriented_pixels: ["any"] };

export const MATERIAL_RECEIPTS = {
  image_info: { ...COMMON, ...IMAGE },
  image_transform: { ...PRODUCT, ...IMAGE, ...CROP },
  pdf_read: {
    ...COMMON,
    pages: [{ page: "number", text: "text", partial: "boolean", scan: "any", additional_words: ["any"] }],
    page_count: "number", next_page: "number?",
  },
  pdf_render: { ...PRODUCT, page: "number", page_count: "number", raster_size: PAIR, ...CROP },
  pdf_merge: { ...PRODUCT, page_count: "number" },
  word_read: { ...COMMON, blocks: ["any"], next_offset: "number?" },
  word_write: { ...PRODUCT, replacements: "any", block_count: "number" },
  sheet_read: {
    ...COMMON, sheets: ["text"], sheet: "text",
    rows: [[{ address: "text", data: "any", number_format: "text", style: "any", cached: "any" }]],
    merges: ["text"], next_row: "number?",
  },
  sheet_write: {
    ...PRODUCT, sheets: ["text"], written: "number",
    changes: [{ sheet: "text", address: "text", before: "any", after: "any" }],
    partial: "boolean", recalculated: "boolean",
  },
  recognize: {
    command_id: "text",
    materials: [{
      name: "text", sha256: "text", material_id: "text", revision: "any", page: "number",
      image: IMAGE, engine: "text?", error: "text", attempts: ["any"],
      regions: [{
        key: "text", rect: ["any"], text: "text", confidence: "number?", confidence_source: "text",
        engine: "text", request_id: "text", disagreement: "boolean", candidates: ["any"], $open: true,
      }],
    }],
    usage: "any", profile: "text", policy_revision: "text", batch_id: "text", $open: true,
  },
};

const SCALAR = {
  text: (value) => typeof value === "string",
  number: (value) => typeof value === "number" && Number.isFinite(value),
  boolean: (value) => typeof value === "boolean",
};

function compare(shape, value, at) {
  if (typeof shape === "string") {
    const nullable = shape.endsWith("?");
    const type = nullable ? shape.slice(0, -1) : shape;
    if (type === "any" || (nullable && value === null) || SCALAR[type](value)) return [];
    return [`${at} 应为 ${type}${nullable ? " 或 null" : ""}`];
  }
  if (Array.isArray(shape)) {
    if (!Array.isArray(value)) return [`${at} 应为数组`];
    if (shape.length > 1 && value.length !== shape.length) return [`${at} 应有 ${shape.length} 项`];
    return value.flatMap((item, i) => compare(shape[shape.length > 1 ? i : 0], item, `${at}[${i}]`));
  }
  if (!value || typeof value !== "object" || Array.isArray(value)) return [`${at} 应为对象`];
  return Object.entries(value).flatMap(([key, item]) =>
    Object.hasOwn(shape, key) && key !== "$open"
      ? compare(shape[key], item, `${at}.${key}`)
      : shape.$open ? [] : [`${at} 没有 ${key} 字段`]);
}

// 夹具可以只写处理器用到的字段；写出的字段必须是平台真会返回的，类型也要一致。
export function receiptProblems(effect, receipt) {
  const shape = effect?.kind === "material" ? MATERIAL_RECEIPTS[effect.operation] : undefined;
  if (!shape) return [];
  const problems = compare(shape, receipt, "receipt");
  if (!problems.length) return [];
  const fields = Object.keys(shape).filter((key) => key !== "$open").join("、");
  return [...problems, `${effect.operation} 的真实回执字段：${fields}`];
}
