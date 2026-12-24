// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only
// @vitest-environment node

import { describe, it, expect } from 'vitest';
import { calibrationFileFilters } from './picker';

describe('calibrationFileFilters', () => {
  // The server accepts `['*']` only in the row marked allFiles, whatever its
  // translated name (D-004-1, FR-012).
  it('marks the wildcard row as the All files row and no other', () => {
    const filters = calibrationFileFilters();
    const marked = filters.filter((f) => f.allFiles === true);
    expect(marked).toHaveLength(1);
    expect(marked[0].extensions).toEqual(['*']);
    for (const f of filters.filter((f) => f.allFiles !== true)) {
      expect(f.extensions).not.toContain('*');
    }
  });
});
