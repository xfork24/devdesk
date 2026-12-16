import { type Request, type Row } from "@devdesk/web-sdk";
import { WorkflowMaterials as Materials } from "@devdesk/web-kit";
import {
  materialDirectoryTitle,
  materialWorkflow,
} from "./workflow-material-data";

const labels = {
  title: materialDirectoryTitle,
  showOwner: (row: Row) => materialWorkflow(row) === "Task",
};
export function WorkflowMaterials(props: {
  projectId: string;
  ownerId: string;
  request: Request;
  target?: Row;
  documents?: Row[];
}) {
  return <Materials {...props} labels={labels} />;
}
