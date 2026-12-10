import { useLayoutEffect, useRef } from "react";
import { Plus } from "lucide-react";
import { ActionButton } from "./ActionFeedback";
import { useDomain } from "./context";
import { ProjectSelectorField } from "./slots";
import { useProjectDirectory } from "./use-project-directory";
import {
  sidebarIcons,
  type DomainSidebar,
  type SidebarAction,
  type SidebarBridge,
  type SidebarMenu,
} from "./sidebar-model";

export function SandboxNavigation({
  bridge,
  sidebar,
}: {
  bridge: SidebarBridge;
  sidebar: DomainSidebar;
}) {
  return sidebar.project ? (
    <SandboxProjectNavigation bridge={bridge} sidebar={sidebar} />
  ) : (
    <PublishNavigation bridge={bridge} sidebar={sidebar} />
  );
}

function SandboxProjectNavigation({
  bridge,
  sidebar,
}: {
  bridge: SidebarBridge;
  sidebar: DomainSidebar;
}) {
  const { project } = useDomain();
  const options = useProjectDirectory();
  return (
    <PublishNavigation
      bridge={bridge}
      sidebar={sidebar}
      project={{
        current: project.id,
        options,
        create: sidebar.project?.create?.label,
      }}
    />
  );
}

function PublishNavigation({
  bridge,
  sidebar,
  project,
}: {
  bridge: SidebarBridge;
  sidebar: DomainSidebar;
  project?: SidebarMenu["project"];
}) {
  const domain = useDomain();
  const action = useRef<(action: SidebarAction) => void>(() => {});
  useLayoutEffect(() => {
    action.current = (action) => {
      if (action.kind === "item") sidebar.onSelect(action.id);
      else if (action.kind === "project")
        (sidebar.project?.onSelect ?? domain.project.select)(action.id);
      else sidebar.project?.create?.onClick();
    };
  }, [domain.project.select, sidebar]);
  useLayoutEffect(() => {
    const stop = bridge.listen((value) => action.current(value));
    return () => {
      stop();
      bridge.publish(null);
    };
  }, [bridge]);
  const data = JSON.stringify({ groups: sidebar.groups, project });
  useLayoutEffect(() => {
    bridge.publish(JSON.parse(data) as SidebarMenu);
  }, [bridge, data]);
  return null;
}

export function SidebarControls({
  menu,
  onAction,
}: {
  menu: SidebarMenu;
  onAction: (action: SidebarAction) => void;
}) {
  const { project } = menu;
  return (
    <>
      {project && (
        <ProjectSelectorField
          current={project.current}
          projects={project.options}
          onSelect={(id) => onAction({ kind: "project", id })}
          create={
            project.create && (
              <ActionButton
                aria-label={project.create}
                title={project.create}
                onClick={() => onAction({ kind: "create" })}
              >
                <Plus size={16} aria-hidden="true" />
              </ActionButton>
            )
          }
        />
      )}
      {menu.groups.map((group) => (
        <nav key={group.label} aria-label={group.label}>
          {group.items.map(({ id, label, icon, current }) => {
            const Icon = icon && sidebarIcons[icon];
            return (
              <ActionButton
                key={id}
                className={current ? "nav active" : "nav"}
                aria-current={current ? "page" : undefined}
                onClick={() => onAction({ kind: "item", id })}
              >
                {Icon && <Icon size={18} aria-hidden="true" />}
                {label}
              </ActionButton>
            );
          })}
        </nav>
      ))}
    </>
  );
}
