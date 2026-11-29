import { AppRoot } from "./src/App";
import { useDomain } from "@devdesk/web-sdk";

export function BranchQueue() {
  return <AppRoot domain={useDomain()} initialTab="overview" />;
}

export function DeliveryWorkbench() {
  return <AppRoot domain={useDomain()} initialTab="execution" />;
}

export function EngineeringSettings() {
  return <AppRoot domain={useDomain()} initialTab="settings" />;
}
