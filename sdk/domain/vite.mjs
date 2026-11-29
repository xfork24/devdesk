// The Vite configuration a domain package's UI builds with. The package's own
// vite.config.ts calls this with its entry and the two Web Core entries' module
// matchers; React and those entries stay external and resolve to their runtime
// paths, so a package recompiles only its own sources.
import { dirname, resolve } from "node:path";

// Vite's own normalizer; inlined so this helper carries no dependency.
const normalizePath = (path) => path.replaceAll("\\", "/");

export function createDomainConfig({
  entry,
  outDir,
  basePath = "/assets/",
  webSdk,
  webKit,
}) {
  const prefix = basePath.endsWith("/") ? basePath : `${basePath}/`;
  const sdk = `${prefix}devdesk-ui.mjs`;
  const kit = `${prefix}devdesk-kit.mjs`;
  const matchers = new Map(
    [
      [webKit, kit],
      [webSdk, sdk],
    ].filter(([pattern]) => pattern instanceof RegExp),
  );
  // The entries are package names in the domain's sources and runtime paths in
  // its bundle; `paths` rewrites them for the output.
  const shared = new Set([
    "react",
    "react/jsx-runtime",
    "react-dom",
    sdk,
    kit,
    "@devdesk/web-sdk",
    "@devdesk/web-kit",
  ]);
  return {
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
          for (const [pattern, url] of matchers)
            if (pattern.test(target)) return { id: url, external: true };
          return null;
        },
      },
    ],
    build: {
      outDir,
      emptyOutDir: true,
      modulePreload: false,
      rollupOptions: {
        // The package's chunks find each other relatively, from wherever the Host
        // serves the package; the two entries are addressed absolutely, where the
        // core serves them.
        makeAbsoluteExternalsRelative: false,
        preserveEntrySignatures: "strict",
        input: entry,
        external: (id) => shared.has(id),
        output: {
          paths: (id) => (id === kit || id === "@devdesk/web-kit" ? kit : sdk),
          entryFileNames: "workbench.mjs",
          chunkFileNames: "chunks/[name]-[hash].mjs",
        },
      },
    },
  };
}
