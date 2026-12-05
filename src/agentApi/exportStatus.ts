// Export status for the agent API.
//
// The window resets a finished export to "idle" 5 s after it ends (useProcessStore.setExportState),
// so a client that polls less often would read "idle" for an export that succeeded. The bridge
// remembers the final state of the last export and reports it while the window shows "idle".
//
// Pure module without runtime imports, so it can be tested with `node --test`.

export interface ExportStateLike {
  status: string;
  progress: { current?: number; total?: number };
  destination?: string | null;
  exportedCount?: number;
  skippedCount?: number;
  errorMessage: string;
}

export interface ExportSummary {
  status: string;
  progress: { current?: number; total?: number };
  destination: string | null;
  exportedCount: number | null;
  skippedCount: number | null;
  error: string | null;
}

export interface FinishedExport extends ExportSummary {
  /** Epoch ms when the export reached its final status. */
  finishedAt: number;
}

const FINAL = ['success', 'error', 'cancelled'];

export const summarizeExport = (state: ExportStateLike): ExportSummary => ({
  status: state.status,
  progress: state.progress,
  destination: state.destination ?? null,
  exportedCount: state.exportedCount ?? null,
  skippedCount: state.skippedCount ?? null,
  error: state.errorMessage || null,
});

/** The remembered last export after a store change: set when an export ends, cleared when one starts. */
export function trackExport(
  previous: ExportStateLike,
  next: ExportStateLike,
  last: FinishedExport | null,
  now: number,
): FinishedExport | null {
  if (next.status === previous.status) return last;
  if (next.status === 'exporting') return null;
  if (FINAL.includes(next.status)) return { ...summarizeExport(next), finishedAt: now };
  return last;
}

/** What `GET /v1/export/status` reports: the live state, or the last final state once it was reset. */
export function reportExportStatus(
  current: ExportStateLike,
  last: FinishedExport | null,
): ExportSummary | FinishedExport {
  return current.status === 'idle' && last ? last : summarizeExport(current);
}
