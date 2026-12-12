// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

/**
 * LibraryCriteria — Settings → Target Planner "Planning criteria" section.
 *
 * Edits the library default planning criteria (altitude, darkness, Moon
 * avoidance per band, minimum time) through the plan-criteria IPC
 * (`planningLibraryCriteria` / `planningSaveLibraryCriteria` /
 * `planningResetLibraryCriteria`, contract plan-criteria-ipc.md). Each field
 * saves on blur or Enter; the whole value is sent with the revision read, so a
 * concurrent edit surfaces as a Conflict and reloads the stored value.
 */

import { useCallback, useEffect, useRef, useState } from 'react';
import { commands } from '@/bindings/library-index';
import type {
  Darkness,
  LibraryPlanCriteria,
  PlanCriteriaValues,
} from '@/bindings/library-index';
import { unwrap } from '@/api/ipc';
import { errMessage } from '@/lib/errors';
import { m } from '@/lib/i18n';
import { selectBase } from '@/styles/select.css';
import { BANDS, type Band } from '@/shared/planner/moon-avoidance';
import {
  DISTANCE_MAX,
  DISTANCE_MIN,
  WIDTH_MAX,
  WIDTH_MIN,
} from '@/shared/planner/guidance-settings';
import {
  SettingsSection,
  SettingsRow,
  RestoreDefaultsBtn,
} from './SettingsKit';

const DARKNESS: readonly Darkness[] = ['civil', 'nautical', 'astronomical'];
const DARKNESS_LABEL: Record<Darkness, () => string> = {
  civil: () => m.settings_criteria_darkness_civil(),
  nautical: () => m.settings_criteria_darkness_nautical(),
  astronomical: () => m.settings_criteria_darkness_astronomical(),
};

type NumKey = 'minAltitudeDeg' | 'minDurationMinutes';
const NUM_BOUNDS: Record<NumKey, { lo: number; hi: number; int: boolean }> = {
  minAltitudeDeg: { lo: 0, hi: 89.99, int: false },
  minDurationMinutes: { lo: 1, hi: 1440, int: true },
};

