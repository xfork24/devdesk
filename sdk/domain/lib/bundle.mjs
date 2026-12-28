// 把一个服务的处理器源码（services/<服务>/src/handler.mjs）连同它的私有模块和声明过的
// 共享库（shared/<库>/src/index.mjs）链接成一个文件。Host 的 worker 只挂载一个文件，
// 所以构建时链接，运行时协议不变。
//
// 不用第三方打包器：SDK 只依赖 Node 和 Python，而且这里要逐字保留每个模块的源码。
// 处理器可能对函数源码求摘要（例如 Function.prototype.toString），重排或压缩代码会改变
// 业务结果。链接器只做三件事：去掉 import 语句、去掉 export 关键字、把依赖模块包进一个
// 立即执行的函数。支持的写法见 MODULE_RULES；超出范围的写法构建失败并指出文件和行号。
import { createHash } from "node:crypto";
import { existsSync, readFileSync, realpathSync } from "node:fs";
import path from "node:path";
import { Failure } from "./sdk.mjs";

export const BUNDLE_FORMAT = 1;
const RESERVED = "__devdesk$";
export const MODULE_RULES = [
  "import 只能写成 import { a, b as c } from \"…\" 或 import * as ns from \"…\"；不支持默认导入和副作用导入",
  "说明符只能是相对路径（./、../）或 #shared/<库>；不能 import 包外文件、node: 内置模块或 npm 包",
  "export 只能写在 function、async function、class、const 声明前，或写成 export { a, b as c }；每条 export const 只声明一个名称",
  "不支持 export default、export let/var、export * 和动态 import()、import.meta",
  "模块之间不能循环导入；标识符不能以 __devdesk$ 开头",
];

const posix = (file) => file.split(path.sep).join("/");
export const moduleDigest = (text) => createHash("sha256").update(text).digest("hex").slice(0, 16);
// The closing parenthesis of a control head introduces a statement. A
// parenthesized expression or a call (including obj.if()) does not.
const CONTROL_HEADS = new Set(["if", "while", "for", "with"]);
const KEYWORDS_BEFORE_REGEX = new Set([
  "return", "typeof", "instanceof", "in", "of", "new", "delete", "void", "throw",
  "case", "do", "else", "yield", "await",
]);
const identStart = (c) => /[A-Za-z_$\u0080-\uffff]/.test(c);
const identPart = (c) => /[\w$\u0080-\uffff]/.test(c);

function lineOf(text, offset) {
  let line = 1;
  for (let i = 0; i < offset && i < text.length; i += 1) if (text[i] === "\n") line += 1;
  return line;
}

