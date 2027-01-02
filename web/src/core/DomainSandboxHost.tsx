import {
  serviceEnvelope,
  type ServiceDescriptor,
} from "../sdk/domain-services";
import { DISCUSSION_NAMESPACE, transferMaterial } from "../sdk/materials";
import {
  useCallback,
  useEffect,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
} from "react";
import type {
  Data,
  DelegationRequest,
  DomainDestination,
  DomainRoute,
} from "../sdk/context";
import { RpcError } from "../sdk/rpc-types";
import {
  AUTHORIZE_DELEGATION,
  type SandboxState,
} from "../sdk/sandbox-runtime";
import { SidebarControls } from "../sdk/domain-sidebar";
import { sharedLink } from "../sdk/shared-pages";
import { readSidebarMenu, type SidebarMenu } from "../sdk/sidebar-model";
import { ExtensionNavigation } from "../sdk/workbench-layout";
import { confirmServiceHistoryDelete, message, rpc } from "./workbench-domain";
import { directoryEvents, projectEvents, sharedEvents } from "./shared-events";
import { useDelegationReadiness } from "./use-delegation-readiness";

type Lease = {
  src: string;
  asset_token: string;
  bridge_token: string;
  methods: string[];
  services?: ServiceDescriptor[];
};
type Shell = {
  project: string;
  selectProject: (id: string) => void;
  route: DomainRoute;
  navigate: (target: DomainDestination) => void;
  receivers: ReadonlyArray<{ id: string; action: string }>;
  openReceiver: (id: string) => void;
};
type Props = {
  domain: string;
  epoch: number;
  digest: string;
  contribution: string;
  title: string;
  allowedViews: string[];
  shell: Shell;
  streamGeneration: number;
};

// Platform pages a domain page may open: configuration, history, settings,
// packages, the project work list (where project and work settings live) and the
// services page (where a stopped request is resumed).
const coreViews = new Set([
  "core",
  "history",
  "settings",
  "packages",
  "operations",
  "services",
]);
const eventGrantMs = 5 * 60_000;

function openExternalLink(href: string) {
  try {
    const url = new URL(href);
    if (
      url.protocol === "https:" &&
      url.origin !== location.origin &&
      !url.username &&
      !url.password
    )
      window.open(url.href, "_blank", "noopener,noreferrer");
  } catch {
    // Ignore malformed destinations supplied by an isolated page.
  }
}

async function bridgeRpc(
  lease: Lease,
  method: string,
  params: Data,
  signal: AbortSignal,
  operatorConfirmed = false,
): Promise<Data> {
  const serviceTransfer = method.startsWith("bridge.service.");
  if (method.startsWith("bridge.material.") || serviceTransfer) {
    const action = method.slice(
      serviceTransfer ? "bridge.service.".length : "bridge.material.".length,
    );
    if (serviceTransfer && !["upload", "download", "preview"].includes(action))
      throw new RpcError("permission_denied", "领域服务文件操作无效");
    const required = serviceTransfer
      ? action !== "upload"
        ? ["service.files"]
        : [
            "service.upload.begin",
            "service.upload.commit",
            "service.upload.cancel",
          ]
      : action === "upload"
        ? ["material.begin", "material.commit", "material.cancel"]
        : action === "download"
          ? ["material.describe", "material.received"]
          : ["material.describe"];
    if (!required.every((name) => lease.methods.includes(name)))
      throw new RpcError("permission_denied", "该页面未声明材料传输权限");
    return transferMaterial(
      action,
      params,
      (name, args = {}) =>
        bridgeRpc(
          lease,
          name,
          args,
          name === "material.cancel" || name === "service.upload.cancel"
            ? AbortSignal.timeout(5000)
            : signal,
        ),
      signal,
      lease.bridge_token,
      serviceTransfer,
    );
  }
  if (!lease.methods.includes(method))
    throw new RpcError("permission_denied", "领域页面未声明此 RPC 权限");
  const response = await fetch("/rpc", {
    method: "POST",
    headers: {
      "content-type": "application/json",
      "x-devdesk-client": "workbench",
    },
    signal,
    body: JSON.stringify({
      jsonrpc: "2.0",
      id: crypto.randomUUID(),
      ...serviceEnvelope(lease.services, method, params),
      domain_bridge: lease.bridge_token,
      operator_confirmed: operatorConfirmed,
    }),
  });
  if (!response.ok)
    throw new RpcError("session_expired", "领域页面无法连接内核");
  const data = await response.json();
  if (
    data.error?.data?.code === "operator_confirmation_required" &&
    !operatorConfirmed
  ) {
    signal.throwIfAborted();
    const command = JSON.stringify(params, null, 2);
    if (command.length > 8192)
      throw new RpcError("invalid_params", "操作内容过长，请在受信工作区处理");
    if (method === "service.history.purge") {
      if (!confirmServiceHistoryDelete(params)) return { cancelled: true };
      return bridgeRpc(lease, method, params, signal, true);
    }
    const prompt =
      method === "domain.entity.purge" && typeof params.request_id === "string"
        ? `永久删除「${String(params.request_title || params.request_id)
            .replace(/[\r\n]/g, " ")
            .slice(
              0,
              120,
            )}」？\n办理中的请求将先停止。专属材料、流程、会话、审批和交付记录将被清除，无法撤销。删除后无法再从原单追溯审批。\n已上线的业务、业务数据和仓库会保留。\n项目 ${params.project_id}\n请求 ${params.request_id}`
        : method === "domain.entity.purge" &&
            typeof params.root_instance_id === "string"
          ? `永久删除工作及其专属会话、交付和关联业务数据？此操作无法撤销。\n项目 ${params.project_id}\n执行 ${params.root_instance_id}`
          : `授权领域操作\n\n${method}\n${command}`;
    if (!window.confirm(prompt))
      throw new RpcError("permission_denied", "操作员取消授权");
    return bridgeRpc(lease, method, params, signal, true);
  }
  if (data.error)
    throw new RpcError(
      data.error.data?.code ?? "",
      data.error.message,
      data.error.data,
    );
  return data.result;
}

