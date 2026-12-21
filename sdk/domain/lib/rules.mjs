// 编写规则的唯一来源是 SDK 的 rules/authoring.md。仓库的 AGENTS.md 和编写技能各带一份
// 由它生成的区块，区块头记规则摘要；check 和测试核对区块与 SDK 一致，规则不会各自漂移。
import { createHash } from "node:crypto";
import { readFileSync } from "node:fs";
import { Failure } from "./sdk.mjs";

const SOURCE = new URL("../rules/authoring.md", import.meta.url);
const BEGIN = /<!-- devdesk-rules sha256=([0-9a-f]{12}) -->\n/;
const END = "<!-- /devdesk-rules -->";

export function readRules() {
  const text = readFileSync(SOURCE, "utf8");
  return { text, digest: createHash("sha256").update(text).digest("hex").slice(0, 12) };
}

// 生成的区块：头尾两行注释夹着规则全文。
export function rulesBlock() {
  const { text, digest } = readRules();
  return `<!-- devdesk-rules sha256=${digest} -->\n${text.endsWith("\n") ? text : `${text}\n`}${END}\n`;
}

// 文本里的规则区块及其摘要；没有区块时返回 null。
export function findBlock(text) {
  const begin = BEGIN.exec(text);
  if (!begin) return null;
  const end = text.indexOf(END, begin.index);
  if (end === -1) throw new Failure("规则区块缺少结束标记");
  return { start: begin.index, end: end + END.length + (text[end + END.length] === "\n" ? 1 : 0), digest: begin[1] };
}

// 用当前规则替换文本里的区块（没有区块时追加在末尾）。
export function syncBlock(text) {
  const block = findBlock(text);
  if (!block) return `${text}${text.endsWith("\n") || !text ? "" : "\n"}${rulesBlock()}`;
  return text.slice(0, block.start) + rulesBlock() + text.slice(block.end);
}

export const blockIsCurrent = (text) => {
  const block = findBlock(text);
  return Boolean(block) && text.slice(block.start, block.end) === rulesBlock();
};