// 把源码切成记号（跳过空白和注释）。每个记号记下类型、文本位置、所在括号深度，以及
// 它前面是否有换行。字符串、模板片段和正则各是一个记号；模板里 ${…} 的表达式照常切分。
export function tokenize(text, file) {
  const tokens = [];
  const fail = (offset, message) => {
    throw new Failure(`${file}:${lineOf(text, offset)}: ${message}`);
  };
  let depth = 0;
  // 模板字符串里的 ${ 表达式：记录进入时的括号深度，回到这个深度的 } 时继续模板。
  const templates = [];
  const controlHeads = new Set();
  let i = 0;
  let newline = true;
  const n = text.length;
  const last = () => tokens.at(-1);
  const push = (type, start, end, extra = {}) => {
    tokens.push({ type, value: text.slice(start, end), start, end, depth, newline, ...extra });
    newline = false;
  };
  const regexAllowed = () => {
    const token = last();
    return !token || token.endsControlHead ||
      (token.type === "template" && token.value.endsWith("${")) ||
      (token.type === "punct" && !")]}".includes(token.value)) ||
      (token.type === "ident" && !token.member && KEYWORDS_BEFORE_REGEX.has(token.value));
  };
  const skipTemplate = (start) => {
    // i 指向模板内容的开头（反引号之后或 } 之后）
    while (i < n) {
      const c = text[i];
      if (c === "\\") { i += 2; continue; }
      if (c === "`") { i += 1; push("template", start, i); return; }
      if (c === "$" && text[i + 1] === "{") {
        push("template", start, i + 2);
        templates.push(depth);
        depth += 1;
        i += 2;
        return;
      }
      i += 1;
    }
    fail(n, "模板字符串没有结束");
  };
  while (i < n) {
    const c = text[i];
    if (c === "\n") { newline = true; i += 1; continue; }
    if (/\s/.test(c)) { i += 1; continue; }
    if (c === "/" && text[i + 1] === "/") {
      const end = text.indexOf("\n", i);
      i = end === -1 ? n : end;
      continue;
    }
    if (c === "/" && text[i + 1] === "*") {
      const end = text.indexOf("*/", i + 2);
      if (end === -1) fail(i, "块注释没有结束");
      if (text.slice(i, end).includes("\n")) newline = true;
      i = end + 2;
      continue;
    }
    const start = i;
    if (c === "'" || c === '"') {
      let j = i + 1;
      while (j < n && text[j] !== c) {
        if (text[j] === "\\") j += 1;
        else if (text[j] === "\n") fail(i, "字符串没有结束");
        j += 1;
      }
      i = j + 1;
      push("string", start, i);
      continue;
    }
    if (c === "`") {
      i += 1;
      skipTemplate(start);
      continue;
    }
    if (c === "/" && regexAllowed()) {
      let j = i + 1;
      let inClass = false;
      while (j < n) {
        const d = text[j];
        if (d === "\\") { j += 2; continue; }
        if (d === "\n") fail(i, "正则表达式没有结束");
        if (inClass) { if (d === "]") inClass = false; }
        else if (d === "[") inClass = true;
        else if (d === "/") break;
        j += 1;
      }
      if (j >= n) fail(i, "正则表达式没有结束");
      j += 1;
      while (j < n && identPart(text[j])) j += 1;
      i = j;
      push("regex", start, i);
      continue;
    }
    if (identStart(c)) {
      let j = i + 1;
      while (j < n && identPart(text[j])) j += 1;
      const prev = last();
      const member = prev?.type === "punct" && (prev.value === "." || prev.value === "?.");
      i = j;
      push("ident", start, i, { member });
      continue;
    }
    if (/[0-9]/.test(c) || (c === "." && /[0-9]/.test(text[i + 1] ?? ""))) {
      let j = i + 1;
      while (j < n && /[\w.]/.test(text[j])) j += 1;
      i = j;
      push("number", start, i);
      continue;
    }
    if (c === "}" && templates.length && templates.at(-1) === depth - 1) {
      templates.pop();
      depth -= 1;
      i += 1;
      skipTemplate(start);
      continue;
    }
    if (c === "(") {
      const keyword = last();
      if (keyword?.type === "ident" && !keyword.member && (
        CONTROL_HEADS.has(keyword.value) ||
        (keyword.value === "await" && tokens.at(-2)?.value === "for" && !tokens.at(-2).member)
      )) controlHeads.add(depth);
    }
    if (")]}".includes(c)) depth -= 1;
    if (depth < 0) fail(i, "括号不配对");
    const punct = c === "?" && text[i + 1] === "." ? "?." : c;
    i += punct.length;
    const endsControlHead = c === ")" && controlHeads.delete(depth);
    push("punct", start, i, endsControlHead ? { endsControlHead } : {});
    if ("([{".includes(c)) depth += 1;
  }
  if (depth !== 0 || templates.length) fail(n, "括号不配对");
  return tokens;
}

// 找出处于模块顶层的 import/export 关键字，以及任何位置的动态 import 和 import.meta。
export function scanModule(text, file) {
  const found = [];
  const tokens = tokenize(text, file);
  tokens.forEach((token, index) => {
    if (token.type !== "ident" || token.member) return;
    if (token.value.startsWith(RESERVED))
      throw new Failure(`${file}:${lineOf(text, token.start)}: 标识符不能以 ${RESERVED} 开头`);
    if (token.value === "import") {
      const next = tokens[index + 1];
      const where = `${file}:${lineOf(text, token.start)}`;
      if (next?.value === "(") throw new Failure(`${where}: 不支持动态 import()`);
      if (next?.value === ".") throw new Failure(`${where}: 不支持 import.meta`);
      if (token.depth !== 0) throw new Failure(`${where}: import 只能写在模块顶层`);
      found.push({ kind: "import", start: token.start });
    } else if (token.value === "export" && token.depth === 0) {
      found.push({ kind: "export", start: token.start });
    }
  });
  return found;
}

