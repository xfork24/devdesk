import {
  History,
  Library,
  MessagesSquare,
  Settings,
  UsersRound,
  Workflow,
} from "lucide-react";

export const workbenchTabs = [
  ["discussion", "角色讨论", MessagesSquare],
  ["workflows", "流程与规范", Workflow],
  ["actors", "角色与代理", UsersRound],
  ["components", "基础组件", Library],
  ["history", "历史记录", History],
  ["settings", "设置", Settings],
] as const;

export function workbenchTab(value: string | undefined) {
  return workbenchTabs.find(([tab]) => tab === value)?.[0] ?? "discussion";
}
