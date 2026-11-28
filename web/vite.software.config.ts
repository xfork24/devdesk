import { defineConfig } from "vite";
import { readFileSync } from "node:fs";
import { dirname, resolve } from "node:path";
import { normalizePath } from "vite";

// The two Web Core entries are the domain's only imports from the core: the SDK (React,
// the shell contract, the request boundary and its state) and the component kit. A module
// imported by both would otherwise be compiled into the package with a state of its own.
const sdk = "/assets/devdesk-ui.mjs";
const kit = "/assets/devdesk-kit.mjs";
// The kit entry lists the shared modules; a kit module it does not list belongs to a domain.
const kitMain = readFileSync(resolve("src/kit/kit-main.ts"), "utf8");
const kitModules = [
  ...new Set(
    [...kitMain.matchAll(/^export \* from "\.\/([^"]+)"/gm)].map((match) =>
      match[1].replace(/\.tsx?$/, ""),
    ),
  ),
];
if (!kitModules.length) throw new Error("The kit entry lists no module");
const entries = new Map([
  [
    new RegExp(
      `(?:^|\/)web\/src\/kit\/(?:${kitModules.join("|")})(?:\.tsx?)?$`,
    ),
    kit,
  ],
  [/(?:^|\/)web\/src\/sdk\/[\w.-]+(?:\.tsx?)?$/, sdk],
]);
const shared = new Set(["react", "react/jsx-runtime", "react-dom", sdk, kit]);

export default defineConfig({
  base: "./",
  esbuild: { jsx: "automatic" },
  plugins: [
    {
      name: "web-core-entries",
      enforce: "pre",
      resolveId(source, importer) {
        if (!importer || !source.startsWith(".")) return null;
        // The specifier is relative; what decides is the file it resolves to.
        const target = normalizePath(resolve(dirname(importer), source));
        for (const [pattern, url] of entries)
          if (pattern.test(target)) return { id: url, external: true };
        return null;
      },
    },
  ],
  build: {
    outDir: "../target/web/software",
    emptyOutDir: true,
    modulePreload: false,
    rollupOptions: {
      // The package's chunks find each other relatively, from wherever the Host serves
      // the package; the two entries are addressed absolutely, where the core serves them.
      makeAbsoluteExternalsRelative: false,
      preserveEntrySignatures: "strict",
      input: resolve("../plugins/software-development/web/entry.tsx"),
      external: (id) => shared.has(id),
      output: {
        paths: (id) => (id === kit ? kit : sdk),
        entryFileNames: "workbench.mjs",
        chunkFileNames: "chunks/[name]-[hash].mjs",
      },
    },
  },
});
