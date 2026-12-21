// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

import { bench, describe } from 'vitest';
import {
  formatBinning,
  formatBytes,
  formatExposureSeconds,
  formatIntegration,
  formatTempC,
} from './format';

// CodSpeed benchmark for the cell formatters a frame table runs per row. The
// rows are built once at module load, outside the measured callback. The
// length of every formatted cell is kept in `sink`, so the runtime cannot drop
// the work.

interface Row {
  bytes: number;
  integrationSeconds: number;
  exposureSeconds: number;
  tempC: number;
  binning: string;
}

const rows: Row[] = Array.from({ length: 2000 }, (_, i) => ({
  bytes: 1024 * (i + 1) * 997,
  integrationSeconds: 60 * ((i % 400) + 1),
  exposureSeconds: 30 + (i % 10) * 30 + 0.123,
  tempC: -10 + (i % 5) * 0.049,
  binning: i % 3 === 0 ? '2x2' : '1x1',
}));

const sink = { characters: 0 };

describe('format', () => {
  bench('format the cells of 2,000 frame rows', () => {
    let characters = 0;
    for (const row of rows) {
      characters +=
        formatBytes(row.bytes).length +
        formatIntegration(row.integrationSeconds).length +
        formatExposureSeconds(row.exposureSeconds).length +
        formatTempC(row.tempC).length +
        formatBinning(row.binning).length;
    }
    sink.characters += characters;
  });
});