/** Only a service this page may submit to, and only its own declaration: what is
 * missing and what gets authorized comes from the Host. */
function delegationRequest(lease: Lease, params: Data): DelegationRequest {
  const service = lease.services?.find(
    ({ id, version }) => id === params?.service && version === params.version,
  );
  if (!service || !lease.methods.includes("service.submit"))
    throw new RpcError("permission_denied", "领域页面未声明此服务");
  const { input } = params;
  if (!input || typeof input !== "object" || Array.isArray(input))
    throw new RpcError("invalid_params", "缺少申请内容");
  return {
    service: service.id,
    version: service.version,
    input: input as Data,
  };
}

export function DomainSandboxHost({
  domain,
  epoch,
  digest,
  contribution,
  title,
  allowedViews,
  shell,
  streamGeneration,
}: Props) {
  const [lease, setLease] = useState<Lease>();
  const [error, setError] = useState("");
  const [menu, setMenu] = useState<SidebarMenu | null>(null);
  const frame = useRef<HTMLIFrameElement>(null);
  const port = useRef<MessagePort>(null);
  const deadline = useRef<ReturnType<typeof setTimeout>>(undefined);
  const reset = useRef<(() => void) | null>(null);
  const { authorizeDelegation, dialog } = useDelegationReadiness(
    shell.project,
    domain,
    epoch,
  );
  const navigation = useRef({ shell, allowedViews, authorizeDelegation });
  const state = useMemo<SandboxState>(
    () => ({
      epoch,
      contribution,
      project: shell.project,
      receivers: shell.receivers,
      params: { ...shell.route.params },
      streamGeneration,
    }),
    [
      epoch,
      contribution,
      shell.project,
      shell.receivers,
      shell.route.params,
      streamGeneration,
    ],
  );
  const initial = useRef(state);
  useLayoutEffect(() => {
    navigation.current = { shell, allowedViews, authorizeDelegation };
    initial.current = state;
  }, [shell, allowedViews, authorizeDelegation, state]);
  useEffect(() => {
    const lifetime = new AbortController();
    let allocated: Lease | undefined;
    const release = (lease: Lease) => {
      void rpc("domain.sandbox.release", {
        bridge_token: lease.bridge_token,
      }).catch(() => {});
    };
    void rpc<Lease>(
      "query.domain.sandbox",
      { domain_id: domain, epoch, digest, contribution },
      lifetime.signal,
    ).then(
      (lease) => {
        if (lifetime.signal.aborted) release(lease);
        else {
          allocated = lease;
          setLease(lease);
        }
      },
      (error: unknown) => {
        if (!lifetime.signal.aborted) setError(message(error));
      },
    );
    return () => {
      lifetime.abort();
      reset.current?.();
      if (allocated) release(allocated);
    };
  }, [domain, epoch, digest, contribution]);
  useEffect(() => {
    port.current?.postMessage({ type: "context", state });
  }, [state]);

  const connect = useCallback(
    (event: MessageEvent) => {
      const child = frame.current?.contentWindow;
      if (
        !lease ||
        !child ||
        port.current ||
        event.source !== child ||
        event.origin !== "null" ||
        event.data?.type !== "devdesk-domain-ready" ||
        event.data.token !== lease.asset_token
      )
        return;
      const channel = new MessageChannel();
      const endpoint = channel.port1;
      const inFlight = new Map<number, AbortController>();
      const streams = new Map<number, AbortController>();
      const lifetime = new AbortController();
      reset.current = () => {
        lifetime.abort();
        endpoint.close();
        port.current = null;
        inFlight.forEach((controller) => controller.abort());
        streams.forEach((stream) => stream.abort());
      };
      port.current = endpoint;
      const post = (value: Data) => {
        if (!lifetime.signal.aborted) endpoint.postMessage(value);
      };
      const permittedProject = async (project: string) => {
        if (!project || project === initial.current.project) return true;
        try {
          await bridgeRpc(
            lease,
            "query.project_directory",
            { project_id: project, limit: 1 },
            AbortSignal.any([AbortSignal.timeout(5000), lifetime.signal]),
          );
          return !lifetime.signal.aborted;
        } catch {
          return false;
        }
      };

      endpoint.onmessage = ({ data }) => {
        if (!data || typeof data !== "object" || lifetime.signal.aborted)
          return;
        const { type, id } = data;
        if (type === "ready") {
          clearTimeout(deadline.current);
        } else if (type === "open-receiver") {
          const { shell } = navigation.current;
          if (
            navigator.userActivation.isActive &&
            typeof data.receiver === "string" &&
            shell.receivers.some((target) => target.id === data.receiver)
          ) {
            shell.openReceiver(data.receiver);
          }
        } else if (type === "sidebar") {
          setMenu(readSidebarMenu(data.menu));
        } else if (type === "page-error" && typeof data.reason === "string") {
          setError(data.reason.slice(0, 500));
        } else if (
          type === "request" &&
          Number.isSafeInteger(id) &&
          typeof data.method === "string"
        ) {
          if (inFlight.has(id) || inFlight.size >= 32) {
            post({
              type: "reply",
              id,
              error: { code: "busy", message: "领域页面请求数量已达上限" },
            });
            return;
          }
          const binary =
            data.method.startsWith("bridge.material.") ||
            data.method.startsWith("bridge.service.");
          if (
            binary &&
            data.params?.project_id !== DISCUSSION_NAMESPACE &&
            (!initial.current.project ||
              data.params?.project_id !== initial.current.project)
          ) {
            post({
              type: "reply",
              id,
              error: {
                code: "permission_denied",
                message: "材料传输必须属于当前项目",
              },
            });
            return;
          }
          const controller = new AbortController();
          inFlight.set(id, controller);
          // A person answers this one, so it has no deadline.
          const authorize = async () =>
            navigation.current.authorizeDelegation(
              delegationRequest(lease, data.params),
            );
          const call = () =>
            bridgeRpc(
              lease,
              data.method,
              data.params,
              AbortSignal.any([
                controller.signal,
                AbortSignal.timeout(
                  data.method === "domain.entity.purge" ||
                    data.method === "service.history.purge"
                    ? 300_000
                    : binary
                      ? 180_000
                      : 30_000,
                ),
              ]),
            );
          void (data.method === AUTHORIZE_DELEGATION ? authorize() : call())
            .then(
              (value) => post({ type: "reply", id, value }),
              (error: unknown) => {
                if (!controller.signal.aborted)
                  post({
                    type: "reply",
                    id,
                    error:
                      error instanceof RpcError
                        ? {
                            code: error.code,
                            message: error.message,
                            data: error.data,
                          }
                        : {
                            code: "connection_failed",
                            message: message(error),
                          },
                  });
              },
            )
            .finally(() => inFlight.delete(id));
        } else if (type === "cancel") {
          inFlight.get(id)?.abort();
        } else if (type === "events" && Number.isSafeInteger(id)) {
          if (streams.has(id)) return;
          if (streams.size >= 4) {
            post({
              type: "source",
              id,
              event: "stream-rejected",
              data: "busy",
            });
            return;
          }
          const project = data.projectId;
          if (
            project !== undefined &&
            (typeof project !== "string" || !project)
          )
            return;
          const subscription = new AbortController();
          const signal = AbortSignal.any([
            subscription.signal,
            lifetime.signal,
          ]);
          streams.set(id, subscription);
          const report = (event: string, data?: string, lastEventId?: string) =>
            post({ type: "source", id, event, data, lastEventId });
          const path = project
            ? projectEvents(project, epoch)
            : directoryEvents;
          if (!project) {
            const source = sharedEvents(path, signal);
            source.onopen = () => report("open");
            source.onerror = () => report("error");
            source.addEventListener("domain", () =>
              report("message", JSON.stringify({ kind: "resource.changed" })),
            );
            return;
          }

          // The Host validates the original bridge grant. Its token stays in
          // the parent and never becomes the key for a shared transport.
          const check = async () => {
            try {
              const query = new URLSearchParams({
                project_id: project,
                domain_epoch: String(epoch),
              });
              const response = await fetch(`/events?${query}`, {
                method: "HEAD",
                headers: { "x-devdesk-domain-bridge": lease.bridge_token },
                signal: AbortSignal.any([signal, AbortSignal.timeout(5000)]),
              });
              return response.ok && !signal.aborted;
            } catch {
              return false;
            }
          };
          void check().then((granted) => {
            if (signal.aborted) return;
            if (!granted) {
              report("error");
              return;
            }
            const selected = initial.current.project;
            const active = () =>
              !signal.aborted && initial.current.project === selected;
            const source = sharedEvents(path, signal);
            let authorizedUntil = Date.now() + eventGrantMs;
            const authorized = () => Date.now() < authorizedUntil;
            let grant = 0;
            let deferred = false;
            const renew = async () => {
              authorizedUntil = 0;
              const attempt = ++grant;
              const granted = await check();
              if (!active() || attempt !== grant) return;
              if (granted) authorizedUntil = Date.now() + eventGrantMs;
              if (granted) {
                report("open");
                report(
                  "message",
                  JSON.stringify({ kind: "stream.reset", project_id: project }),
                );
              } else report("error");
            };
            const timer = setInterval(
              () => void renew(),
              eventGrantMs - 60_000,
            );
            signal.addEventListener("abort", () => clearInterval(timer), {
              once: true,
            });
            source.onopen = () => {
              deferred = false;
              if (!active()) return;
              if (authorized()) report("open");
              else void renew();
            };
            source.onerror = () => {
              if (!deferred) {
                grant++;
                authorizedUntil = 0;
              }
              if (active()) report("error");
            };
            source.onmessage = (event) => {
              if (!active()) return;
              const value = JSON.parse(event.data);
              if (
                value.project_id !== project ||
                value.kind === "configuration.changed"
              )
                return;
              if (!authorized()) {
                // A content-free reset only requests a read. The iframe's
                // RPC still needs an active lease and the original scope.
                if (value.kind === "stream.reset")
                  report(
                    "message",
                    JSON.stringify({
                      kind: "stream.reset",
                      project_id: project,
                    }),
                  );
                return;
              }
              // On ready the page learns whether its read is still current. The
              // per-project clocks stay here: `project_sources` covers them all.
              if (value.kind !== "stream.ready")
                delete value.configuration_version;
              else delete value.configuration_version?.source_epochs;
              report("message", JSON.stringify(value), event.lastEventId);
            };
            source.addEventListener("stream-deferred", () => {
              if (!active()) return;
              deferred = true;
              report("stream-deferred");
            });
          });
        } else if (type === "close-events") {
          streams.get(id)?.abort();
          streams.delete(id);
        } else if (
          type === "select-project" &&
          typeof data.project === "string"
        ) {
          void permittedProject(data.project).then((ok) => {
            if (ok) navigation.current.shell.selectProject(data.project);
          });
        } else if (
          type === "navigate" &&
          typeof data.target?.view === "string"
        ) {
          const { view, project, params } = data.target;
          const allowed =
            navigation.current.allowedViews.includes(view) ||
            coreViews.has(view);
          if (
            allowed &&
            (project === undefined || typeof project === "string")
          ) {
            void permittedProject(project ?? "").then((ok) => {
              if (ok)
                navigation.current.shell.navigate({
                  view,
                  project,
                  params: routeParams(params, false) as Record<string, string>,
                });
            });
          }
        } else if (
          type === "follow-link" &&
          typeof data.href === "string" &&
          data.href.length <= 8192
        ) {
          const newTab = data.newTab === true;
          if (newTab && !navigator.userActivation.isActive) return;
          if (!data.href.startsWith("?")) {
            if (newTab) openExternalLink(data.href);
            return;
          }
          const query = new URLSearchParams(data.href);
          // An older catalog link names no view; going to the shared page directly
          // keeps the page it was clicked on in the history.
          const moved = sharedLink(query);
          const view = moved?.view ?? (query.get("view") || contribution);
          const current = navigation.current;
          const domainPage = current.allowedViews.includes(view);
          if (!domainPage && !coreViews.has(view)) return;
          const project =
            query.get("project_id") ??
            (domainPage ? current.shell.project : undefined);
          for (const key of ["domain", "view", "project_id", "asset_token"])
            query.delete(key);
          const params =
            moved?.params ??
            (routeParams(Object.fromEntries(query), false) as Record<
              string,
              string
            >);
          void permittedProject(project ?? "").then((ok) => {
            if (!ok || lifetime.signal.aborted) return;
            if (!newTab) {
              navigation.current.shell.navigate({
                view,
                // A shared page carries the project in its own parameter.
                project: moved ? undefined : project,
                params,
              });
              return;
            }
            if (!navigator.userActivation.isActive) return;
            const url = new URLSearchParams({ ...params, view });
            if (domainPage) url.set("domain", domain);
            if (project && !moved) url.set("project_id", project);
            window.open(`/?${url}`, "_blank", "noopener,noreferrer");
          });
        } else if (type === "route") {
          const changes = routeParams(data.params, true);
          const route = navigation.current.shell.route;
          (data.push === true ? route.push : route.replace)(changes);
        }
      };
      endpoint.start();
      child.postMessage(
        {
          type: "devdesk-domain-init",
          token: lease.asset_token,
          state: {
            ...initial.current,
            rpcMethods: lease.methods,
            intakeServices: lease.services?.flatMap(
              ({ id, version, operations }) => {
                const bindings = Object.values(operations ?? {});
                const workflowReplies = bindings.some(
                  (op) =>
                    op.effect === "workflow" &&
                    op.target === "workflow.step.input",
                );
                return bindings
                  .filter(
                    (op) =>
                      op.effect === "intake" &&
                      op.target === "domain.entity.put" &&
                      typeof op.fixed?.type_ref === "string",
                  )
                  .map((op) => ({
                    type: op.fixed!.type_ref,
                    workflowReplies,
                    service: id,
                    version,
                  }));
              },
            ),
          },
        },
        "*",
        [channel.port2],
      );
    },
    [lease, epoch, domain, contribution],
  );

  useLayoutEffect(() => {
    if (!lease) return;
    window.addEventListener("message", connect);
    deadline.current = setTimeout(() => setError("领域页面载入超时"), 12000);
    return () => {
      clearTimeout(deadline.current);
      window.removeEventListener("message", connect);
    };
  }, [lease, connect]);

  if (error) throw new Error(error);
  if (!lease) return <p role="status">正在载入领域页面…</p>;
  return (
    <>
      {menu && (
        <ExtensionNavigation>
          <SidebarControls
            menu={menu}
            onAction={(action) => {
              port.current?.postMessage({ type: "sidebar-action", action });
            }}
          />
        </ExtensionNavigation>
      )}
      <iframe
        ref={frame}
        className="domain-sandbox-frame"
        title={title}
        src={lease.src}
        sandbox="allow-scripts allow-forms allow-modals"
        referrerPolicy="no-referrer"
      />
      {dialog}
    </>
  );
}

function routeParams(
  input: unknown,
  allowNull: boolean,
): Record<string, string | null> {
  if (!input || typeof input !== "object" || Array.isArray(input)) return {};
  return Object.fromEntries(
    Object.entries(input)
      .filter(
        ([key, value]) =>
          key.length <= 100 &&
          ((typeof value === "string" && value.length <= 2048) ||
            (allowNull && value === null)),
      )
      .slice(0, 64),
  );
}
