import { useState, type ReactNode } from "react";
import { ListOrdered, PackageCheck, Settings2 } from "lucide-react";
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
  [CONTRIBUTIONS.orders, "订单与出库队列", ListOrdered],
  [CONTRIBUTIONS.fulfillment, "履约工作台", PackageCheck],
  [CONTRIBUTIONS.settings, "出库设置", Settings2],
] as const;

function CreateShopAction() {
  const { epoch, project, request } = useDomain();
  const [open, setOpen] = useState(false);
  const [title, setTitle] = useState("");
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
      });
      setTitle("");
      setOpen(false);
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
      <div className="eo-actions">
        <ActionButton className="primary" type="submit" disabled={busy}>
          创建
        </ActionButton>
        <ActionButton
          type="button"
          disabled={busy}
          onClick={() => {
            setOpen(false);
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
            aria-current={
              active === CONTRIBUTIONS.workbench &&
              workbenchTab(route.params.tab) === tab
                ? "page"
                : undefined
            }
            onClick={() =>
              navigate({ view: CONTRIBUTIONS.workbench, params: { tab } })
            }
          >
            <Icon size={18} aria-hidden="true" />
            {label}
          </ActionButton>
        ))}
      </nav>
    </>
  );

  return (
    <DomainLayout navigation={navigation}>
      <main className="eo-page">
        {title && (
          <header className="eo-header">
            <div>
              <h1>{title}</h1>
              {subtitle && <p className="eo-subtitle">{subtitle}</p>}
            </div>
          </header>
        )}
        {!project.id &&
        (active === CONTRIBUTIONS.orders ||
          active === CONTRIBUTIONS.fulfillment) ? (
          <section className="eo-banner" aria-label="创建店铺项目引导">
            <h2>尚未选择店铺项目</h2>
            <p className="eo-empty">
              电商出库按店铺隔离项目，仅凭店铺标题即可创建。请在左侧新建或选择店铺项目开始履约。
            </p>
            <CreateShopAction />
          </section>
        ) : (
          children
        )}
      </main>
    </DomainLayout>
  );
}
