// devdesk-domain migrate --to v3：把单文件 worker 的 v2 包拆成 v3。
//
// 1. 内联的 services[] 写成 services/<服务短名>/service.json，domain.json 不再内联服务。
// 2. 读 runtime.entry 的顶层声明和 `export const handlers = {…}`，按处理器求出每个服务用到的
//    声明闭包：只被一个服务用到的声明搬进该服务的 src/handler.mjs，被多个服务用到的提取到
//    shared/common/，没有服务契约的处理器（扩展钩子）连同它们的闭包留在 runtime.entry。
// 3. 静态分析不了的（顶层有声明以外的语句、handlers 不是一个对象字面量、解构声明等），把原
//    worker 原样放进 shared/legacy/（标记待拆），每个服务从它取自己的处理器。
// 4. 写迁移报告 .devdesk/migration-v3.json。迁移后用 devdesk-domain test 核对握手。
// 声明的源码逐字搬运，不改写。
import { existsSync, mkdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import path from "node:path";
import { Failure, readJson } from "./sdk.mjs";
import { tokenize } from "./bundle.mjs";
import { isV3 } from "./layout.mjs";

const DECLARATION = new Set(["function", "async", "const", "let", "var", "class"]);
const lineStart = (text, offset) => text.lastIndexOf("\n", offset - 1) + 1;

// 顶层语句：起点、关键字、名称。前面紧挨着的注释行归到下一条语句。
function topLevel(text, file) {
  const tokens = tokenize(text, file);
  const statements = [];
  const opaque = [];
  let previous = null;
  tokens.forEach((token, index) => {
    const start =
      token.depth === 0 &&
      (!previous || (previous.type === "punct" && [";", "}"].includes(previous.value) && previous.depth === 0) ||
        (token.newline && previous.depth === 0 && !(previous.type === "punct" && "=,(:?[{+-*/&|!<>.".includes(previous.value))));
    previous = token;
    if (!start || token.type !== "ident") {
      if (start && token.value !== ";") opaque.push(token);
      return;
    }
    let at = index;
    let exported = false;
    if (token.value === "export") {
      exported = true;
      at += 1;
    }
    const keyword = tokens[at]?.value;
    if (token.value === "import") {
      opaque.push(token);
      return;
    }
    if (!DECLARATION.has(keyword)) {
      opaque.push(token);
      return;
    }
    let nameAt = at + 1;
    if (keyword === "async") {
      if (tokens[nameAt]?.value !== "function") return opaque.push(token);
      nameAt += 1;
    }
    if (tokens[nameAt]?.value === "*") nameAt += 1;
    const name = tokens[nameAt];
    if (name?.type !== "ident") return opaque.push(token);
    // 一条 const 声明多个名称时无法逐个搬运。
    if (["const", "let", "var"].includes(keyword)) {
      for (let k = nameAt + 1; k < tokens.length; k += 1) {
        const t = tokens[k];
        if (t.depth === 0 && t.value === ";") break;
        if (t.depth === 0 && t.value === ",") return opaque.push(token);
        if (t.depth === 0 && t.newline && k > nameAt + 2 && t.type === "ident" && (DECLARATION.has(t.value) || t.value === "export")) break;
      }
    }
    statements.push({ start: token.start, keyword, name: name.value, exported, tokenIndex: index });
  });
  // 语句的文本范围：从本行（含上面紧挨的注释行）到下一条语句之前。
  const starts = statements.map((statement) => {
    let begin = lineStart(text, statement.start);
    for (;;) {
      const above = lineStart(text, begin - 1);
      if (begin === 0 || !/^\s*\/\//.test(text.slice(above, begin - 1))) break;
      begin = above;
    }
    return begin;
  });
  statements.forEach((statement, index) => {
    statement.begin = index === 0 ? starts[0] : starts[index];
    statement.end = index + 1 < statements.length ? starts[index + 1] : text.length;
    statement.text = text.slice(statement.begin, statement.end);
    statement.refs = new Set(
      tokens
        .filter((t) => t.type === "ident" && !t.member && t.start >= statement.begin && t.start < statement.end)
        .map((t) => t.value),
    );
  });
  return { tokens, statements, opaque, header: text.slice(0, starts[0] ?? text.length) };
}

// export const handlers = { "名": 表达式, [常量]: 表达式, … } → [{ name, text, refs }]
function handlerEntries(text, parsed, constants) {
  const statement = parsed.statements.find((s) => s.name === "handlers" && s.keyword === "const");
  if (!statement) return null;
  const { tokens } = parsed;
  let index = tokens.findIndex((t) => t.start >= statement.start && t.value === "{" && t.depth === 0);
  if (index === -1) return null;
  const depth = 1;
  const entries = [];
  index += 1;
  while (index < tokens.length && !(tokens[index].value === "}" && tokens[index].depth === 0)) {
    let key;
    const t = tokens[index];
    if (t.type === "string") {
      key = JSON.parse(t.value.replace(/^'|'$/g, '"'));
      index += 1;
    } else if (t.value === "[") {
      const inner = tokens[index + 1];
      if (inner.type === "string") key = JSON.parse(inner.value.replace(/^'|'$/g, '"'));
      else if (inner.type === "ident" && constants.has(inner.value)) key = constants.get(inner.value);
      else return null;
      if (tokens[index + 2]?.value !== "]") return null;
      index += 3;
    } else if (t.type === "ident") {
      key = t.value;
      index += 1;
    } else return null;
    if (tokens[index]?.value !== ":") return null;
    index += 1;
    const from = tokens[index].start;
    while (!((tokens[index].value === "," || tokens[index].value === "}") && tokens[index].depth === depth)) index += 1;
    const valueText = text.slice(from, tokens[index - 1].end);
    const refs = new Set(tokens.filter((x) => x.type === "ident" && !x.member && x.start >= from && x.start < tokens[index].start).map((x) => x.value));
    entries.push({ name: key, text: valueText, refs });
    if (tokens[index].value === ",") index += 1;
  }
  return entries;
}

const write = (directory, name, content) => {
  const file = path.join(directory, name);
  mkdirSync(path.dirname(file), { recursive: true });
  writeFileSync(file, content);
};
const json = (value) => `${JSON.stringify(value, null, 2)}\n`;

export function migrateToV3(directory) {
  const declarationFile = path.join(directory, "domain.json");
  const declared = readJson(declarationFile);
  if (isV3(directory)) throw new Failure(`${directory} 已经是 v3 结构`);
  const runtime = declared.runtime;
  if (!runtime?.entry?.endsWith(".mjs")) throw new Failure("migrate 只处理 runtime.entry 为 .mjs 单文件 worker 的包");
  const services = declared.services ?? [];
  if (!services.length) throw new Failure("domain.json 没有内联的 services[]，无需迁移");
  const workerFile = path.join(directory, runtime.entry);
  const text = readFileSync(workerFile, "utf8");
  const pkg = declared.id;
  const shortOf = (id) => {
    if (!id.startsWith(`${pkg}.`)) throw new Failure(`服务 ${id} 不在包命名空间 ${pkg}. 下`);
    return id.slice(pkg.length + 1);
  };
  const owned = new Map(); // 处理器 → 服务短名
  for (const service of services) {
    if (!service.handler) continue;
    if (runtime.handlers?.[service.handler]?.entry)
      throw new Failure(`处理器 ${service.handler} 已有独立入口，请先手工合并`);
    owned.set(service.handler, shortOf(service.id));
  }
  const report = { from: 2, to: 3, package: pkg, services: {}, shared: {}, hooks: [], legacy: null, todo: [] };

  // 静态拆分；任何一步看不懂就退回 legacy。
  let plan = null;
  try {
    const parsed = topLevel(text, runtime.entry);
    const constants = new Map(
      parsed.statements
        .filter((s) => s.keyword === "const")
        .map((s) => [s.name, /^\s*(?:export\s+)?const\s+\w+\s*=\s*("[^"\\]*"|'[^'\\]*')\s*;?\s*$/.exec(s.text.replace(/^(\s*\/\/.*\n)*/, ""))?.[1]])
        .filter(([, literal]) => literal)
        .map(([name, literal]) => [name, JSON.parse(literal.replace(/^'|'$/g, '"'))]),
    );
    const entries = parsed.opaque.length ? null : handlerEntries(text, parsed, constants);
    if (entries && entries.length === Object.keys(runtime.handlers ?? {}).length &&
        entries.every((entry) => runtime.handlers[entry.name])) plan = { parsed, entries };
    else report.todo.push(parsed.opaque.length
      ? `顶层有声明以外的语句（第一处：第 ${text.slice(0, parsed.opaque[0].start).split("\n").length} 行），整体放进 shared/legacy`
      : "handlers 不是可静态读取的对象字面量，整体放进 shared/legacy");
  } catch (error) {
    report.todo.push(`静态分析失败：${error.message}；整体放进 shared/legacy`);
  }

  const written = [];
  const put = (name, content) => {
    write(directory, name, content);
    written.push(name);
  };
  // 服务契约和目录骨架。
  for (const service of services) {
    const short = shortOf(service.id);
    report.services[service.id] = { directory: `services/${short}` };
    put(`services/${short}/CHANGELOG.md`, `# ${service.id}\n\n## v${service.version}\n\n- 由 devdesk-domain migrate --to v3 从 ${runtime.entry} 迁出。契约不变；代码摘要按打包口径重新计算（一次性基线切换）。\n`);
  }
  const usesBy = new Map();

  if (plan) {
    const { parsed, entries } = plan;
    const byName = new Map(parsed.statements.map((s) => [s.name, s]));
    const closure = (refs) => {
      const seen = new Set();
      const stack = [...refs].filter((name) => byName.has(name));
      while (stack.length) {
        const name = stack.pop();
        if (seen.has(name) || name === "handlers") continue;
        seen.add(name);
        for (const ref of byName.get(name).refs) if (byName.has(ref) && ref !== name && !seen.has(ref)) stack.push(ref);
      }
      return seen;
    };
    const ownersOf = new Map(); // 声明 → 使用它的服务（钩子记为 "#hooks"）
    const groups = new Map();
    for (const entry of entries) {
      const group = owned.get(entry.name) ?? "#hooks";
      groups.set(group, [...(groups.get(group) ?? []), entry]);
      for (const name of closure(entry.refs)) ownersOf.set(name, new Set([...(ownersOf.get(name) ?? []), group]));
    }
    const ordered = (names) => parsed.statements.filter((s) => names.has(s.name));
    const strip = (statement) => statement.text.replace(/^((?:\s*\/\/.*\n)*\s*)export\s+/, "$1");
    // 共享：被两个及以上服务用到的声明（钩子的副本另算）。
    const sharedNames = new Set(
      [...ownersOf].filter(([, owners]) => [...owners].filter((o) => o !== "#hooks").length > 1).map(([name]) => name),
    );
    if (sharedNames.size) {
      const used = new Set();
      for (const [group] of groups) {
        if (group === "#hooks") continue;
        const own = new Set([...ownersOf].filter(([, o]) => o.has(group)).map(([n]) => n));
        for (const name of own) if (sharedNames.has(name)) used.add(name);
      }
      const exported = [...sharedNames].filter((name) =>
        [...ownersOf].some(([other, owners]) => !sharedNames.has(other) && byName.get(other).refs.has(name) && [...owners].some((o) => o !== "#hooks")) ||
        entries.some((entry) => owned.has(entry.name) && entry.refs.has(name)),
      ).sort();
      const body = ordered(sharedNames).map((s) => (exported.includes(s.name) ? `export ${strip(s).replace(/^((?:\s*\/\/.*\n)*\s*)/, "$1")}` : strip(s)));
      const fixed = body.map((chunk) => chunk.replace(/^((?:\s*\/\/.*\n)*)(\s*)export\s+(\s*)/, "$1$2export "));
      put("shared/common/lib.json", json({ name: "common", version: "1.0.0", exports: exported }));
      put("shared/common/src/index.mjs", `// 由 devdesk-domain migrate 从 ${runtime.entry} 提取：被多个服务共用的声明。\n${fixed.join("")}`);
      report.shared.common = { version: "1.0.0", declarations: ordered(sharedNames).map((s) => s.name), exports: exported };
    }
    for (const [group, list] of groups) {
      if (group === "#hooks") continue;
      const own = new Set([...ownersOf].filter(([name, owners]) => owners.has(group) && !sharedNames.has(name)).map(([n]) => n));
      const needShared = [...sharedNames].filter((name) =>
        [...own].some((o) => byName.get(o).refs.has(name)) || list.some((entry) => entry.refs.has(name)),
      ).sort();
      if (needShared.length) usesBy.set(group, { common: "^1.0.0" });
      const lines = [`// 由 devdesk-domain migrate 从 ${runtime.entry} 迁出。`];
      if (needShared.length) lines.push(`import { ${needShared.join(", ")} } from "#shared/common";`);
      lines.push("", ...ordered(own).map(strip), "");
      lines.push(`export const handlers = {\n${list.map((entry) => `  ${JSON.stringify(entry.name)}: ${entry.text},`).join("\n")}\n};\n`);
      put(`services/${group}/src/handler.mjs`, lines.join("\n").replace(/\n{3,}/g, "\n\n"));
      report.services[services.find((s) => shortOf(s.id) === group).id].declarations = ordered(own).map((s) => s.name);
    }
    const hooks = groups.get("#hooks") ?? [];
    report.hooks = hooks.map((entry) => entry.name);
    if (hooks.length) {
      const keep = new Set([...ownersOf].filter(([, owners]) => owners.has("#hooks")).map(([n]) => n));
      const body = [
        parsed.header,
        ...parsed.statements.filter((s) => keep.has(s.name) || (s.name !== "handlers" && byName.get(s.name) && hooks.some((h) => h.refs.has(s.name)))).map((s) => s.text),
        `export const handlers = {\n${hooks.map((entry) => `  ${JSON.stringify(entry.name)}: ${entry.text},`).join("\n")}\n};\n`,
      ];
      writeFileSync(workerFile, body.join(""));
      written.push(runtime.entry);
    } else {
      rmSync(workerFile);
      report.removed = runtime.entry;
    }
  } else {
    // 退回：原 worker 整体成为共享库 legacy，每个服务取自己的处理器。
    put("shared/legacy/lib.json", json({ name: "legacy", version: "1.0.0", exports: ["handlers"] }));
    put("shared/legacy/src/index.mjs", `// TODO(migrate v3)：原样搬来的单文件 worker（${runtime.entry}），尚待按服务拆分。\n// 每个服务目录只从这里取自己的处理器；拆分后删除本库。\n${text}`);
    report.legacy = "shared/legacy";
    for (const [handler, short] of owned) {
      usesBy.set(short, { legacy: "^1.0.0" });
      put(`services/${short}/src/handler.mjs`, `// TODO(migrate v3)：实现仍在 shared/legacy，待搬进本目录。\nimport { handlers as legacy } from "#shared/legacy";\n\nexport const handlers = { ${JSON.stringify(handler)}: legacy[${JSON.stringify(handler)}] };\n`);
    }
    const hooks = Object.keys(runtime.handlers ?? {}).filter((name) => !owned.has(name));
    report.hooks = hooks;
    if (hooks.length) report.todo.push(`扩展钩子 ${hooks.join("、")} 仍在 ${runtime.entry}（单文件，不能 import）`);
    else {
      rmSync(workerFile);
      report.removed = runtime.entry;
    }
  }
  for (const service of services) {
    const short = shortOf(service.id);
    const uses = usesBy.get(short);
    put(`services/${short}/service.json`, json(uses ? { ...service, uses: { shared: uses } } : service));
  }
  for (const [handler, short] of owned) runtime.handlers[handler] = { ...runtime.handlers[handler], entry: `services/${short}/handler.mjs` };
  delete declared.services;
  writeFileSync(declarationFile, json(declared));
  if (!existsSync(path.join(directory, "package.json")))
    put("package.json", json({ private: true, imports: { "#shared/*": "./shared/*/src/index.mjs" } }));
  report.written = written.sort();
  put(".devdesk/migration-v3.json", json(report));
  return report;
}