// 从 offset 起读一个记号（跳过空白和注释）。
function reader(text, file) {
  let at = 0;
  const fail = (message) => {
    throw new Failure(`${file}:${lineOf(text, at)}: ${message}`);
  };
  const skip = () => {
    for (;;) {
      while (at < text.length && /\s/.test(text[at])) at += 1;
      if (text.startsWith("//", at)) {
        const end = text.indexOf("\n", at);
        at = end === -1 ? text.length : end;
      } else if (text.startsWith("/*", at)) {
        at = text.indexOf("*/", at) + 2;
      } else return;
    }
  };
  const api = {
    get at() { return at; },
    set at(value) { at = value; },
    fail,
    peek() {
      skip();
      return text[at];
    },
    word() {
      skip();
      const start = at;
      if (!identStart(text[at] ?? "")) fail(`这里需要标识符：${text.slice(at, at + 20)}`);
      while (at < text.length && identPart(text[at])) at += 1;
      return text.slice(start, at);
    },
    eat(token) {
      skip();
      if (!text.startsWith(token, at)) fail(`这里需要 ${token}`);
      at += token.length;
    },
    maybe(token) {
      skip();
      if (text.startsWith(token, at)) {
        at += token.length;
        return true;
      }
      return false;
    },
    string() {
      skip();
      const quote = text[at];
      if (quote !== '"' && quote !== "'") fail("这里需要字符串形式的模块说明符");
      const end = text.indexOf(quote, at + 1);
      const value = text.slice(at + 1, end);
      at = end + 1;
      return value;
    },
    // 语句结尾：分号可选（自动分号插入）。
    end() {
      const before = at;
      skip();
      if (text[at] === ";") at += 1;
      else at = before;
    },
  };
  return api;
}

// { a, b as c } → [[导出名, 本地名]]
function namedList(read) {
  read.eat("{");
  const names = [];
  while (!read.maybe("}")) {
    const imported = read.word();
    const local = read.maybe("as") ? read.word() : imported;
    names.push([imported, local]);
    if (!read.maybe(",")) {
      read.eat("}");
      break;
    }
  }
  return names;
}

// 解析一个模块：import 语句、export 声明及其改写。
export function parseModule(text, file) {
  const edits = [];
  const imports = [];
  const exports = new Map(); // 导出名 → { local } | { from, name }
  const reexports = [];
  for (const { kind, start } of scanModule(text, file)) {
    const read = reader(text, file);
    read.at = start + kind.length;
    if (kind === "import") {
      let bindings;
      if (read.peek() === "{") bindings = { named: namedList(read) };
      else if (read.maybe("*")) {
        read.eat("as");
        bindings = { namespace: read.word() };
      } else if (read.peek() === '"' || read.peek() === "'")
        read.fail("不支持副作用 import（只 import 不取名）");
      else read.fail("不支持默认导入；请改用 import { 名称 } from");
      if (read.word() !== "from") read.fail("import 需要 from");
      const specifier = read.string();
      read.end();
      imports.push({ specifier, line: lineOf(text, start), ...bindings });
      edits.push({ start, end: read.at, replace: "" });
      continue;
    }
    // export
    const head = read.at;
    if (read.peek() === "{") {
      const names = namedList(read);
      const save = read.at;
      if (read.peek() && /[A-Za-z]/.test(read.peek()) && read.word() === "from") {
        const specifier = read.string();
        read.end();
        reexports.push({ specifier, names, line: lineOf(text, start) });
        for (const [name, as] of names) exports.set(as, { reexport: specifier, name });
      } else {
        read.at = save;
        read.end();
        for (const [local, as] of names) exports.set(as, { local });
      }
      edits.push({ start, end: read.at, replace: "", exportList: true });
      continue;
    }
    if (read.peek() === "*") read.fail("不支持 export *");
    const first = read.word();
    let name;
    if (first === "default") read.fail("不支持 export default");
    else if (first === "let" || first === "var") read.fail(`不支持 export ${first}；请用 export const`);
    else if (first === "function" || first === "class") {
      read.maybe("*");
      name = read.word();
    } else if (first === "async") {
      if (read.word() !== "function") read.fail("这里需要 async function");
      read.maybe("*");
      name = read.word();
    } else if (first === "const") {
      if (read.peek() === "{" || read.peek() === "[") read.fail("export const 不支持解构");
      name = read.word();
    } else read.fail(`不支持的 export 写法：export ${first}`);
    exports.set(name, { local: name });
    let end = head;
    while (text[end] === " " || text[end] === "\t") end += 1;
    edits.push({ start, end, replace: "", keyword: true });
  }
  return { imports, exports, reexports, edits };
}

