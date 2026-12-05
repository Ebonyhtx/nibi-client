import type { E2EReportReaderPort } from "./contract.js";

export function formatReportViewerLink(
  reader: E2EReportReaderPort,
  summaryJsonPath: string,
): string {
  reader.readSummary(summaryJsonPath);
  return reader.createViewerUrl({ summaryJsonPath });
}
