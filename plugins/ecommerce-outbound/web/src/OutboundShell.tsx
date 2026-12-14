import { useState, type ReactNode } from "react";
import { PackageCheck, Settings2 } from "lucide-react";
import {
  ActionButton,
  ActionForm,
  ActionInput,
  DomainLayout,
  ProjectSelector,
  useDomain,
} from "@devdesk/web-sdk";
import { CONTRIBUTIONS, errorMessage } from "./types";
import { workbenchTab, workbenchTabs } from "./workbench-navigation";

const navItems = [
  [CONTRIBUTIONS.fulfillment, "履约工作台", PackageCheck],
  [CONTRIBUTIONS.settings, "履约设置", Settings2],
] as const;

function CreateShopAction({ onClose }: { onClose?: () => void }) {
  const { epoch, project, request } = useDomain();
  const [open, setOpen] = useState(!!onClose);
  const [title, setTitle] = useState("");
  const [reflect, setReflect] = useState(false);
  const [adopt, setAdopt] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");

  async function submit() {
    const trimmed = title.trim();
    if (!trimmed) {
      setError("请输入店铺项目名称");
      return;
    }
    setBusy(true);
    setError("");
    try {
      const created = await request("domain.project.create", {
        epoch,
        command_id: crypto.randomUUID(),
        title: trimmed,
        rsi: {
          provide: true,
          receive: true,
          auto_reflect: reflect,
          auto_adopt: adopt,
        },
      });
      setTitle("");
      setReflect(false);
      setAdopt(false);
      setOpen(false);
      onClose?.();
      if (typeof created?.id === "string") {
        project.select(created.id);
      }
    } catch (failure) {
      setError(errorMessage(failure));
    } finally {
      setBusy(false);
    }
  }

  if (!open) {
    return (
      <ActionButton type="button" onClick={() => setOpen(true)}>
        新建店铺项目
      </ActionButton>
    );
  }

  return (
    <ActionForm
      className="eo-project-create"
      onSubmit={(event) => {
        event.preventDefault();
        void submit();
      }}
    >
      <ActionInput
        aria-label="店铺项目名称"
        placeholder="例如：华东旗舰店"
        value={title}
        onChange={(event) => setTitle(event.target.value)}
        disabled={busy}
      />
      <label>
        <input
          type="checkbox"
          checked={reflect}
          onChange={(e) => setReflect(e.target.checked)}
        />
        个人策略默认在匹配失败时反思
      </label>
      <label>
        <input
          type="checkbox"
          checked={adopt}
          onChange={(e) => setAdopt(e.target.checked)}
        />
        个人方法默认在独立验收后采用
      </label>
      <div className="eo-actions">
        <ActionButton className="primary" type="submit" disabled={busy}>
          创建
        </ActionButton>
        <ActionButton
          type="button"
          disabled={busy}
          onClick={() => {
            setOpen(false);
            onClose?.();
            setError("");
          }}
        >
          取消
        </ActionButton>
      </div>
      {error && (
        <span className="error" role="alert">
          {error}
        </span>
      )}
    </ActionForm>
  );
}

export function OutboundShell({
  active,
  title,
  subtitle,
  children,
}: {
  active: string;
  title?: string;
  subtitle?: string;
  children: ReactNode;
}) {
  const { navigate, project, route } = useDomain();
  const [creating, setCreating] = useState(false);
  const goToTab = (tab: string) =>
    navigate({ view: CONTRIBUTIONS.workbench, params: { tab } });
  const onWorkbenchTab = (tab: string) =>
    active === CONTRIBUTIONS.workbench &&
    workbenchTab(route.params.tab) === tab;
  const navigation = (
    <>
      <ProjectSelector create={<CreateShopAction />} />
      <nav aria-label="电商出库导航">
        {navItems.map(([view, label, Icon]) => (
          <ActionButton
            key={view}
            type="button"
            className="nav"
            aria-current={active === view ? "page" : undefined}
            onClick={() => navigate({ view })}
          >
            <Icon size={18} aria-hidden="true" />
            {label}
          </ActionButton>
        ))}
      </nav>
      <nav aria-label="工作台导航">
        {workbenchTabs.map(([tab, label, Icon]) => (
          <ActionButton
            key={tab}
            type="button"
            className="nav"
            aria-current={onWorkbenchTab(tab) ? "page" : undefined}
            onClick={() => goToTab(tab)}
          >
            <Icon size={18} aria-hidden="true" />
            {label}
          </ActionButton>
        ))}
      </nav>
    </>
  );

  return (
    <DomainLayout
      navigation={navigation}
      sidebar={{
        groups: [
          {
            label: "电商出库导航",
            items: navItems.map(([id, label]) => ({
              id,
              label,
              icon:
                id === CONTRIBUTIONS.fulfillment ? "fulfillment" : "settings",
              current: active === id,
            })),
          },
          {
            label: "工作台导航",
            items: workbenchTabs.map(([id, label, , icon]) => ({
              id,
              label,
              icon,
              current: onWorkbenchTab(id),
            })),
          },
        ],
        onSelect: (id) => {
          if (navItems.some(([view]) => view === id)) navigate({ view: id });
          else if (workbenchTabs.some(([tab]) => tab === id)) goToTab(id);
        },
        project: {
          create: { label: "新建店铺项目", onClick: () => setCreating(true) },
        },
      }}
    >
      <main className="eo-page">
        {title && (
          <header className="eo-header">
            <div>
              <h1>{title}</h1>
              {subtitle && <p className="eo-subtitle">{subtitle}</p>}
            </div>
          </header>
        )}
        {creating && (
          <section className="eo-banner" aria-label="新建店铺项目">
            <h2>新建店铺项目</h2>
            <CreateShopAction onClose={() => setCreating(false)} />
          </section>
        )}
        {!project.id && active === CONTRIBUTIONS.fulfillment ? (
          <section className="eo-banner" aria-label="创建店铺项目引导">
            <h2>尚未选择店铺项目</h2>
            <p className="eo-empty">
              电商出库按店铺隔离项目，仅凭店铺标题即可创建。请在左侧新建或选择店铺项目开始履约。
            </p>
            {!creating && <CreateShopAction />}
          </section>
        ) : (
          children
        )}
      </main>
    </DomainLayout>
  );
}