// 解析说明符到包内文件，并检查导入边界。
function resolver(root, scope, libs) {
  const real = realpathSync(root);
  return (specifier, from, line) => {
    const where = `${posix(path.relative(root, from))}:${line}`;
    let target;
    let lib;
    if (specifier.startsWith("#shared/")) {
      const name = specifier.slice("#shared/".length);
      lib = libs.get(name);
      if (!lib) throw new Failure(`${where}: 共享库 ${name} 不存在`);
      target = lib.entry;
    } else if (specifier.startsWith("./") || specifier.startsWith("../")) {
      target = path.resolve(path.dirname(from), specifier);
    } else {
      throw new Failure(`${where}: 只能 import 相对路径或 #shared/<库>，不能 import ${specifier}`);
    }
    if (!existsSync(target)) throw new Failure(`${where}: 找不到 ${specifier}`);
    target = realpathSync(target);
    const relative = posix(path.relative(real, target));
    if (relative.startsWith("../") || path.isAbsolute(relative))
      throw new Failure(`${where}: ${specifier} 在包外`);
    // 目标属于哪个区域：本服务、某个共享库，还是别处。
    const inLib = [...libs.values()].find((item) => relative.startsWith(item.directory + "/src/"));
    if (inLib) {
      if (!scope.shared.has(inLib.name))
        throw new Failure(
          `${where}: ${scope.label} 没有在 uses.shared 声明共享库 ${inLib.name}，不能 import ${specifier}`,
        );
      if (!lib && !scope.own.startsWith(inLib.directory + "/"))
        throw new Failure(
          `${where}: 共享库 ${inLib.name} 只能经 #shared/${inLib.name} 导入公开入口，不能直接 import 其内部文件`,
        );
      if (relative !== inLib.directory + "/src/index.mjs" && !scope.own.startsWith(inLib.directory + "/"))
        throw new Failure(`${where}: 只能导入共享库 ${inLib.name} 的 src/index.mjs`);
      return { file: target, relative, lib: inLib };
    }
    if (!relative.startsWith(scope.own + "/"))
      throw new Failure(`${where}: ${scope.label} 只能 import 自己目录（${scope.own}/）下的模块和声明过的共享库，不能 import ${relative}`);
    if (!relative.endsWith(".mjs")) throw new Failure(`${where}: 只能 import .mjs 模块：${relative}`);
    return { file: target, relative, lib: undefined };
  };
}

const semver = (text) => {
  const match = /^(\d+)\.(\d+)\.(\d+)$/.exec(text ?? "");
  return match && match.slice(1).map(Number);
};
const compare = (a, b) => a[0] - b[0] || a[1] - b[1] || a[2] - b[2];

// uses.shared 的版本约束：精确版本、^x.y.z、~x.y.z 或 *。
export function satisfies(version, range) {
  const v = semver(version);
  if (!v) return false;
  if (range === "*") return true;
  const op = /^[\^~]/.test(range) ? range[0] : "";
  const r = semver(op ? range.slice(1) : range);
  if (!r) return false;
  if (!op) return compare(v, r) === 0;
  if (compare(v, r) < 0) return false;
  if (op === "~") return v[0] === r[0] && v[1] === r[1];
  return r[0] > 0 ? v[0] === r[0] : r[1] > 0 ? v[0] === 0 && v[1] === r[1] : compare(v, r) === 0;
}

