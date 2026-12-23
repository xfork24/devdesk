import { resolve } from "node:path";
import { fileURLToPath } from "node:url";

// The formal artifacts, as a user runs them: the Host, Web Core and the software package.
const repo = resolve(fileURLToPath(new URL("../..", import.meta.url)), "..");
const coverageArtifacts = process.env.DEVDESK_QUALITY_COVERAGE;
export const profile = process.env.DEVDESK_E2E_PROFILE ?? "debug";
export const hostBinary = resolve(
  repo,
  "target",
  profile === "release" ? "release" : "debug",
  "devdesk-host",
);
export const python =
  process.env.DEVDESK_PYTHON ?? resolve(repo, ".venv/bin/python");
export const domainSdk = process.env.DEVDESK_SDK ?? resolve(repo, "sdk/domain");
export const webRoot = resolve(repo, "web");
export const coreWeb = coverageArtifacts
  ? resolve(coverageArtifacts, "coverage/core")
  : resolve(repo, "web/dist/core");
export const softwarePackage = coverageArtifacts
  ? resolve(coverageArtifacts, "coverage/software-development.zip")
  : resolve(repo, "target/web/software-development.zip");
export const intakePackage = resolve(repo, "target/web/intake-register.zip");
export const onboardingPackage = resolve(
  repo,
  "target/web/domain-onboarding.zip",
);
