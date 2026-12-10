import {
  FileText,
  History,
  Layers3,
  LayoutDashboard,
  Library,
  PackageCheck,
  Settings,
  UsersRound,
  Workflow,
} from "lucide-react";

export const sidebarIcons = {
  overview: LayoutDashboard,
  workflow: Workflow,
  projects: Layers3,
  discussion: FileText,
  library: Library,
  history: History,
  settings: Settings,
  fulfillment: PackageCheck,
  actors: UsersRound,
};

type Item = {
  id: string;
  label: string;
  icon?: keyof typeof sidebarIcons;
  current?: boolean;
};
type Group = { label: string; items: readonly Item[] };

export type DomainSidebar = {
  groups: readonly Group[];
  onSelect: (id: string) => void;
  project?: {
    onSelect?: (id: string) => void;
    create?: { label: string; onClick: () => void };
  };
};

export type SidebarMenu = {
  groups: Group[];
  project?: {
    current: string;
    options: { id: string; label: string }[];
    create?: string;
  };
};

export type SidebarAction =
  { kind: "item" | "project"; id: string } | { kind: "create" };

export type SidebarBridge = {
  publish: (menu: SidebarMenu | null) => void;
  listen: (listener: (action: SidebarAction) => void) => () => void;
};

// The parent accepts only bounded data over the bound sandbox port.
export function readSidebarMenu(value: unknown): SidebarMenu | null {
  const menu = value as SidebarMenu | null;
  const safeText = (value: unknown, limit = 160): value is string =>
    typeof value === "string" && value.length <= limit;
  if (
    !Array.isArray(menu?.groups) ||
    menu.groups.length > 8 ||
    !menu.groups.every(
      (group) =>
        safeText(group?.label) &&
        Array.isArray(group.items) &&
        group.items.length <= 24 &&
        group.items.every(
          (item: Item) =>
            safeText(item?.id) &&
            safeText(item.label) &&
            (item.icon === undefined ||
              (safeText(item.icon) &&
                Object.hasOwn(sidebarIcons, item.icon))) &&
            (item.current === undefined || typeof item.current === "boolean"),
        ),
    )
  )
    return null;
  const project = menu.project;
  if (
    project !== undefined &&
    (!safeText(project?.current) ||
      !Array.isArray(project.options) ||
      project.options.length > 100 ||
      !project.options.every(
        (option) => safeText(option?.id) && safeText(option.label, 512),
      ) ||
      (project.create !== undefined && !safeText(project.create)))
  )
    return null;
  return menu;
}
