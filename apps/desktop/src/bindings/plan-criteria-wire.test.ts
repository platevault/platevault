// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

/**
 * Contract v3 parity of the generated plan-criteria wire types
 * (`specs/063-clean-rebuild-contract/contracts/plan-criteria-ipc.md`, Types).
 *
 * The assertions are compile-time: `pnpm typecheck` (strict `tsc`) fails when a
 * library-record number accepts `null`, when an override altitude stops
 * accepting `null` (inherit), or when an override Moon band accepts `null`.
 * A clean bindings drift check does not prove this: it only compares the
 * export with itself.
 */

import { describe, expect, it } from 'vitest';

import type {
  LibraryPlanCriteria,
  PlanCriteriaOverride,
  PlanCriteriaValues,
  ProjectPlanCriteria,
} from '@/bindings/library-index';

const curve = { distanceDeg: 110, widthDays: 10 };
const moon = { L: curve, R: curve, G: curve, B: curve, Ha: curve, SII: curve, OIII: curve };
const values: PlanCriteriaValues = {
  minAltitudeDeg: 30,
  darkness: 'astronomical',
  moon,
  minDurationMinutes: 60,
};

// @ts-expect-error A library altitude is a number, never null.
const nullAltitude: PlanCriteriaValues = { ...values, minAltitudeDeg: null };
// @ts-expect-error A library minute count is a number, never null.
const nullMinutes: PlanCriteriaValues = { ...values, minDurationMinutes: null };
// @ts-expect-error A library Moon distance is a number, never null.
const nullDistance: PlanCriteriaValues = { ...values, moon: { ...moon, OIII: { distanceDeg: null, widthDays: 10 } } };
// @ts-expect-error A library Moon width is a number, never null.
const nullWidth: PlanCriteriaValues = { ...values, moon: { ...moon, Ha: { distanceDeg: 60, widthDays: null } } };
// @ts-expect-error The library criteria hold every band.
const missingBand: PlanCriteriaValues = { ...values, moon: { L: curve } };
// @ts-expect-error The library record's criteria are the full set.
const nullRecordAltitude: LibraryPlanCriteria = { criteria: { ...values, minAltitudeDeg: null }, revision: 1 };

const inherit: PlanCriteriaOverride = {
  minAltitudeDeg: null,
  darkness: null,
  moon: {},
  minDurationMinutes: null,
};
const oiiiOnly: PlanCriteriaOverride = { ...inherit, minAltitudeDeg: 45, moon: { OIII: curve } };
// @ts-expect-error An override band is optional but never null.
const nullBand: PlanCriteriaOverride = { ...inherit, moon: { OIII: null } };
// @ts-expect-error An override's moon map is required; `{}` overrides none.
const noMoon: PlanCriteriaOverride = { minAltitudeDeg: null, darkness: null, minDurationMinutes: null };
// @ts-expect-error An override band curve's numbers are never null.
const nullBandNumber: PlanCriteriaOverride = { ...inherit, moon: { Ha: { distanceDeg: null, widthDays: 7 } } };

const effective: ProjectPlanCriteria['effective'] = {
  values,
  sources: {
    minAltitudeDeg: 'project',
    darkness: 'library',
    moon: { L: 'library', R: 'library', G: 'library', B: 'library', Ha: 'library', SII: 'library', OIII: 'library' },
    minDurationMinutes: 'library',
  },
  libraryRevision: 1,
  projectId: null,
  overrideRevision: null,
};
const project: ProjectPlanCriteria = { projectId: 'p', override: oiiiOnly, revision: 1, effective };

describe('plan criteria wire types (contract v3)', () => {
  it('accepts the v3 shapes the assertions above rest on', () => {
    const refused = [nullAltitude, nullMinutes, nullDistance, nullWidth, missingBand, nullRecordAltitude];
    const refusedOverrides = [nullBand, noMoon, nullBandNumber];
    expect(refused).toHaveLength(6);
    expect(refusedOverrides).toHaveLength(3);
    expect(project.override.moon.OIII).toEqual(curve);
    expect(inherit.moon).toEqual({});
  });
});
