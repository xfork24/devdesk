import { defineConfig, normalizePath } from "vite";
import { resolve } from "node:path";

const pluginRoot = `${normalizePath(resolve("../plugins"))}/`;

// The page is the build root, so it lands at <outDir>/index.html. The two library
// entries are given by absolute path; paths resolve against web/.
export default defineConfig({
  root: "src/core",
  // Resolve dynamic preload URLs from the importing module inside each sandbox.
  base: "./",
  plugins: [
    {
      name: "domain-sandbox-assets",
      generateBundle(_, outputs) {
        const files = new Set<string>();
        const styles = new Set<string>();
        function include(path: string) {
          if (!path.startsWith("assets/") || files.has(path.slice(7))) return;
          files.add(path.slice(7));
          const output = outputs[path];
          if (output?.type !== "chunk") return;
          for (const dependency of [
            ...output.imports,
            ...output.dynamicImports,
          ])
            include(dependency);
          for (const css of output.viteMetadata?.importedCss ?? []) {
            include(css);
            styles.add(css.slice(7));
          }
          for (const asset of output.viteMetadata?.importedAssets ?? [])
            include(asset);
        }
        for (const output of Object.values(outputs)) {
          if (
            output.type === "chunk" &&
            ["devdesk-ui", "devdesk-kit", "domain-sandbox"].includes(
              output.name,
            )
          )
            include(output.fileName);
        }
        this.emitFile({
          type: "asset",
          fileName: "sandbox-assets.json",
          source: JSON.stringify({
            files: [...files].sort(),
            styles: [...styles].sort(),
          }),
        });
      },
    },
    {
      name: "core-workbench-imports",
      generateBundle(_, outputs) {
        for (const output of Object.values(outputs)) {
          if (output.type !== "chunk") continue;
          for (const id of Object.keys(output.modules)) {
            if (
              id.startsWith(pluginRoot) ||
              /\/src\/(?:core\/App\.tsx|kit\/(?:FeatureBranchQueue|RepositorySettings)\.tsx)$/.test(
                id,
              )
            ) {
              this.error(`The Web Core bundle includes a domain module: ${id}`);
            }
          }
        }
      },
    },
  ],
  build: {
    outDir: resolve("dist/core"),
    emptyOutDir: true,
    rollupOptions: {
      preserveEntrySignatures: "exports-only",
      input: {
        app: resolve("src/core/index.html"),
        cluster: resolve("src/core/cluster.html"),
        "domain-sandbox": resolve("src/core/sandbox-entry.tsx"),
        "devdesk-ui": resolve("src/sdk/domain-sdk.ts"),
        "devdesk-kit": resolve("src/kit/kit-main.ts"),
      },
      output: {
        entryFileNames: (chunk) =>
          chunk.name === "devdesk-ui"
            ? "assets/devdesk-ui.mjs"
            : chunk.name === "devdesk-kit"
              ? "assets/devdesk-kit.mjs"
              : chunk.name === "domain-sandbox"
                ? "assets/domain-sandbox.mjs"
                : "assets/[name]-[hash].js",
      },
    },
  },
});
