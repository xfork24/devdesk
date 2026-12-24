import { createContext, useContext } from "react";
import type { Request, Row } from "../../sdk/rpc-types";
import type { ServiceUi } from "../service-view-data";
import type { Problem } from "./draft";

export type FieldHint = NonNullable<ServiceUi["fields"]>[string];

/** What every field of one form shares. */
export type FormContext = {
  /** The whole input schema, which `$ref`s point into. */
  root: Row;
  request: Request;
  /** `project_id`, `service` and `version` of the service called. */
  scope: Row;
  /** The active domain's epoch, for fields that list installed packages. */
  epoch?: number;
  hints: Record<string, FieldHint>;
  problems: Problem[];
  disabled: boolean;
};

export const FormProvider = createContext<FormContext | null>(null);

export function useForm(): FormContext {
  const context = useContext(FormProvider);
  if (!context) throw new Error("字段须在服务表单中使用");
  return context;
}

export type FieldProps = {
  /** Where the value is in the input, with list positions. */
  path: string;
  /** The same place without list positions, as `ui.fields` names it. */
  hintPath: string;
  schema: Row;
  value: unknown;
  required: boolean;
  label: string;
  onChange: (value: unknown) => void;
};

/** A description short enough to be a label is one; a longer one explains it. */
const LABEL_LENGTH = 24;

export function labelOf(key: string, schema: Row, hint?: FieldHint): string {
  const description: string | undefined = schema.description;
  return (
    hint?.label ??
    schema.title ??
    (description && description.length <= LABEL_LENGTH ? description : key)
  );
}
