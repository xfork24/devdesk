import {
  createContext,
  useLayoutEffect,
  useMemo,
  useContext,
  useState,
  type ReactNode,
} from "react";
import { createPortal } from "react-dom";
import { Layers3 } from "lucide-react";
import { version } from "../../package.json";

const ExtensionLayout = createContext<{
  outlet: HTMLElement | null;
  setMounted: (mounted: boolean) => void;
} | null>(null);

export function WorkbenchLayout({
  navigation,
  fallbackNavigation,
  children,
  overlay,
}: {
  navigation: ReactNode;
  /** The core's own links; shown only while no domain page is mounted. */
  fallbackNavigation?: ReactNode;
  children: ReactNode;
  overlay?: ReactNode;
}) {
  const [outlet, setOutlet] = useState<HTMLDivElement | null>(null);
  const [mounted, setMounted] = useState(false);
  const extension = useMemo(() => ({ outlet, setMounted }), [outlet]);
  return (
    <div className="app">
      <aside className="sidebar">
        <div className="brand">
          <Layers3 size={26} />
          <strong>DevDesk</strong>
          <small className="muted">v{version}</small>
        </div>
        {navigation}
        {!mounted && fallbackNavigation}
        <div ref={setOutlet} className="extension-navigation" />
      </aside>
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
  children,
  overlay,
}: {
  navigation: ReactNode;
  children: ReactNode;
  overlay?: ReactNode;
}) {
  const extension = useContext(ExtensionLayout);
  const outlet = extension?.outlet;
  const setMounted = extension?.setMounted;
  useLayoutEffect(() => {
    if (!outlet || !setMounted) return;
    setMounted(true);
    return () => setMounted(false);
  }, [outlet, setMounted]);
  return (
    <>
      {outlet && createPortal(navigation, outlet)}
      {children}
      {overlay}
    </>
  );
}
