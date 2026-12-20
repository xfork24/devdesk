import { createElement as h, useDomain } from "/assets/devdesk-ui.mjs";
import { ServiceWorkbench } from "/assets/devdesk-kit.mjs";

// The platform's standard page for one domain service. Everything it shows
// and sends comes from the service's public contract (input form, file
// upload, delivery mode, interactions with their prefilled answer, progress,
// downloads, cancel). A package does not hand-write this page: the SDK writes
// it with `devdesk-domain service-page`, followed by one `const service` line.
export function Workbench() {
  const { project, request } = useDomain();
  if (!project.id) return h("p", null, "请先选择项目。");
  return h(ServiceWorkbench, {
    key: project.id,
    request,
    projectId: project.id,
    service: service.id,
    version: service.version,
    title: service.title,
  });
}

export const Validation = Workbench;
