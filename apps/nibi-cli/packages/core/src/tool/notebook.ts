// ============================================================
// Jupyter notebook helpers
// ============================================================
// 与 Rust 内核 `kernel/crates/tools/src/notebook.rs` 是同一套解析、模型视图与渲染规则，
// Read 的 .ipynb 分支与 NotebookEdit 共用。改任一侧的规则都要同步另一侧。

import type {
  CellOutput,
  ModelImageContentBlock,
  ModelMessageContent,
  ModelTextContentBlock,
  NotebookCell,
} from "@nibi/contracts";

export const NOTEBOOK_BAD_JSON_MESSAGE = "Notebook is not valid JSON.";
export const NOTEBOOK_INVALID_MESSAGE =
  'Notebook file is not a valid Jupyter notebook (top-level "cells" must be an array of cell objects, each with a string or string-array "source").';

/** 单元格输出合计超过这么多字节时整体换成提示。 */
const OUTPUTS_LIMIT = 10_000;
/** 单段输出文本的截断长度（与 Bash 的模型可见内联上限同一个值）。 */
const OUTPUT_TEXT_LIMIT = 30_000;
const IMAGE_MEDIA_TYPES = ["image/png", "image/jpeg"] as const;

export type NotebookRawCell = Record<string, unknown>;

export type NotebookParseResult =
  | { ok: true; notebook: Record<string, unknown>; cells: NotebookRawCell[] }
  | { ok: false; message: string };

const utf8Encoder = new TextEncoder();

/** 与 Rust 的 `env_path::extension(&path) != ".ipynb"` 一致：按扩展名原样比较，区分大小写。 */
export function isNotebookPath(filePath: string): boolean {
  return filePath.endsWith(".ipynb");
}

function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

/** 解析并校验：顶层 `cells` 是对象数组，每个 `source` 是字符串或字符串数组。 */
export function parseNotebook(text: string): NotebookParseResult {
  let value: unknown;
  try {
    value = JSON.parse(text);
  } catch {
    return { ok: false, message: NOTEBOOK_BAD_JSON_MESSAGE };
  }
  if (!isRecord(value) || !Array.isArray(value.cells)) {
    return { ok: false, message: NOTEBOOK_INVALID_MESSAGE };
  }
  for (const cell of value.cells) {
    if (!isRecord(cell) || !isCellSource(cell.source)) {
      return { ok: false, message: NOTEBOOK_INVALID_MESSAGE };
    }
  }
  // 返回的 cells 必须就是 notebook.cells 本身：NotebookEdit 的增删要反映到序列化结果里。
  return { ok: true, notebook: value, cells: value.cells as NotebookRawCell[] };
}

function isCellSource(source: unknown): boolean {
  if (typeof source === "string") return true;
  return Array.isArray(source) && source.every((part) => typeof part === "string");
}

export function notebookLanguage(notebook: Record<string, unknown>): string {
  const metadata = isRecord(notebook.metadata) ? notebook.metadata : undefined;
  const languageInfo = metadata && isRecord(metadata.language_info) ? metadata.language_info : undefined;
  const name = languageInfo?.name;
  return typeof name === "string" ? name : "python";
}

/** `source` 是数组时拼接。 */
export function cellSource(cell: NotebookRawCell): string {
  const source = cell.source;
  if (typeof source === "string") return source;
  if (Array.isArray(source)) {
    return source
      .filter((part): part is string => typeof part === "string")
      .join("");
  }
  return "";
}

function joinedText(value: unknown): string {
  let raw: string;
  if (Array.isArray(value)) {
    raw = value
      .filter((part): part is string => typeof part === "string")
      .join("");
  } else if (typeof value === "string") {
    raw = value;
  } else {
    return "";
  }
  // 超长时保留前 N 个字符并注明截掉的行数。
  if (raw.length <= OUTPUT_TEXT_LIMIT) return raw;
  const points = Array.from(raw);
  if (points.length <= OUTPUT_TEXT_LIMIT) return raw;
  const head = points.slice(0, OUTPUT_TEXT_LIMIT).join("");
  const rest = raw.slice(head.length);
  const lines = (rest.match(/\n/g) ?? []).length + 1;
  return `${head}\n\n... [${lines} lines truncated] ...`;
}

function imageOf(data: unknown): CellOutput["image"] | undefined {
  if (!isRecord(data)) return undefined;
  for (const mediaType of IMAGE_MEDIA_TYPES) {
    const raw = data[mediaType];
    if (typeof raw !== "string") continue;
    return { imageData: raw.replace(/\s/gu, ""), mediaType };
  }
  return undefined;
}

function outputView(raw: unknown): CellOutput | undefined {
  if (!isRecord(raw)) return undefined;
  const type = typeof raw.output_type === "string" ? raw.output_type : "";
  switch (type) {
    case "stream":
      return { type, text: joinedText(raw.text) };
    case "execute_result":
    case "display_data": {
      const image = imageOf(raw.data);
      const data = isRecord(raw.data) ? raw.data : undefined;
      return {
        type,
        text: joinedText(data?.["text/plain"]),
        ...(image ? { image } : {}),
      };
    }
    case "error": {
      const name = typeof raw.ename === "string" ? raw.ename : "";
      const value = typeof raw.evalue === "string" ? raw.evalue : "";
      const trace = Array.isArray(raw.traceback)
        ? raw.traceback.filter((line): line is string => typeof line === "string")
        : [];
      return { type, text: joinedText(`${name}: ${value}\n${trace.join("\n")}`) };
    }
    default:
      return undefined;
  }
}

