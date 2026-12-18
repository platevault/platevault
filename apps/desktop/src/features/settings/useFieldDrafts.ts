// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

/**
 * Per-field text drafts with an edit counter per field.
 *
 * An async save or restore records the counters when it starts (`mark` /
 * `markAll`) and, when its reply lands, drops only the drafts whose counter
 * did not move. Typing after the request started always survives, even when
 * it ends on the same text as before.
 */

import { useRef, useState } from 'react';

export function useFieldDrafts() {
  const [drafts, setDrafts] = useState<Record<string, string>>({});
  const edits = useRef<Record<string, number>>({});

  const drop = (keys: (k: string) => boolean) =>
    setDrafts((prev) => {
      const next = { ...prev };
      for (const k of Object.keys(prev)) if (keys(k)) delete next[k];
      return next;
    });

  return {
    drafts,
    /** Record one user edit of `key`. */
    edit(key: string, raw: string) {
      edits.current[key] = (edits.current[key] ?? 0) + 1;
      setDrafts((prev) => ({ ...prev, [key]: raw }));
    },
    /** The edit counter of `key`, taken when a request starts. */
    mark: (key: string) => edits.current[key] ?? 0,
    /** Every field's edit counter, taken when a request starts. */
    markAll: () => ({ ...edits.current }),
    /** Drop `key`'s draft now. */
    clear: (key: string) => drop((k) => k === key),
    /** Drop `key`'s draft unless it was edited after `mark`. */
    clearIfUnedited(key: string, mark: number) {
      if ((edits.current[key] ?? 0) === mark) drop((k) => k === key);
    },
    /** Drop every draft not edited after `marks`. */
    clearAllUnedited(marks: Record<string, number>) {
      const edited = new Set(
        Object.keys(edits.current).filter(
          (k) => (edits.current[k] ?? 0) !== (marks[k] ?? 0),
        ),
      );
      drop((k) => !edited.has(k));
    },
  };
}
