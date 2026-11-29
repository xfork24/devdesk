import { resolve } from "node:path";
import type { UserConfig } from "vite";

const sdkDir =
  process.env.DEVDESK_SDK ??
  resolve(import.meta.dirname, "../../../sdk/domain");
const {
  createDomainConfig,
}: {
  createDomainConfig: (options: {
    entry: string;
    outDir: string;
  }) => UserConfig;
} = await import(resolve(sdkDir, "vite.mjs"));

export default createDomainConfig({
  entry: resolve(import.meta.dirname, "entry.tsx"),
  outDir: "../../../target/web/ecommerce-outbound",
}) as UserConfig;
