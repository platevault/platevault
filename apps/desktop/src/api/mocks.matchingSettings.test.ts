// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only
// @vitest-environment node

import { describe, expect, it } from 'vitest';
import { mockInvoke } from './mocks';

type Settings = {
  revision: number;
  sibling: { coverageMinPercent: number; centerSeparationMaxPercent: number };
  fixedRules: Record<string, number>;
};

describe('matching_settings mocks', () => {
  it('seeds backend defaults', async () => {
    const s = (await mockInvoke('matching_settings_get')) as Settings;
    expect(s.sibling.coverageMinPercent).toBeGreaterThanOrEqual(80);
    expect(s.sibling.centerSeparationMaxPercent).toBeLessThanOrEqual(15);
    expect(Object.values(s.fixedRules)).toEqual([5, 10, 10, 1, 2]);
  });

  it('validates with backend limits', async () => {
    const patch = {
      sibling: { coverageMinPercent: 70 },
      sameSession: { rotationMaxDeg: 2.5 },
    };
    const v = (await mockInvoke('matching_settings_validate', {
      request: { baseRevision: 1, patch },
    })) as { valid: boolean; issues: { code: string; severity: string }[] };
    expect(v.valid).toBe(false);
    expect(v.issues.map((i) => i.code)).toContain('settings.out_of_bounds');
    expect(v.issues.map((i) => i.code)).toContain(
      'settings.warning.risky_value',
    );
  });

  it('update stores accepted values and bumps revision', async () => {
    const before = (await mockInvoke('matching_settings_get')) as Settings;
    await mockInvoke('matching_settings_update', {
      request: {
        expectedRevision: before.revision,
        patch: { sibling: { coverageMinPercent: 85 } },
      },
    });
    const after = (await mockInvoke('matching_settings_get')) as Settings;
    expect(after.sibling.coverageMinPercent).toBe(85);
    expect(after.revision).toBe(before.revision + 1);
    await expect(
      mockInvoke('matching_settings_update', {
        request: {
          expectedRevision: after.revision,
          patch: { sibling: { coverageMinPercent: 10 } },
        },
      }),
    ).rejects.toThrow();
  });

  it('compares the thermal gap in stored millidegrees', async () => {
    const validate = async (moderateDeg: number, severeDeg: number) =>
      (await mockInvoke('matching_settings_validate', {
        request: {
          baseRevision: 1,
          patch: { darkThermal: { moderateDeg, severeDeg } },
        },
      })) as { valid: boolean; issues: { code: string }[] };
    const ok = await validate(0.189, 0.689);
    expect(ok.issues.map((i) => i.code)).not.toContain(
      'settings.dark_thermal_gap',
    );
    expect(ok.valid).toBe(true);
    const bad = await validate(0.189, 0.688);
    expect(bad.issues.map((i) => i.code)).toContain(
      'settings.dark_thermal_gap',
    );
    expect(bad.valid).toBe(false);
  });
});
