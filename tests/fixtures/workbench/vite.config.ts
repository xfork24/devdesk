import { resolve } from "node:path";

const dependencies = resolve(import.meta.dirname, "../../../web/node_modules");
const web = resolve(import.meta.dirname, "../../../web/src");

export default {
  root: import.meta.dirname,
  esbuild: { jsx: "automatic" },
  resolve: {
    alias: [
      // The package imports the two Web Core entries by package name.
      {
        find: "@devdesk/web-sdk",
        replacement: resolve(web, "sdk/domain-sdk.ts"),
      },
      {
        find: "@devdesk/web-kit",
        replacement: resolve(web, "kit/kit-main.ts"),
      },
      { find: "react-dom", replacement: resolve(dependencies, "react-dom") },
      { find: "react", replacement: resolve(dependencies, "react") },
    ],
  },
  build: {
    outDir: "../../../target/web/fixture",
    emptyOutDir: true,
  },
};
