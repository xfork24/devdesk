import type { ServiceDescriptor } from "../sdk/domain-services";
import type { Data } from "../sdk/context";
import {
  RpcError,
  type HostVersion,
  type OrchestrationMode,
} from "../sdk/rpc-types";
import { version } from "../../package.json";

export type Lifecycle = HostVersion & { status?: string };
export type Package = {
  id: string;
  version: string;
  digest: string;
  runtime?: string;
  installation?: {
    source: string;
    signature: string;
    review_verified: boolean;
  };
  activation?: {
    source: string;
    signature: string;
    epoch: number;
    steady_services: string[];
  };
};
export type Contribution = {
  id: string;
  title: string;
  query: string;
  projection?: boolean;
  fields: { key: string; label: string }[];
  inputs: { key: string; label: string }[];
};
type Binding = {
  contribution: string;
  entry: string;
  export: string;
  home?: boolean;
};
/** A business of the package, its page entry and the services callers may
 * use; the shell offers the platform's standard page for each service. */
export type BusinessPage = {
  id: string;
  title?: string;
  entry?: string | null;
  services: { id: string; version: number; title?: string }[];
};
export type DomainView = {
  receive_action?: string | null;
  businesses?: BusinessPage[];
  id: string;
  title?: string | null;
  description?: string | null;
  digest: string;
  version: string;
  epoch: number;
  active: Package | null;
  contributions: Contribution[] | null;
  targets:
    | {
        renderer: string;
        sdk: number;
        kit?: string;
        services?: ServiceDescriptor[];
        isolation?: "inline" | "iframe";
        bindings: Binding[];
        styles?: string[];
      }[]
    | null;
  sources: CoreRecord[] | null;
  agent_workflows?: string[] | null;
  agent_auto_workflows?: string[] | null;
  orchestration_modes?: OrchestrationMode[];
  defaults?: { orchestration?: { mode: OrchestrationMode } };
  project_connection?: string;
  entity_types?: Record<string, { workflows?: Record<string, unknown> }> | null;
};
export type Directory = {
  trust_sensitive?: boolean;
  businesses?: BusinessPage[];
  epoch: number;
  domains?: DomainView[];
  active: Package | null;
  contributions: Contribution[] | null;
  targets:
    | {
        renderer: string;
        sdk: number;
        kit?: string;
        services?: ServiceDescriptor[];
        isolation?: "inline" | "iframe";
        bindings: Binding[];
        styles?: string[];
      }[]
    | null;
  sources: CoreRecord[] | null;
  agent_workflows?: string[] | null;
  agent_auto_workflows?: string[] | null;
  orchestration_modes?: OrchestrationMode[];
  defaults?: { orchestration?: { mode: OrchestrationMode } };
  project_connection?: string;
  entity_types?: Record<string, { workflows?: Record<string, unknown> }> | null;
};
type CoreRecord = { id: string; name: string; type: string };
// SDK and kit compatibility follow their public API major versions.
const WEB_SDK_MAJOR = 1;
const WEB_KIT_MAJOR = version.split(".")[0];
export const reactTargets = (directory?: Directory) =>
  directory?.targets?.filter(({ renderer }) => renderer === "web.react") ?? [];
// Minor kit releases can share the same public interface.
export const supportedTarget = (directory?: Directory) =>
  reactTargets(directory).find(
    ({ sdk, kit }) =>
      sdk === WEB_SDK_MAJOR &&
      (kit === undefined || kit.split(".")[0] === WEB_KIT_MAJOR),
  );
// Whether the page of a contribution is one the package binds: such a page carries its
// own navigation, where a contribution without a binding gets the core's form.
export const hasBinding = (directory: Directory | undefined, id?: string) =>
  !!id &&
  !!supportedTarget(directory)?.bindings.some(
    ({ contribution }) => contribution === id,
  );
