import {
  History,
  Library,
  MessagesSquare,
  Settings,
  UsersRound,
  Workflow,
} from "lucide-react";

export const workbenchTabs = [
  ["discussion", "角色讨论", MessagesSquare, "discussion"],
  ["workflows", "流程与规范", Workflow, "workflow"],
  ["actors", "角色与代理", UsersRound, "actors"],
  ["components", "基础组件", Library, "library"],
  ["history", "历史记录", History, "history"],
  ["settings", "设置", Settings, "settings"],
] as const;

export function workbenchTab(value: string | undefined) {
  return workbenchTabs.find(([tab]) => tab === value)?.[0] ?? "discussion";
}
