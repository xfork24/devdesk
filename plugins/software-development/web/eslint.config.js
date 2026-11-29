import { resolve } from "node:path";

const sdkDir =
  process.env.DEVDESK_SDK ??
  resolve(import.meta.dirname, "../../../sdk/domain");
const { createDomainEslintConfig } = await import(
  resolve(sdkDir, "eslint.mjs")
);

export default await createDomainEslintConfig({
  packageDir: import.meta.dirname,
  entry: "entry.tsx",
});