export function LibraryCriteria() {
  const [stored, setStored] = useState<LibraryPlanCriteria | null>(null);
  const [error, setError] = useState<string | null>(null);
  // Per-field text drafts, keyed `minAltitudeDeg`, `moon:L:distanceDeg`, ...
  const [drafts, setDrafts] = useState<Record<string, string>>({});

  // Latest stored value + a queue so edits apply one after another, each
  // against the revision the previous one returned.
  const storedRef = useRef<LibraryPlanCriteria | null>(null);
  const queue = useRef<Promise<unknown>>(Promise.resolve());
  const applyStored = (v: LibraryPlanCriteria) => {
    storedRef.current = v;
    setStored(v);
  };

  const load = useCallback(async (keepError = false) => {
    try {
      applyStored(unwrap(await commands.planningLibraryCriteria()));
      if (!keepError) setError(null);
    } catch (e) {
      setError(errMessage(e));
    }
  }, []);

  const enqueue = <T,>(job: () => Promise<T>): Promise<T> => {
    const run = queue.current.then(job, job);
    queue.current = run.catch(() => undefined);
    return run;
  };

  useEffect(() => {
    void load();
  }, [load]);

  // With `only`, clear the draft just when it still holds the submitted text,
  // so a slow save never erases newer typing.
  const clearDraft = (key: string, only?: string) =>
    setDrafts((prev) => {
      if (only !== undefined && prev[key] !== only) return prev;
      const next = { ...prev };
      delete next[key];
      return next;
    });

  function save(
    mutate: (c: PlanCriteriaValues) => PlanCriteriaValues,
    draftKey?: string,
    submitted?: string,
  ) {
    return enqueue(async () => {
      const cur = storedRef.current;
      if (cur === null) return;
      const next = mutate(cur.criteria);
      if (JSON.stringify(next) === JSON.stringify(cur.criteria)) {
        if (draftKey) clearDraft(draftKey, submitted);
        return;
      }
      try {
        applyStored(
          unwrap(
            await commands.planningSaveLibraryCriteria(next, cur.revision),
          ),
        );
        setError(null);
      } catch (e) {
        setError(errMessage(e));
        await load(true);
      }
      if (draftKey) clearDraft(draftKey, submitted);
    });
  }

  function restore() {
    // Drafts present at the click; typing after it survives the reset.
    const before = drafts;
    return enqueue(async () => {
      const cur = storedRef.current;
      if (cur === null) return;
      try {
        applyStored(
          unwrap(await commands.planningResetLibraryCriteria(cur.revision)),
        );
        setError(null);
      } catch (e) {
        setError(errMessage(e));
        await load(true);
        throw e;
      }
      setDrafts((prev) =>
        Object.fromEntries(
          Object.entries(prev).filter(([k, v]) => before[k] !== v),
        ),
      );
    });
  }

  if (stored === null) {
    return error ? (
      <div data-testid="library-criteria">
        <SettingsSection title={m.settings_criteria_title()}>
          <div role="alert">{error}</div>
        </SettingsSection>
      </div>
    ) : null;
  }
  const c = stored.criteria;

  function numberField(key: NumKey, label: string) {
    const { lo, hi, int } = NUM_BOUNDS[key];
    const value = key in drafts ? drafts[key] : String(c[key]);
    const commit = (raw: string) => {
      const n = Number(raw);
      if (raw.trim() === '' || !Number.isFinite(n)) {
        clearDraft(key);
        return;
      }
      // The model accepts any altitude in [0, 90): only 90 and above clamp.
      const clamped =
        key === 'minAltitudeDeg'
          ? n >= 90
            ? hi
            : Math.max(lo, n)
          : Math.max(lo, Math.min(hi, int ? Math.round(n) : n));
      void save((cur) => ({ ...cur, [key]: clamped }), key, raw);
    };
    return (
      <input
        type="number"
        className="pv-input pv-input--sm pv-settings__num-input"
        value={value}
        min={lo}
        max={hi}
        step={1}
        aria-label={label}
        data-testid={`criteria-${key}`}
        onChange={(e) => setDrafts((p) => ({ ...p, [key]: e.target.value }))}
        onBlur={(e) => commit(e.target.value)}
        onKeyDown={(e) => {
          if (e.key === 'Enter') commit((e.target as HTMLInputElement).value);
        }}
      />
    );
  }

  function moonField(band: Band, field: 'distanceDeg' | 'widthDays') {
    const key = `moon:${band}:${field}`;
    const [lo, hi] =
      field === 'distanceDeg'
        ? [DISTANCE_MIN, DISTANCE_MAX]
        : [WIDTH_MIN, WIDTH_MAX];
    const value = key in drafts ? drafts[key] : String(c.moon[band][field]);
    const commit = (raw: string) => {
      const n = Number(raw);
      if (raw.trim() === '' || !Number.isFinite(n)) {
        clearDraft(key);
        return;
      }
      const clamped = Math.max(lo, Math.min(hi, n));
      void save(
        (cur) => ({
          ...cur,
          moon: {
            ...cur.moon,
            [band]: { ...cur.moon[band], [field]: clamped },
          },
        }),
        key,
        raw,
      );
    };
    return (
      <input
        type="number"
        className="pv-input pv-input--sm pv-settings__num-input"
        value={value}
        min={lo}
        max={hi}
        step={field === 'distanceDeg' ? 1 : 0.5}
        aria-label={
          field === 'distanceDeg'
            ? m.settings_planner_moon_avoidance_distance_aria({ band })
            : m.settings_planner_moon_avoidance_width_aria({ band })
        }
        data-testid={`criteria-moon-${field}-${band}`}
        onChange={(e) => setDrafts((p) => ({ ...p, [key]: e.target.value }))}
        onBlur={(e) => commit(e.target.value)}
        onKeyDown={(e) => {
          if (e.key === 'Enter') commit((e.target as HTMLInputElement).value);
        }}
      />
    );
  }

  return (
    <div data-testid="library-criteria">
      <SettingsSection
        title={m.settings_criteria_title()}
        action={
          <RestoreDefaultsBtn
            onRestore={restore}
            scopeLabel={m.settings_criteria_restore_scope()}
          />
        }
      >
        {error ? <div role="alert">{error}</div> : null}
        <SettingsRow label={m.settings_criteria_altitude_label()}>
          {numberField('minAltitudeDeg', m.settings_criteria_altitude_label())}
        </SettingsRow>
        <SettingsRow label={m.settings_criteria_darkness_label()}>
          <select
            className={selectBase}
            value={c.darkness}
            aria-label={m.settings_criteria_darkness_label()}
            data-testid="criteria-darkness"
            onChange={(e) => {
              const darkness = e.target.value as Darkness;
              void save((cur) => ({ ...cur, darkness }));
            }}
          >
            {DARKNESS.map((d) => (
              <option key={d} value={d}>
                {DARKNESS_LABEL[d]()}
              </option>
            ))}
          </select>
        </SettingsRow>
        <SettingsRow label={m.settings_criteria_min_time_label()}>
          {numberField(
            'minDurationMinutes',
            m.settings_criteria_min_time_label(),
          )}
        </SettingsRow>
        <SettingsRow label={m.settings_planner_moon_avoidance_title()}>
          <span className="pv-settings__unit-label">
            {m.settings_planner_moon_avoidance_distance_col()} ·{' '}
            {m.settings_planner_moon_avoidance_width_col()}
          </span>
        </SettingsRow>
        {BANDS.map((band) => (
          <SettingsRow key={band} label={band}>
            {moonField(band, 'distanceDeg')}
            {moonField(band, 'widthDays')}
          </SettingsRow>
        ))}
      </SettingsSection>
    </div>
  );
}