export async function rpc<T>(
  method: string,
  params: Data = {},
  signal?: AbortSignal,
): Promise<T> {
  const response = await fetch("/rpc", {
    method: "POST",
    signal,
    headers: {
      "content-type": "application/json",
      "x-devdesk-client": "workbench",
    },
    body: JSON.stringify({
      jsonrpc: "2.0",
      id: crypto.randomUUID(),
      method,
      params,
    }),
  });
  if (!response.ok) throw new Error(`HTTP ${response.status}`);
  const body = await response.json();
  if (body.error)
    throw new RpcError(
      body.error.data?.code ?? "",
      body.error.message,
      body.error.data,
    );
  return body.result as T;
}

// `view`, `project_id` and `domain` are the core's; every other query parameter is the domain's.
const CORE_KEYS = new Set(["view", "project_id", "domain"]);
export function domainParams(search = location.search) {
  const params: Record<string, string> = {};
  new URLSearchParams(search).forEach((value, key) => {
    if (!CORE_KEYS.has(key)) params[key] = value;
  });
  return params;
}
export function mergedRoute(changes: Record<string, string | null>) {
  const url = new URLSearchParams(location.search);
  for (const [key, value] of Object.entries(changes)) {
    if (CORE_KEYS.has(key)) continue;
    if (value === null) url.delete(key);
    else url.set(key, value);
  }
  return url;
}

export function confirmServiceHistoryDelete(params: Data) {
  return window.confirm(
    `永久删除这次提交及其专属的上传图片、生成文件、识别结果、业务记录和签收凭据？原下载链接将失效，操作无法撤销。其他提交仍在使用的文件和共享数据会保留。\n\n服务 ${params.service}\n请求 ${params.request_id}`,
  );
}

export function message(error: unknown) {
  return error instanceof Error ? error.message : String(error);
}

export function clearProjectRoute(url: URL, tab = url.searchParams.get("tab")) {
  const next = new URLSearchParams();
  const domain = url.searchParams.get("domain");
  const view = url.searchParams.get("view");
  if (domain) next.set("domain", domain);
  if (view) next.set("view", view);
  if (tab) next.set("tab", tab);
  url.search = next.toString();
  history.replaceState(null, "", url);
  window.dispatchEvent(new PopStateEvent("popstate"));
}

function projectSelectionKey(domain: string) {
  return `devdesk:last-project:${domain}`;
}

export function lastDomainProject(domain: string) {
  try {
    return sessionStorage.getItem(projectSelectionKey(domain));
  } catch {
    return null;
  }
}

export function rememberDomainProject(domain: string, project: string) {
  try {
    const key = projectSelectionKey(domain);
    if (project) sessionStorage.setItem(key, project);
    else sessionStorage.removeItem(key);
  } catch {
    // A storage preference must never prevent navigation.
  }
}

export function checkDomainProject(
  domain: DomainView,
  project: string,
  signal: AbortSignal,
) {
  return rpc(
    "query.project_directory",
    {
      project_id: project,
      domain_id: domain.id,
      domain_epoch: domain.epoch,
      limit: 1,
    },
    signal,
  );
}

/** The domain's only project, so a page that needs a project opens on it
 * instead of asking the person to choose from a list of one. */
export async function soleDomainProject(
  domain: DomainView,
  signal: AbortSignal,
): Promise<string | undefined> {
  const page = (await rpc(
    "query.project_directory",
    { domain_id: domain.id, domain_epoch: domain.epoch, limit: 2 },
    signal,
  )) as { total_projects?: number; projects?: { id: string }[] };
  return page?.total_projects === 1 ? page.projects?.[0]?.id : undefined;
}

/** The view of a service's standard page. */
export const serviceViewOf = (service: { id: string; version: number }) =>
  `service:${service.id}@${service.version}`;

/** Keep the package overview and its sidebar in the same order. */
export function businessServices(directory?: Directory) {
  return (directory?.businesses ?? []).flatMap((business) =>
    business.services.map((service) => ({
      ...service,
      title: service.title ?? business.title ?? service.id,
      view: serviceViewOf(service),
    })),
  );
}

