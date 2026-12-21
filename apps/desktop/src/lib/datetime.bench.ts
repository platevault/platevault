// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

import { bench, describe } from 'vitest';
import { compareDateDesc } from './datetime';

// CodSpeed benchmarks for the date comparator behind newest-first lists.
// The timestamps are built once at module load, outside the measured callbacks.

const timestamps: string[] = Array.from({ length: 5000 }, (_, i) => {
  const day = String(((i * 7) % 28) + 1).padStart(2, '0');
  const hour = String((i * 13) % 24).padStart(2, '0');
  const minute = String((i * 29) % 60).padStart(2, '0');
  return `2026-${String((i % 12) + 1).padStart(2, '0')}-${day}T${hour}:${minute}:00Z`;
});

describe('datetime', () => {
  bench('sort 5,000 timestamps newest first', () => {
    [...timestamps].sort(compareDateDesc);
  });
});
