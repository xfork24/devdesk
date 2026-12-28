import {
  Component,
  Suspense,
  useState,
  type ComponentType,
  type ReactNode,
} from "react";
import { pageExport, pageLoadProblem } from "./web-target";
import { createRoot } from "react-dom/client";
import { DomainProvider } from "../sdk/context";
import { connectSandbox, type SandboxState } from "../sdk/sandbox-runtime";
import "./style.css";

type Boot = { token: string; entry: string; exportName: string };
const data = document.getElementById("domain-sandbox-data");
const element = document.getElementById("root");
if (!data?.textContent || !element) throw new Error("领域页面缺少启动信息");
const { token, entry, exportName } = JSON.parse(data.textContent) as Boot;
const root = createRoot(element);

// The module needs nothing from the shell's start message, so it loads beside the
// handshake instead of after it.
const loading = import(/* @vite-ignore */ entry);
loading.catch(() => {}); // Reported to the shell once it has started the page.

class SandboxBoundary extends Component<
  { children: ReactNode; port: MessagePort },
  { failed: boolean }
> {
  state = { failed: false };
  static getDerivedStateFromError() {
    return { failed: true };
  }
  componentDidCatch(error: unknown) {
    this.props.port.postMessage({ type: "page-error", reason: String(error) });
  }
  render() {
    return this.state.failed ? (
      <p role="alert">领域页面无法载入。</p>
    ) : (
      this.props.children
    );
  }
}

function start(event: MessageEvent) {
  if (
    event.source !== window.parent ||
    event.origin !== location.origin ||
    event.data?.type !== "devdesk-domain-init" ||
    event.data.token !== token ||
    event.ports.length !== 1
  )
    return;
  window.removeEventListener("message", start);
  const port = event.ports[0];
  const initial = event.data.state as SandboxState;
  let update: (state: SandboxState) => void = (state) => {
    current = state;
  };
  let current = initial;
  const bus = connectSandbox(port, initial, (state) => update(state));

  function SandboxPage({ Page }: { Page: ComponentType }) {
    const [state, setState] = useState(current);
    update = setState;
    return (
      <DomainProvider.Provider value={bus.context(state)}>
        <SandboxBoundary port={port}>
          <Suspense fallback={<p role="status">正在载入领域页面…</p>}>
            <Page />
          </Suspense>
        </SandboxBoundary>
      </DomainProvider.Provider>
    );
  }

  void loading
    .then((module) => {
      const Page = pageExport(module, exportName);
      root.render(<SandboxPage Page={Page as ComponentType} />);
      port.postMessage({ type: "ready" });
    })
    .catch((error: unknown) =>
      port.postMessage({ type: "page-error", reason: pageLoadProblem(error) }),
    );
}

window.addEventListener("message", start);
window.parent.postMessage(
  { type: "devdesk-domain-ready", token },
  location.origin,
);
