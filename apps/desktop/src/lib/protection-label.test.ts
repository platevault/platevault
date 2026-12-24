// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only
// @vitest-environment node

import { describe, it, expect } from 'vitest';
import { isProtectedLevel, protectionLabel } from './protection-label';

describe('protectionLabel (issue #801)', () => {
  it('labels the known levels', () => {
    expect(protectionLabel('protected')).toBe('Protected');
    expect(protectionLabel('unprotected')).toBe('Unprotected');
  });

  // The regression #801 filed: cleanup tables printed `c.protection` raw.
  it.each(['normal', 'NOT_PROTECTED', '', 'wat'])(
    'collapses unrecognized %j to Unprotected, mirroring parse_level',
    (raw) => {
      expect(protectionLabel(raw)).toBe('Unprotected');
    },
  );

  it('isProtectedLevel matches only the exact protected value', () => {
    expect(isProtectedLevel('protected')).toBe(true);
    expect(isProtectedLevel('unprotected')).toBe(false);
    expect(isProtectedLevel(null)).toBe(false);
    expect(isProtectedLevel(undefined)).toBe(false);
  });
});
