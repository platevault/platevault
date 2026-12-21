// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

/**
 * CodSpeed benchmarks for the path helpers (`path.ts`) and the value
 * formatters (`format.ts`) that every list row calls. The inputs are fixed
 * values built before any benchmark runs, so each timed callback only calls
 * the function it names.
 */

import { bench, describe } from 'vitest';
import {
  formatBinning,
  formatBytes,
  formatExposureSeconds,
  formatGain,
  formatIntegration,
  formatTempC,
} from './format';
import {
  basename,
  nativeWithSlashes,
  parentSegment,
  resolveRevealPath,
  wireBasename,
} from './path';

const posixRoot = '/mnt/astro/2026/';
const windowsRoot = 'D:\\Astro\\Captures\\';
const relativePaths = Array.from(
  { length: 500 },
  (_, index) =>
    `NGC 7000/2026-10-${String(1 + (index % 28)).padStart(2, '0')}/Ha/Light_${index}_300s.fits`,
);
const posixPaths = relativePaths.map((path) => `${posixRoot}${path}`);
const windowsPaths = relativePaths.map(
  (path) => `${windowsRoot}${path.replaceAll('/', '\\')}`,
);

const FORMATTED = 1000;
const byteSizes = Array.from(
  { length: FORMATTED },
  (_, index) => index * 7_654_321,
);
const integrationSeconds = Array.from(
  { length: FORMATTED },
  (_, index) => index * 97,
);
const exposures = Array.from(
  { length: FORMATTED },
  (_, index) => 300 + index / 7,
);
const temperatures = Array.from(
  { length: FORMATTED },
  (_, index) => -10 - index / 300,
);
const gains = Array.from(
  { length: FORMATTED },
  (_, index) => 100 + (index % 50),
);
const binnings = Array.from({ length: FORMATTED }, (_, index) =>
  index % 2 === 0 ? '1x1' : '2x2',
);

describe('path helpers', () => {
  bench('resolveRevealPath, posix root, 500 paths', () => {
    for (const path of relativePaths) resolveRevealPath(posixRoot, path);
  });

  bench('resolveRevealPath, windows root, 500 paths', () => {
    for (const path of relativePaths) resolveRevealPath(windowsRoot, path);
  });

  bench('basename and parentSegment, posix, 500 paths', () => {
    for (const path of posixPaths) {
      basename(path);
      parentSegment(path);
    }
  });

  bench('basename and parentSegment, windows, 500 paths', () => {
    for (const path of windowsPaths) {
      basename(path);
      parentSegment(path);
    }
  });

  bench('wireBasename and nativeWithSlashes, 500 paths', () => {
    for (let index = 0; index < relativePaths.length; index += 1) {
      wireBasename(relativePaths[index]);
      nativeWithSlashes(windowsPaths[index]);
    }
  });
});

describe('value formatters', () => {
  bench('formatBytes, 1000 sizes', () => {
    for (const size of byteSizes) formatBytes(size);
  });

  bench('formatIntegration, 1000 durations', () => {
    for (const seconds of integrationSeconds) formatIntegration(seconds);
  });

  bench('capture detail formatters, 1000 frames', () => {
    for (let index = 0; index < FORMATTED; index += 1) {
      formatExposureSeconds(exposures[index]);
      formatTempC(temperatures[index]);
      formatGain(gains[index]);
      formatBinning(binnings[index]);
    }
  });
});