function cellView(cell: NotebookRawCell, index: number, language: string): NotebookCell {
  const kind = typeof cell.cell_type === "string" ? cell.cell_type : "";
  const view: NotebookCell = {
    cellType: kind,
    cellId: typeof cell.id === "string" ? cell.id : `cell-${index}`,
    source: cellSource(cell),
  };
  const executionCount = cell.execution_count;
  if (kind === "code" && isNonZeroNumber(executionCount)) {
    view.executionCount = executionCount;
  }
  if (kind === "code") {
    view.language = language;
  }
  if (kind === "code" && Array.isArray(cell.outputs) && cell.outputs.length > 0) {
    const mapped = cell.outputs
      .map(outputView)
      .filter((output): output is CellOutput => output !== undefined);
    const size = mapped.reduce(
      (total, output) =>
        total +
        utf8ByteLength(output.text) +
        (output.image ? utf8ByteLength(output.image.imageData) : 0),
      0,
    );
    view.outputs =
      size > OUTPUTS_LIMIT
        ? [
            {
              type: "stream",
              text: `Outputs are too large to include. Use Bash with: cat <notebook_path> | jq '.cells[${index}].outputs'`,
            },
          ]
        : mapped;
  }
  return view;
}

function isNonZeroNumber(value: unknown): value is number {
  return typeof value === "number" && Number.isFinite(value) && value !== 0;
}

function utf8ByteLength(text: string): number {
  return utf8Encoder.encode(text).length;
}

/** 全部单元格的模型视图；它的 JSON 也是 readFileState 里记的内容。 */
export function notebookCells(notebook: Record<string, unknown>): NotebookCell[] {
  const language = notebookLanguage(notebook);
  if (!Array.isArray(notebook.cells)) return [];
  return notebook.cells.map((cell, index) =>
    isRecord(cell) ? cellView(cell, index, language) : cellView({}, index, language),
  );
}

type NotebookContentBlock = ModelTextContentBlock | ModelImageContentBlock;

/** 给模型看的内容块：相邻的文本块用换行合并，输出里的图片原样内联。 */
export function renderNotebookCells(cells: readonly NotebookCell[]): ModelMessageContent {
  const blocks: NotebookContentBlock[] = [];
  const pushText = (text: string) => {
    const last = blocks[blocks.length - 1];
    if (last && last.type === "text") {
      blocks[blocks.length - 1] = { type: "text", text: `${last.text}\n${text}` };
      return;
    }
    blocks.push({ type: "text", text });
  };

  for (const cell of cells) {
    const kind = cell.cellType;
    let tags = "";
    if (kind !== "code") tags += `<cell_type>${kind}</cell_type>`;
    const language = cell.language ?? "python";
    if (kind === "code" && language !== "python") {
      tags += `<language>${language}</language>`;
    }
    pushText(`<cell id="${cell.cellId}">${tags}${cell.source}</cell id="${cell.cellId}">`);
    for (const output of cell.outputs ?? []) {
      if (output.text) pushText(`\n${output.text}`);
      if (output.image) {
        const { mediaType, imageData } = output.image;
        blocks.push({
          type: "image",
          mediaType,
          dataUrl: `data:${mediaType};base64,${imageData}`,
          source: {
            id: "read-notebook",
            kind: "inline",
            mimeType: mediaType,
            placeholder: "Notebook output",
            sizeBytes: utf8ByteLength(imageData),
          },
        });
      }
    }
  }

  // 没有图片时只有一个文本块，直接给字符串（与文本 Read 的模型内容同形）。
  if (blocks.length === 0) return "";
  if (blocks.length === 1 && blocks[0]?.type === "text") return blocks[0].text;
  return blocks;
}

/** `cell-N` 形式的 ID 对应的下标。 */
export function indexFromCellId(id: string): number | undefined {
  if (!id.startsWith("cell-")) return undefined;
  const digits = id.slice("cell-".length);
  if (digits.length === 0 || !/^\d+$/u.test(digits)) return undefined;
  const index = Number(digits);
  return Number.isSafeInteger(index) ? index : undefined;
}

/** 按单元格 ID 找；找不到再按 `cell-N` 解析。 */
export function findCellIndex(cells: readonly NotebookRawCell[], id: string): number | undefined {
  const byId = cells.findIndex((cell) => cell.id === id);
  if (byId >= 0) return byId;
  return indexFromCellId(id);
}

/** nbformat ≥ 4.5 的单元格带 ID。 */
export function notebookHasCellIds(notebook: Record<string, unknown>): boolean {
  const major = wholeNumber(notebook.nbformat);
  const minor = wholeNumber(notebook.nbformat_minor);
  return major > 4 || (major === 4 && minor >= 5);
}

function wholeNumber(value: unknown): number {
  return typeof value === "number" && Number.isInteger(value) && value >= 0 ? value : 0;
}

/** `JSON.stringify(notebook, null, 1)`，与 Rust 的 1 空格缩进逐字节一致。 */
export function serializeNotebook(notebook: Record<string, unknown>): string {
  return JSON.stringify(notebook, null, 1);
}
