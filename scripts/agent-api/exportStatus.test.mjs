// Tests of src/agentApi/exportStatus.ts. Run: node --test scripts/agent-api/
import assert from 'node:assert/strict';
import { test } from 'node:test';

import { reportExportStatus, trackExport } from '../../src/agentApi/exportStatus.ts';

const idle = { status: 'idle', progress: { current: 0, total: 0 }, errorMessage: '' };
const exporting = { status: 'exporting', progress: { current: 3, total: 45 }, destination: '/out', errorMessage: '' };
const success = {
  ...exporting,
  status: 'success',
  progress: { current: 45, total: 45 },
  exportedCount: 45,
  skippedCount: 0,
};

test('a finished export is still reported after the window resets it to idle', () => {
  // Regression: polling every 10 s read {status: "idle", exportedCount: null} after a successful
  // export, because the window resets the state 5 s after the end.
  let last = trackExport(idle, exporting, null, 1);
  assert.equal(last, null);
  last = trackExport(exporting, success, last, 2);
  last = trackExport(success, idle, last, 7);
  const report = reportExportStatus(idle, last);
  assert.equal(report.status, 'success');
  assert.equal(report.exportedCount, 45);
  assert.equal(report.destination, '/out');
  assert.equal(report.finishedAt, 2);
});

test('the live state wins while an export runs, and a new export forgets the old result', () => {
  let last = trackExport(exporting, success, null, 2);
  assert.equal(reportExportStatus(exporting, last).status, 'exporting');
  last = trackExport(idle, exporting, last, 10);
  assert.equal(last, null);
  assert.equal(reportExportStatus(idle, null).status, 'idle');
  assert.equal(reportExportStatus(idle, null).exportedCount, null);
});

test('errors and cancellations are remembered too', () => {
  const failed = { ...exporting, status: 'error', errorMessage: 'disk full' };
  const last = trackExport(exporting, failed, null, 3);
  assert.deepEqual(
    { status: reportExportStatus(idle, last).status, error: reportExportStatus(idle, last).error },
    { status: 'error', error: 'disk full' },
  );
  assert.equal(
    reportExportStatus(idle, trackExport(exporting, { ...exporting, status: 'cancelled' }, null, 4)).status,
    'cancelled',
  );
});
