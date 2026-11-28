import { type Row } from "@devdesk/web-sdk";

export function experienceKey(entry: Row) {
  return `${entry.project_id}:${entry.snapshot_id}`;
}
