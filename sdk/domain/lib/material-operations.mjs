// 一次材料操作要传几个文件、哪些参数。表是平台登记的 platform_operations
// （schemas/service-acceptance-rules.json），Host 按同一张表拒绝调用，本地测试先指出来。
import { existsSync, readFileSync } from "node:fs";

// 发布的 SDK 里 schemas/ 与 lib/ 同级，平台源码里在仓库根目录。
const FILE = "schemas/service-acceptance-rules.json";
const place = ["../", "../../", "../../../"].map((up) => new URL(up + FILE, import.meta.url)).find((url) => existsSync(url));
if (!place) throw new Error(`SDK 目录不完整：缺少 ${FILE}`);
export const PLATFORM_OPERATIONS = JSON.parse(readFileSync(place, "utf8")).platform_operations;

const given = (effect, name) => name.split(".").reduce((value, key) => value?.[key], effect) != null;

// 平台会拒绝这次调用的原因，空表示可以调用。
export function callProblems(effect) {
  const { operation, materials } = effect;
  const row = Object.hasOwn(PLATFORM_OPERATIONS, operation) ? PLATFORM_OPERATIONS[operation] : null;
  if (!row) return [`平台没有材料操作 ${operation}`];
  const problems = [];
  const { min, max } = row.files_per_call;
  const files = Array.isArray(materials) ? materials.length : 0;
  if (files < min || (max !== null && files > max))
    problems.push(`${operation} 单次接受 ${max === null ? `不少于 ${min}` : min === max ? min : `${min} 到 ${max}`} 个文件，收到 ${files} 个`);
  if (operation !== "recognize" && effect.regions != null) problems.push(operation + " 不接受 regions，识别区域只放在 recognize 顶层");
  if (Array.isArray(materials)) materials.forEach((item, index) => {
    if (!item || typeof item !== "object") return;
    const path = "materials[" + index + "]";
    if ("regions" in item) problems.push(path + ".regions 层级错误，识别区域只放在 recognize 顶层");
    if ("ref" in item) problems.push(path + ".ref 仅用于授权的工作流步骤");
    if ("material_id" in item && !item.sha256) problems.push("缺少 " + path + ".sha256");
    if ("sha256" in item && !item.material_id) problems.push("缺少 " + path + ".material_id");
  });
  const missing = row.requires.filter((item) => !item.any.some((name) => given(effect, name)));
  if (missing.length)
    problems.push(`${operation} 缺少参数 ${missing.map((item) => `${item.any.join(" 或 ")}（${item.is}）`).join("、")}`);
  return problems;
}
