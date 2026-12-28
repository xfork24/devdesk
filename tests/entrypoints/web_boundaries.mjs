import assert from "node:assert/strict";
import { mkdir, mkdtemp, rm, writeFile } from "node:fs/promises";
import os from "node:os";
import path from "node:path";
import test from "node:test";
import { differences, engineeringVocabulary, violations } from "../../scripts/check/check-web-boundaries.mjs";

async function fixture() {
  const root = await mkdtemp(path.join(os.tmpdir(), "devdesk-web-boundaries-"));
  const write = async (relative, text) => {
    await mkdir(path.dirname(path.join(root, relative)), { recursive: true });
    await writeFile(path.join(root, relative), text);
  };
  await write("web/src/keep.ts", 'import "./local";\nimport react from "react";\nexport * from "./other";\n');
  await write("web/src/bad.ts", 'import x from "../../plugins/shop/web/entry";\n');
  await write("plugins/shop/web/entry.tsx",
    'import { App } from "../../../web/src/App";\nimport { useDomain } from "../../../web/src/domain-sdk";\n');
  await write("plugins/shop/web/page.ts", 'import "./entry";\nimport react from "react";\n');
  await write("plugins/shop/web/src/deep.ts",
    'const load = () => import("../../../../web/src/components/x");\n');
  await write("plugins/shop/web/node_modules/pkg/index.js", 'import "../../../../web/src/skip";\n');
  return root;
}

test("only imports that cross a boundary are reported", async () => {
  const root = await fixture();
  try {
    assert.deepEqual(await violations(root), {
      "core-to-domain": ["web/src/bad.ts -> plugins/shop/web/entry"],
      "L2-to-L3": [],
      "L3-to-L2": [],
      "domain-to-core": [
        "plugins/shop/web/entry.tsx -> web/src/App",
        "plugins/shop/web/entry.tsx -> web/src/domain-sdk",
        "plugins/shop/web/src/deep.ts -> web/src/components/x",
      ],
    });
  } finally {
    await rm(root, { recursive: true, force: true });
  }
});

test("L2 workers and bundled L3 pages cannot import each other directly", async () => {
  const root = await fixture();
  try {
    const dir = path.join(root, "plugins/shop");
    await mkdir(path.join(dir, "runtime"));
    await mkdir(path.join(dir, "ui"));
    await writeFile(path.join(dir, "runtime/worker.mjs"),
      'import "../web/page"; import "../ui/screen.js"; import "../web.mjs";');
    await writeFile(path.join(dir, "web.mjs"), 'export * from "./runtime/worker.mjs";');
    await writeFile(path.join(dir, "ui/screen.js"), 'import("../runtime/worker.mjs");');
    await writeFile(path.join(dir, "web/page.ts"), 'import "../runtime/worker.mjs";');
    const result = await violations(root);
    assert.deepEqual(result["L2-to-L3"], [
      "plugins/shop/runtime/worker.mjs -> plugins/shop/ui/screen.js",
      "plugins/shop/runtime/worker.mjs -> plugins/shop/web.mjs",
      "plugins/shop/runtime/worker.mjs -> plugins/shop/web/page",
    ]);
    assert.deepEqual(result["L3-to-L2"], [
      "plugins/shop/ui/screen.js -> plugins/shop/runtime/worker.mjs",
      "plugins/shop/web.mjs -> plugins/shop/runtime/worker.mjs",
      "plugins/shop/web/page.ts -> plugins/shop/runtime/worker.mjs",
    ]);
  } finally {
    await rm(root, { recursive: true, force: true });
  }
});

test("a domain without web source and a missing core directory report nothing", async () => {
  const root = await mkdtemp(path.join(os.tmpdir(), "devdesk-web-boundaries-"));
  try {
    assert.deepEqual(await violations(root), {
      "core-to-domain": [], "domain-to-core": [], "L2-to-L3": [], "L3-to-L2": [],
    });
  } finally {
    await rm(root, { recursive: true, force: true });
  }
});

test("new imports fail and removed imports must leave the record", () => {
  const recorded = { "core-to-domain": [], "domain-to-core": ["a -> b", "a -> c"] };
  assert.deepEqual(differences(recorded, { "core-to-domain": [], "domain-to-core": ["a -> b"] }),
    { "core-to-domain": { added: [], removed: [] }, "domain-to-core": { added: [], removed: ["a -> c"] } });
  assert.deepEqual(differences(recorded, { "core-to-domain": ["x -> y"], "domain-to-core": ["a -> b", "a -> d"] }),
    { "core-to-domain": { added: ["x -> y"], removed: [] },
      "domain-to-core": { added: ["a -> d"], removed: ["a -> c"] } });
  assert.deepEqual(differences(recorded, recorded),
    { "core-to-domain": { added: [], removed: [] }, "domain-to-core": { added: [], removed: [] } });
});

test("shared Web source forbids engineering vocabulary without restricting plugins", async () => {
  const root = await mkdtemp(path.join(os.tmpdir(), "devdesk-web-vocabulary-"));
  try {
    const files = {
      "web/src/core/queries.tsx": '\nrequest("query.core.git.diff");\n',
      "web/src/kit/markdown.ts": 'export const linkGithubRevisions = true;\n',
      "web/src/kit/theme.css": '.worktree-action {}\n',
      "web/src/sdk/extra.mjs": 'export const kind = "pull_request";\n',
      "web/src/sdk/urls.js": 'export const site = "https://github.com";\n',
      "plugins/sample/web/urls.ts": 'export const site = "https://github.com";\n',
    };
    for (const [name, content] of Object.entries(files)) {
      const file = path.join(root, name);
      await mkdir(path.dirname(file), { recursive: true });
      await writeFile(file, content);
    }
    assert.deepEqual(await engineeringVocabulary(root), [
      "web/src/core/queries.tsx:2",
      "web/src/kit/markdown.ts:1",
      "web/src/kit/theme.css:1",
      "web/src/sdk/extra.mjs:1",
      "web/src/sdk/urls.js:1",
    ]);
  } finally {
    await rm(root, { recursive: true, force: true });
  }
});

test("Kit minimum is compared numerically, missing exports stop before page invocation", async () => {
  const {webTargetProblem, pageExport, pageLoadProblem} = await import("../../web/src/core/web-target.ts");
  for(const kit of [undefined,"0.4","0.6"]) assert.equal(webTargetProblem({sdk:1,kit},"0.6.0"),"");
  assert.equal(webTargetProblem({sdk:1,kit:"0.9"},"0.10.0"),"");
  for(const kit of ["1.0","0.7","0.10","0.6.3","0.x"]) assert.match(webTargetProblem({sdk:1,kit},"0.6.0"),/Web Kit/);
  assert.match(webTargetProblem({sdk:2},"0.6.0"),/Web SDK 2/);
  for(const name of ["constructor","toString","Missing"]) assert.throws(()=>pageExport({},name),new RegExp(name));
  const page = () => "loaded";
  assert.equal(pageExport({page},"page"),page);
  assert.match(pageLoadProblem(new SyntaxError("devdesk-kit.mjs does not provide an export named 'missing'")), /缺少导出.*missing/);
  assert.equal(pageLoadProblem(new Error("offline")), "offline");
});
