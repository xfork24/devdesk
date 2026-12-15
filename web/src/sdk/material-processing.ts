/** Public material.process v4 inputs. The Host resolves all command references. */
import type { MaterialRef } from "./materials";

export type MaterialCapabilities = {
  material_version: number;
  report_versions?: number[];
  operations?: string[];
  calibration_version?: string;
};
type Point = [number, number];
type Quad = [Point, Point, Point, Point];
type Rect = [number, number, number, number];
type Region = { key: string; rect: Rect };
export type LayoutRequest = {
  ocr_command?: string;
  frame?: number;
  rotation?: 0 | 90 | 180 | 270;
  quad?: Quad;
  aliases?: Record<string, string>;
  templates: Array<{
    id: string;
    anchors?: string[];
    exclude?: string[];
    mode?: "page" | "frame" | "horizontal";
    reference?: Rect;
    aspect?: [number, number];
    regions: Region[];
  }>;
};
export type LayoutResult = {
  matched: boolean;
  issue?: string;
  template?: string;
  sha256: string;
  image: { frame: number; size: Point; orientation: number };
  rotation: number;
  matches: Array<{ id: string; missing: string[]; excluded: string[] }>;
  quad?: Quad;
  to_oriented?: number[];
  regions: Array<Region & { quad: Quad }>;
};
export type CalibrationSelection = {
  version: string;
  language: string;
  script: string;
  fields: Record<string, string>;
};
type Field = {
  key: string;
  type?: "text" | "number" | "integer" | "date";
  label?: string;
};
export type ExtractionRequest =
  | { layout_command: string; ocr_command: string; fields: Field[] }
  | {
      fields?: Field[];
      table?: { columns: Field[]; continue_rows?: boolean };
      delimiter?: "spaces" | "," | "|" | ";" | "\t";
      sheet?: string;
      page?: number;
      limit?: number;
      offset?: number;
      size?: number;
      ocr_command?: string;
      scans?: Array<{
        page: number;
        render_command: string;
        ocr_command: string;
      }>;
    };
export type FieldCandidate = {
  type: NonNullable<Field["type"]>;
  raw: string | number | null | boolean;
  value: string | number | null;
  issue?: string;
  confidence?: number | null;
  confidence_source?: string;
  calibrated_confidence?: number | null;
  calibration_status?: "calibrated" | "unavailable";
  disagreement?: boolean;
  source: {
    sheet?: string;
    cell?: string;
    row?: number;
    column?: number;
    part?: string;
    node?: number;
    line?: number;
    page?: number;
    frame?: number;
    rect?: Rect;
    quad?: Quad;
    template?: string;
    ocr_command?: string;
    layout_command?: string;
    render_command?: string;
    request_id?: string;
    provider?: string;
    model?: string;
    revision?: string | number;
  };
};
export type ExtractionResult = {
  sha256: string;
  fields: Record<string, FieldCandidate>;
  rows?: Array<{ id: number; cells: Record<string, FieldCandidate> }>;
  row_count?: number;
  partial: boolean;
  needs_review: boolean;
  next_offset?: number | null;
  next_page?: number | null;
  issues: Array<{ key?: string; row?: number; page?: number; reason: string }>;
};
export type MaterialProcessingRequest = {
  project_id: string;
  command_id: string;
  materials: MaterialRef[];
} & (
  | { operation: "layout"; document: LayoutRequest }
  | { operation: "extract"; document: ExtractionRequest }
  | {
      operation: "recognize";
      regions?: Region[];
      ocr?: { profile: string; policy_revision: string };
      calibration?: CalibrationSelection;
    }
  | {
      operation: "preview" | "render";
      expected_projection?: string;
      day: string;
      plan: Record<string, unknown>;
    }
  | { operation: "ocr_options" | "document_capabilities" }
);