// 链接一个服务（或共享库自测）的入口。
// root：包目录；entry：入口文件绝对路径；own：入口所在区域（相对包根，如 services/x/src）；
// shared：允许的共享库名集合；libs：包里全部共享库（readSharedLibs 的结果）。
export function bundleEntry({ root, entry, own, label, shared, libs }) {
  // resolver 返回真实路径，包根和入口也要统一，避免目录别名进入产物或绕过循环检查。
  root = realpathSync(root);
  entry = realpathSync(entry);
  const modules = new Map(); // 绝对路径 → 模块记录
  const order = [];
  const visiting = new Set();
  const usedLibs = new Map();
  const visit = (file, scope) => {
    if (modules.has(file)) return modules.get(file);
    if (visiting.has(file))
      throw new Failure(`${posix(path.relative(root, file))}: 模块之间不能循环导入`);
    visiting.add(file);
    const relative = posix(path.relative(root, file));
    const text = readFileSync(file, "utf8");
    const parsed = parseModule(text, relative);
    const resolve = resolver(root, scope, libs);
    const record = { file, relative, text, parsed, deps: new Map() };
    for (const item of [...parsed.imports, ...parsed.reexports]) {
      const target = resolve(item.specifier, file, item.line);
      const nextScope = target.lib
        ? {
            own: `${target.lib.directory}/src`,
            label: `共享库 ${target.lib.name}`,
            shared: new Set([...Object.keys(target.lib.uses), target.lib.name]),
          }
        : scope;
      if (target.lib) usedLibs.set(target.lib.name, target.lib);
      const dep = visit(target.file, nextScope);
      // 具名导入必须是对方真的导出的名称。
      for (const [name] of item.named ?? item.names ?? []) {
        if (!dep.parsed.exports.has(name))
          throw new Failure(`${relative}:${item.line}: ${dep.relative} 没有导出 ${name}`);
      }
      record.deps.set(item.specifier, dep);
    }
    visiting.delete(file);
    modules.set(file, record);
    order.push(record);
    return record;
  };
  const main = visit(entry, { own, label, shared });
  if (main.parsed.reexports.length)
    throw new Failure(`${main.relative}: 入口不能 export … from；请先 import 再 export`);
  order.forEach((record, index) => {
    record.variable = `${RESERVED}m${index}`;
  });
  const bindings = (record) =>
    [...record.parsed.imports]
      .map((item) => {
        const dep = record.deps.get(item.specifier);
        if (item.namespace) return `const ${item.namespace} = ${dep.variable};`;
        const names = item.named.map(([name, local]) => (name === local ? name : `${name}: ${local}`));
        return `const { ${names.join(", ")} } = ${dep.variable};`;
      })
      .join(" ");
  // 入口模块就是链接结果的顶层，它的 export 原样保留，只去掉 import。
  const body = (record, entry = false) => {
    let text = record.text;
    const edits = record.parsed.edits.filter((edit) => !entry || (!edit.keyword && !edit.exportList));
    // 从后往前改，偏移量不受影响；被删的语句保留换行，行号不变。
    for (const edit of edits.sort((a, b) => b.start - a.start)) {
      const removed = text.slice(edit.start, edit.end);
      const keep = edit.keyword ? "" : removed.replace(/[^\n]/g, "");
      text = text.slice(0, edit.start) + keep + text.slice(edit.end);
    }
    return text;
  };
  const libsUsed = [...usedLibs.values()].sort((a, b) => (a.name < b.name ? -1 : 1));
  const parts = [
    `// devdesk-domain bundle ${BUNDLE_FORMAT}: ${main.relative}${libsUsed.length ? ` + ${libsUsed.map((lib) => `${lib.name}@${lib.version}`).join(", ")}` : ""}\n`,
    "// 由 SDK 构建生成，不要修改；源码在上面列出的位置。\n",
    // 每个模块的源码摘要：R10 据此指出“哪个共享库变了，影响哪些服务”。
    `// modules: ${order.map((record) => `${record.relative}@${moduleDigest(record.text)}`).join(" ")}\n`,
  ];
  for (const record of order) {
    if (record === main) continue;
    const exported = [...record.parsed.exports].map(([name, target]) =>
      target.local !== undefined
        ? `${JSON.stringify(name)}: ${target.local}`
        : `${JSON.stringify(name)}: ${record.deps.get(target.reexport).variable}.${target.name}`,
    );
    parts.push(
      `// ---- ${record.relative} ----\n`,
      `const ${record.variable} = (() => { ${bindings(record)}\n`,
      body(record),
      `${record.text.endsWith("\n") ? "" : "\n"}return Object.freeze({ __proto__: null, ${exported.join(", ")} });\n})();\n`,
    );
  }
  parts.push(`// ---- ${main.relative} ----\n`);
  const entryBindings = bindings(main);
  if (entryBindings) parts.push(entryBindings, "\n");
  parts.push(body(main, true));
  return {
    code: Buffer.from(parts.join("")),
    modules: order.map((record) => record.relative),
    shared: libsUsed.map(({ name, version }) => ({ name, version })),
  };
}
