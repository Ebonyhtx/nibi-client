import type { CreateE2EReportViewerUrlOptions, E2EReportSummary } from "./shared/types.js";

export type { CreateE2EReportViewerUrlOptions, E2EReportSummary };

export interface E2EReportReaderPort {
  readSummary(summaryJsonPath: string): E2EReportSummary;
  createViewerUrl(options: CreateE2EReportViewerUrlOptions): string;
}
