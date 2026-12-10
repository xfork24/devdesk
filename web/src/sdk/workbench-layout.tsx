import {
  createContext,
  useId,
  useLayoutEffect,
  useMemo,
  useContext,
  useRef,
  useState,
  useSyncExternalStore,
  type CSSProperties,
  type ReactNode,
} from "react";
import { createPortal } from "react-dom";
import { Layers3 } from "lucide-react";
import { version } from "../../package.json";
import { DomainProvider } from "./context";
import { SandboxNavigation } from "./domain-sidebar";
import type { DomainSidebar } from "./sidebar-model";

const ExtensionLayout = createContext<{
  outlet: HTMLElement | null;
  setMounted: (mounted: boolean) => void;
} | null>(null);

const minSidebarWidth = 230;
const defaultSidebarWidth = 260;
const maxSidebarWidth = 440;

function sidebarWidthLimit() {
  return Math.max(
    minSidebarWidth,
    Math.min(maxSidebarWidth, Math.floor(window.innerWidth / 2)),
  );
}

function subscribeToViewport(onResize: () => void) {
  window.addEventListener("resize", onResize);
  return () => window.removeEventListener("resize", onResize);
}

export function WorkbenchLayout({
  navigation,
  fallbackNavigation,
  children,
  overlay,
}: {
  navigation: ReactNode | ((outlet: ReactNode) => ReactNode);
  /** The core's own links; shown only while no domain page is mounted. */
  fallbackNavigation?: ReactNode;
  children: ReactNode;
  overlay?: ReactNode;
}) {
  const [outlet, setOutlet] = useState<HTMLDivElement | null>(null);
  const [mounted, setMounted] = useState(false);
  const extension = useMemo(() => ({ outlet, setMounted }), [outlet]);
  const sidebarId = useId();
  const [preferredWidth, setPreferredWidth] = useState(defaultSidebarWidth);
  const widthLimit = useSyncExternalStore(
    subscribeToViewport,
    sidebarWidthLimit,
    () => maxSidebarWidth,
  );
  const sidebarWidth = Math.min(preferredWidth, widthLimit);
  const drag = useRef<{ x: number; width: number } | null>(null);
  const resizeSidebar = (width: number) =>
    setPreferredWidth(Math.max(minSidebarWidth, Math.min(width, widthLimit)));
  const extensionOutlet = (
    <div ref={setOutlet} className="extension-navigation" />
  );

  return (
    <div
      className="app"
      style={{ "--sidebar-width": `${sidebarWidth}px` } as CSSProperties}
    >
      <aside className="sidebar" id={sidebarId}>
        <div className="brand">
          <Layers3 size={26} />
          <strong>DevDesk</strong>
          <small className="muted">v{version}</small>
        </div>
        {typeof navigation === "function"
          ? navigation(extensionOutlet)
          : navigation}
        {!mounted && fallbackNavigation}
        {typeof navigation !== "function" && extensionOutlet}
      </aside>
      <div
        className="sidebar-resizer"
        role="separator"
        tabIndex={0}
        aria-label="调整侧栏宽度"
        aria-controls={sidebarId}
        aria-orientation="vertical"
        aria-valuemin={minSidebarWidth}
        aria-valuemax={widthLimit}
        aria-valuenow={sidebarWidth}
        aria-valuetext={`${sidebarWidth} 像素`}
        onPointerDown={(event) => {
          if (!event.isPrimary || event.button !== 0) return;
          drag.current = { x: event.clientX, width: sidebarWidth };
          event.currentTarget.setPointerCapture(event.pointerId);
        }}
        onPointerMove={(event) => {
          if (
            !drag.current ||
            !event.currentTarget.hasPointerCapture(event.pointerId)
          )
            return;
          resizeSidebar(drag.current.width + event.clientX - drag.current.x);
        }}
        onLostPointerCapture={() => {
          drag.current = null;
        }}
        onKeyDown={(event) => {
          switch (event.key) {
            case "ArrowLeft":
              resizeSidebar(sidebarWidth - 16);
              break;
            case "ArrowRight":
              resizeSidebar(sidebarWidth + 16);
              break;
            case "Home":
              resizeSidebar(minSidebarWidth);
              break;
            case "End":
              resizeSidebar(widthLimit);
              break;
            default:
              return;
          }
          event.preventDefault();
        }}
      />
      <div className="main">
        <ExtensionLayout.Provider value={extension}>
          {children}
        </ExtensionLayout.Provider>
      </div>
      {overlay}
    </div>
  );
}

export function DomainLayout({
  navigation,
  sidebar,
  children,
  overlay,
}: {
  navigation: ReactNode;
  sidebar?: DomainSidebar;
  children: ReactNode;
  overlay?: ReactNode;
}) {
  const bridge = useContext(DomainProvider)?.sidebar;
  return (
    <>
      {bridge && sidebar ? (
        <SandboxNavigation bridge={bridge} sidebar={sidebar} />
      ) : (
        <ExtensionNavigation>{navigation}</ExtensionNavigation>
      )}
      {children}
      {overlay}
    </>
  );
}

export function ExtensionNavigation({ children }: { children: ReactNode }) {
  const extension = useContext(ExtensionLayout);
  const outlet = extension?.outlet;
  const setMounted = extension?.setMounted;
  useLayoutEffect(() => {
    if (!outlet || !setMounted) return;
    setMounted(true);
    return () => setMounted(false);
  }, [outlet, setMounted]);
  if (
    !extension &&
    document.documentElement.hasAttribute("data-domain-sandbox")
  ) {
    return <div className="domain-content-navigation">{children}</div>;
  }
  return outlet && createPortal(children, outlet);
}
