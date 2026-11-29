import { useState, type ReactNode } from "react";
import {
  ActionButton,
  ActionForm,
  ActionInput,
  CoreLinks,
  DomainLayout,
  ProjectSelector,
  useDomain,
} from "@devdesk/web-sdk";
import { CONTRIBUTIONS, errorMessage } from "./types";

const navItems: readonly [string, string][] = [
  [CONTRIBUTIONS.orders, "订单与出库队列"],
  [CONTRIBUTIONS.fulfillment, "履约工作台"],
  [CONTRIBUTIONS.settings, "出库设置"],
];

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
      <ActionButton type="submit" disabled={busy}>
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
  title: string;
  subtitle: string;
  children: ReactNode;
}) {
  const { navigate, project } = useDomain();
  const navigation = (
    <>
      <ProjectSelector create={<CreateShopAction />} />
      <nav className="eo-nav" aria-label="电商出库导航">
        {navItems.map(([view, label]) => (
          <ActionButton
            key={view}
            type="button"
            className={
              active === view ? "eo-nav-item eo-nav-item-active" : "eo-nav-item"
            }
            aria-current={active === view ? "page" : undefined}
            onClick={() => navigate({ view })}
          >
            {label}
          </ActionButton>
        ))}
      </nav>
      <CoreLinks />
    </>
  );

  return (
    <DomainLayout navigation={navigation}>
      <main className="eo-page">
        <header className="eo-header">
          <div>
            <h1>{title}</h1>
            <p className="eo-subtitle">{subtitle}</p>
          </div>
        </header>
        {!project.id && active !== CONTRIBUTIONS.settings ? (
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
