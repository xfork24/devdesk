import { displayText } from "../sdk/display-text";
import { useContext, type ReactNode } from "react";
import { DomainProvider } from "../sdk/context";
import { ActionButton } from "../sdk/ActionFeedback";
import { PermissionTargetBinding } from "./PermissionTargetBinding";
import { useGroupTab } from "./configuration-state";
import { type Request, type Row } from "../sdk/rpc-types";

import {
  configurationTabs,
  L1Catalog,
  Integrations,
  PermissionResources,
  ResourceEditor,
  StandardManager,
  WorkflowManager,
  type ConfigurationGroup,
} from "./configuration-page-chunks";

type Props = {
  headingActions?: ReactNode;
  request: Request;
  project?: Row;
  installations: Row[];
  refresh: () => Promise<void>;
};
export function ConfigurationPage({
  group,
  headingActions,
  ...props
}: Props & { group: ConfigurationGroup }) {
  const tabs = configurationTabs[group];
  const [tab, choose] = useGroupTab(
    group,
    tabs.map(([id]) => id),
  );
  const domain = useContext(DomainProvider);
  return (
    <>
      <section className="panel">
        <div className="panel-heading">
          <h2>
            {displayText(group === "processes" ? "流程与规范" : "基础组件")}
          </h2>
          {headingActions}
          {domain?.isolated && (
            <ActionButton
              onClick={() =>
                domain.navigate({
                  view: "core",
                  params: {
                    config_tab: tab,
                    ...(group === "processes" ? { tab: "workflows" } : {}),
                  },
                })
              }
            >
              管理全局配置
            </ActionButton>
          )}
        </div>
        <div
          className="configuration-tabs"
          role="tablist"
          aria-label="配置类别"
        >
          {tabs.map(([id, name]) => (
            <ActionButton
              key={id}
              role="tab"
              aria-selected={tab === id}
              onClick={() => {
                choose(id);
                if (id !== "workflow") {
                  const params = new URLSearchParams(location.search);
                  params.delete("workflow_id");
                  history.replaceState(null, "", `?${params}`);
                }
              }}
            >
              {displayText(name)}
            </ActionButton>
          ))}
        </div>
      </section>
      {tab === "l1" ? (
        <L1Catalog
          key={props.project?.id}
          request={props.request}
          project={props.project}
        />
      ) : tab === "workflow" ? (
        <WorkflowManager
          key={`workflow:${props.project?.id}`}
          request={props.request}
          project={props.project}
          refresh={props.refresh}
        />
      ) : tab === "standard" ? (
        <StandardManager request={props.request} project={props.project} />
      ) : tab === "permission" ? (
        <>
          <PermissionResources
            request={props.request}
            projectId={props.project?.id}
            refresh={props.refresh}
          />
        </>
      ) : ["model", "harness", "sandbox", "spec", "delivery_type"].includes(
          tab,
        ) ? (
        <ResourceEditor
          key={`${tab}:${props.project?.id}`}
          kind={tab}
          request={props.request}
          project={props.project}
          installations={props.installations}
          revision={0}
          detailFooter={
            tab === "harness" || tab === "sandbox"
              ? (record) =>
                  record ? (
                    <PermissionTargetBinding
                      request={props.request}
                      projectId={props.project?.id}
                      kind={tab}
                      targetRef={record.id}
                    />
                  ) : (
                    <p className="muted">
                      保存此组件后，可为确切修订绑定 Permission。
                    </p>
                  )
              : undefined
          }
        />
      ) : (
        <Integrations
          key={`${tab}:${props.project?.id}`}
          request={props.request}
          project={props.project}
          installations={props.installations}
          kind={tab}
          contentOnly
        />
      )}
    </>
  );
}
