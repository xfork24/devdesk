import { useRef, type ComponentProps } from "react";
import type { DomainPageHost } from "./DomainPageHost";
import { supportedTarget, type DomainView } from "./workbench-domain";

type Page = ComponentProps<typeof DomainPageHost> & { id: string };

const ignore = () => {};

/** The page that stays mounted while a shared page is in front, so that nothing typed
 * into it is lost. It keeps the state it had, and what it still does in the background
 * cannot move the person who has left it. */
function behind(page: Page): Page {
  const { shell } = page;
  return {
    ...page,
    shell: {
      ...shell,
      route: { ...shell.route, push: ignore, replace: ignore },
      navigate: ignore,
      selectProject: ignore,
      openReceiver: ignore,
    },
  };
}

function stillEnabled(page: Page, domains: DomainView[]): boolean {
  const { active, epoch } = page.directory;
  return domains.some(
    (domain) =>
      domain.id === active?.id &&
      domain.epoch === epoch &&
      domain.digest === active.digest,
  );
}

/** The package page to mount: the one in front, or the last one while a shared page
 * covers it. An inline page is let go, because its styles apply to the whole window. */
export function useKeptPackagePage(
  shown: Page | undefined,
  covered: boolean,
  domains: DomainView[],
): { page: Page; hidden: boolean } | undefined {
  const last = useRef<Page | undefined>(undefined);
  const kept = last.current;
  if (shown) {
    last.current =
      supportedTarget(shown.directory)?.isolation === "inline"
        ? undefined
        : behind(shown);
    return { page: shown, hidden: false };
  }
  if (!covered || !kept || !stillEnabled(kept, domains)) {
    last.current = undefined;
    return undefined;
  }
  return { page: kept, hidden: true };
}