/** The platform's overview of a package: its name, version and services. */
export const PACKAGE_OVERVIEW = "overview";

/** The SDK can wrap a service home in a generated directory, retaining
 * the original business binding alongside it. Explicit workbenches keep
 * their own navigation. */
export function hasBusinessHome(directory?: Directory): boolean {
  const bindings = supportedTarget(directory)?.bindings;
  const home = bindings?.find((binding) => binding.home);
  // Service-only packages have no target or contribution. The Host has
  // already filtered business references to callable public services.
  if (!home) return !!directory?.businesses?.some((b) => b.services.length > 0);
  const generated =
    home.contribution === directory?.active?.id + ".business-directory";
  return !!directory?.businesses?.some(
    (b) =>
      b.entry &&
      b.services.length > 0 &&
      (b.entry === home.entry ||
        (generated && bindings?.some((binding) => binding.entry === b.entry))),
  );
}

/** The name a person reads for a package: its declared title, else its id. */
export const domainTitle = (domain: { id: string; title?: string | null }) =>
  domain.title || domain.id;

/** The enabled domains without the bodies of their sources, which are megabytes. */
export const readDirectory = (signal?: AbortSignal) =>
  rpc<Directory>("query.domain.active", { source_bodies: false }, signal);

export function workbenchEntry(directory?: Directory) {
  return supportedTarget(directory)?.bindings.find(({ home }) => home)
    ?.contribution;
}

export function enabledDomainsOf(directory?: Directory): DomainView[] {
  if (!directory) return [];
  if (directory.domains) return directory.domains;
  if (!directory.active) return [];
  return [
    {
      id: directory.active.id,
      digest: directory.active.digest,
      version: directory.active.version,
      epoch: directory.epoch,
      active: directory.active,
      businesses: directory.businesses,
      contributions: directory.contributions,
      targets: directory.targets,
      sources: directory.sources,
      agent_workflows: directory.agent_workflows,
      agent_auto_workflows: directory.agent_auto_workflows,
      orchestration_modes: directory.orchestration_modes,
      project_connection: directory.project_connection,
      entity_types: directory.entity_types,
    },
  ];
}

export function resolveDomainView(
  directory: Directory | undefined,
  selectedDomain: string | null,
  selectedView: string | null,
): DomainView | undefined {
  const domains = enabledDomainsOf(directory);
  if (!domains.length) return undefined;
  if (selectedDomain) {
    const explicit = domains.find(({ id }) => id === selectedDomain);
    if (explicit) return explicit;
  }
  if (selectedView) {
    const byContribution = domains.find((domain) =>
      domain.contributions?.some(({ id }) => id === selectedView),
    );
    if (byContribution) return byContribution;
    const byService = domains.find((domain) =>
      domain.businesses?.some((business) =>
        business.services.some(
          (service) => serviceViewOf(service) === selectedView,
        ),
      ),
    );
    if (byService) return byService;
  }
  if (directory?.active?.digest) {
    const primary = domains.find(
      ({ digest }) => digest === directory.active?.digest,
    );
    if (primary) return primary;
  }
  return domains[0];
}

export function asDirectory(
  directory: Directory | undefined,
  domain: DomainView | undefined,
): Directory | undefined {
  if (!directory) return undefined;
  if (!domain) return directory;
  return {
    epoch: domain.epoch,
    domains: directory.domains,
    active: domain.active,
    contributions: domain.contributions,
    businesses: domain.businesses,
    targets: domain.targets,
    sources: domain.sources,
    agent_workflows: domain.agent_workflows,
    agent_auto_workflows: domain.agent_auto_workflows,
    orchestration_modes: domain.orchestration_modes,
    project_connection: domain.project_connection,
    entity_types: domain.entity_types,
  };
}
