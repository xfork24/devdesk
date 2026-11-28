import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import type { UserConfig } from "vite";

// The SDK artifact carries the configuration; this file only tells it where
// this package's entry is and which modules the two Web Core entries carry.
const sdkDir =
  process.env.DEVDESK_SDK ??
  resolve(import.meta.dirname, "../../../sdk/domain");
const {
  createDomainConfig,
}: {
  createDomainConfig: (options: {
    entry: string;
    webSdk: RegExp;
    webKit: RegExp;
    outDir: string;
  }) => UserConfig;
} = await import(resolve(sdkDir, "vite.mjs"));

const kitEntry = resolve(
  import.meta.dirname,
  "../../../web/src/kit/kit-main.ts",
);
const kitModules = [
  ...new Set(
    [
      ...readFileSync(kitEntry, "utf8").matchAll(
        /^export \* from "\.\/([^"]+)"/gm,
      ),
    ].map((match) => match[1].replace(/\.tsx?$/, "")),
  ),
];
if (!kitModules.length) throw new Error("The kit entry lists no module");

export default createDomainConfig({
  entry: resolve(import.meta.dirname, "entry.tsx"),
  webSdk: /\/web\/src\/sdk\/[\w.-]+(?:\.tsx?)?$/,
  webKit: new RegExp(`/web/src/kit/(?:${kitModules.join("|")})(?:\\.tsx?)?$`),
  outDir: "../../../target/web/software",
}) as UserConfig;
