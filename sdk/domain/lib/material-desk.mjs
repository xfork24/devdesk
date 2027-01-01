// 在测试里真正执行处理器发出的文档操作。用的是平台处理材料的同一份代码，所以合成的识别结果
// 也能得到真实的 Word、Excel 文件并逐格回读，不需要为此启动 Host。
import { spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { callProblems } from "./material-operations.mjs";

const RUNNER = fileURLToPath(new URL("./materials/run.py", import.meta.url));
// 识别取决于模型，测试里用夹具回执；PDF 依赖系统程序，由平台试装核对。
const LOCAL = ["image_info", "image_transform", "word_read", "word_write", "sheet_read", "sheet_write", "workbook"];
const MEDIA = {
  xlsx: "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
  docx: "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
  png: "image/png", jpg: "image/jpeg", jpeg: "image/jpeg",
};
const sha256 = (bytes) => createHash("sha256").update(bytes).digest("hex");

function execute(request) {
  const python = process.env.DEVDESK_PYTHON ?? "python3";
  const run = spawnSync(python, [RUNNER], { input: JSON.stringify(request), encoding: "utf8", maxBuffer: 128 * 1024 * 1024 });
  if (run.error || !run.stdout) throw new Error(`无法执行 ${request.operation}：${run.error?.message ?? run.stderr.trim()}`);
  const answer = JSON.parse(run.stdout);
  if (!answer.ok) throw Object.assign(new Error(answer.error.message), { code: answer.error.code });
  return answer.result;
}

// files：{ 文件 id: { name, bytes } }，即请求自带的文件。返回：
//   run(effect)           执行一次 material 效果，返回平台格式的回执。可以直接放进 runService 的 receipts。
//   file(id)              取文件 { file_id, name, bytes }，含 run 生成的文件。
//   read(id, document)    回读工作簿的一页，document 与 sheet_read 相同，如 { sheet, start_row }。
export function materialDesk({ files = {} } = {}) {
  const kept = new Map(Object.entries(files).map(([file_id, { name, bytes }]) => [file_id, { file_id, name, bytes: Buffer.from(bytes) }]));
  const file = (id) => {
    if (!kept.has(id)) throw new Error(`没有文件 ${id}，已有：${[...kept.keys()].join("、") || "无"}`);
    return kept.get(id);
  };
  const sources = (effect) => (effect.materials ?? []).map((id) => {
    const { name, bytes } = file(id);
    return { name, sha256: sha256(bytes), content_base64: bytes.toString("base64") };
  });
  const keep = (name, bytes) => {
    const file_id = `made-${kept.size + 1}`;
    kept.set(file_id, { file_id, name, bytes });
    const media_type = MEDIA[path.extname(name).slice(1).toLowerCase()] ?? "application/octet-stream";
    return { file_id, name, media_type, size: bytes.length, sha256: sha256(bytes) };
  };
  const run = (effect) => {
    if (effect?.kind !== "material") throw new Error(`这一步是 ${effect?.kind}，不是 material，回执请用夹具写`);
    const problems = callProblems(effect);
    if (problems.length) throw new Error(`effect 不合规：${problems.join("；")}`);
    if (!LOCAL.includes(effect.operation)) throw new Error(`${effect.operation} 不能在测试里执行，回执请用夹具写`);
    const { operation, document, workbook } = effect;
    const { output_base64: output, ...receipt } = execute({ operation, materials: sources(effect), document, workbook });
    return output === undefined ? receipt : { ...receipt, output: keep(effect.filename ?? "", Buffer.from(output, "base64")) };
  };
  const read = (id, document = {}) => run({ kind: "material", operation: "sheet_read", materials: [id], document });
  return { run, file, read };
}
