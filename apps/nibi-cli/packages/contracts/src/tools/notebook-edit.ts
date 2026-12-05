// ============================================================
// NotebookEdit Tool - Jupyter Notebook Cell Editing
// ============================================================
// 与 Rust 内核 `kernel/crates/tools/src/notebook_edit.rs` 和
// `kernel/prompts/tools/NotebookEdit.json` 是同一份契约：替换、插入或删除一个单元格。
// 入参名、枚举与必填项改动任一侧都要同步另一侧（kernel-contract/tool-parity.json）。

import { z } from "zod";
import { toToolJsonSchema } from "./json-schema.js";
import { ToolExecutionTelemetrySchema } from "./performance.js";
import type { DiffHunk } from "./write.js";

// -----------------------------------------------
// Input Schema
// -----------------------------------------------

export const NotebookEditInputSchema = z.object({
  /**
   * The absolute path to the Jupyter notebook file to edit (must be absolute, not relative)
   */
  notebook_path: z
    .string()
    .describe(
      "The absolute path to the Jupyter notebook file to edit (must be absolute, not relative)",
    ),
  /**
   * The ID of the cell to edit. When inserting a new cell, the new cell will be inserted
   * after the cell with this ID, or at the beginning if not specified.
   */
  cell_id: z.string().optional().describe(
    "The ID of the cell to edit. When inserting a new cell, the new cell will be inserted after the cell with this ID, or at the beginning if not specified.",
  ),
  /**
   * The new source for the cell
   */
  new_source: z.string().describe("The new source for the cell"),
  /**
   * The type of the cell (code or markdown). If not specified, it defaults to the current cell
   * type. If using edit_mode=insert, this is required.
   */
  cell_type: z.enum(["code", "markdown"]).optional().describe(
    "The type of the cell (code or markdown). If not specified, it defaults to the current cell type. If using edit_mode=insert, this is required.",
  ),
  /**
   * The type of edit to make (replace, insert, delete). Defaults to replace.
   */
  edit_mode: z.enum(["replace", "insert", "delete"]).optional().describe(
    "The type of edit to make (replace, insert, delete). Defaults to replace.",
  ),
});

export type NotebookEditInput = z.infer<typeof NotebookEditInputSchema>;

export const NotebookEditInputJsonSchema = toToolJsonSchema(NotebookEditInputSchema);

export const NOTEBOOK_EDIT_PROVIDER_DESCRIPTION = [
  "Replaces, inserts, or deletes a single cell in a Jupyter notebook (.ipynb file).",
  "",
  "Usage:",
  "- You must use the Read tool on the notebook in this conversation before editing — this tool will fail otherwise.",
  "- `notebook_path` must be an absolute path.",
  '- `cell_id` is the `id` attribute shown in the Read tool\'s `<cell id="...">` output. It is required for `replace` and `delete`.',
  "- `edit_mode` defaults to `replace`. Use `insert` to add a new cell after the cell with the given `cell_id` (or at the beginning of the notebook if `cell_id` is omitted) — `cell_type` is required when inserting. Use `delete` to remove the cell.",
].join("\n");

// -----------------------------------------------
// Output Types
// -----------------------------------------------

export type NotebookEditMode = "replace" | "insert" | "delete";

export interface NotebookEditOutput {
  /**
   * The notebook path exactly as the caller passed it.
   */
  notebookPath: string;
  /**
   * The edit that was applied: replace, insert or delete.
   */
  editMode: NotebookEditMode;
  /**
   * The cell that was edited or inserted. Notebooks older than nbformat 4.5 carry no cell
   * IDs, so this is `null` for them.
   */
  cellId: string | null;
  /**
   * The new source of the cell (empty for `delete`).
   */
  newSource: string;
  /**
   * Diff patch of the notebook file showing the change.
   */
  structuredPatch: DiffHunk[];
}

export const NotebookEditModeSchema = z.enum(["replace", "insert", "delete"]);

export const NotebookEditOutputSchema = z
  .object({
    notebookPath: z.string(),
    editMode: NotebookEditModeSchema,
    cellId: z.string().nullable(),
    newSource: z.string(),
    structuredPatch: z.array(
      z
        .object({
          oldStart: z.number().int(),
          oldLines: z.number().int(),
          newStart: z.number().int(),
          newLines: z.number().int(),
          lines: z.array(z.string()),
        })
        .strict(),
    ),
    perf: ToolExecutionTelemetrySchema.optional(),
  })
  .strict();

export const NotebookEditOutputJsonSchema = toToolJsonSchema(NotebookEditOutputSchema);

// -----------------------------------------------
// NotebookEdit Errors
// -----------------------------------------------

export const NotebookEditErrorCode = {
  NOT_NOTEBOOK: 1,
  INSERT_TYPE_REQUIRED: 2,
  FILE_NOT_READ: 3,
  FILE_NOT_EXIST: 4,
  STALE_FILE: 5,
  INVALID_NOTEBOOK: 6,
  CELL_ID_REQUIRED: 7,
  CELL_NOT_FOUND: 8,
  INDEX_OUT_OF_RANGE: 9,
  TOO_LARGE: 10,
  INVALID_PATH: 11,
} as const;

export type NotebookEditErrorCode =
  (typeof NotebookEditErrorCode)[keyof typeof NotebookEditErrorCode];
