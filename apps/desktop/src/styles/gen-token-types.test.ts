// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

/**
 * gen-token-types.test.ts — behaviour of `scripts/gen-token-types.mjs`.
 *
 * The committed `tokens.d.ts` is checked by `task check-generated`, which
 * regenerates it with `pnpm tokens:types` and fails on any diff. This test does
 * not read the committed file. It runs the generator's own functions on a tiny
 * synthetic input and snapshots the rendered output.
 *
 * The input pins what the extractor got for free while it scanned emitted CSS,
 * and which becomes an assumption the moment anyone enumerates the token tree
 * instead:
 * - a token declared only in a non-default theme block (`--pv-dark-only`)
 *   appears in the union, because resolving the default theme alone would ship
 *   the token in the CSS and leave it out of the type;
 * - tokens with uppercase or underscore (`--pv-legacyName`, `--pv-snake_case`)
 *   appear, because a narrower `[a-z0-9-]` class fails open;
 * - a token declared in two blocks and in two sources appears once, in sorted
 *   order.
 */

import { describe, expect, it } from 'vitest';
import {
  extractTokenNames,
  renderTokenTypesDts,
} from '../../scripts/gen-token-types.mjs';

describe('gen-token-types', () => {
  it('renders a sorted, deduped union from synthetic CSS sources', async () => {
    const tokensCss = `
      :root { --pv-shared: #000; --pv-legacyName: 1px; --pv-snake_case: 2px; }
      :root,
      [data-theme="warm-slate"] { --pv-shared: #000; }
      [data-theme="observatory-cool"] { --pv-shared: #fff; --pv-dark-only: #123456; }
    `;
    const foundationCss = ':root { --pv-shared: #000; --pv-space-1: 4px; }';

    const names = extractTokenNames([tokensCss, foundationCss]);

    await expect(renderTokenTypesDts(names)).toMatchFileSnapshot(
      './__snapshots__/gen-token-types.synthetic.txt',
    );
  });
});
