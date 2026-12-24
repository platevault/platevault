// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only
// @vitest-environment node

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
  extractScaleTables,
  extractTokenNames,
  findUndefinedTokenRefs,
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

  it('reads the runtime scale tables from the CSS, text rem rounded at the 14px root', () => {
    const tokensCss = `
      :root { --pv-row-height: 32px; }
      .density-compact { --pv-row-height: 24px; }
      .density-spacious { --pv-row-height: 40px; }
    `;
    const foundationCss = `
      :root { --pv-sp-0: 2px; --pv-sp-1: 4px; --pv-text-xs: 0.7857rem; --pv-text-base: 1rem; }
      [data-theme="x"] { --pv-sp-9: 99px; }
    `;

    expect(extractScaleTables(tokensCss, foundationCss)).toEqual({
      spacing: { '--pv-sp-0': 2, '--pv-sp-1': 4 },
      text: { '--pv-text-xs': 11, '--pv-text-base': 14 },
      rowHeight: { comfortable: 32, compact: 24, spacious: 40 },
    });
  });

  it.each([
    [
      'a spacing token in rem',
      ':root { --pv-sp-0: 2px; --pv-sp-7: 3rem; }',
      '--pv-sp-7',
    ],
    [
      'a text token in px',
      ':root { --pv-sp-0: 2px; --pv-text-xs: 11px; }',
      '--pv-text-xs',
    ],
    [
      'a spacing token that is an alias',
      ':root { --pv-sp-0: 2px; --pv-sp-1: var(--pv-sp-0); }',
      '--pv-sp-1',
    ],
  ])(
    'rejects %s instead of leaving it out of the scale table',
    (_name, foundationCss, token) => {
      const tokensCss = `
      :root { --pv-row-height: 32px; }
      .density-compact { --pv-row-height: 24px; }
      .density-spacious { --pv-row-height: 40px; }
    `;

      expect(() => extractScaleTables(tokensCss, foundationCss)).toThrow(token);
    },
  );

  it('lists the tokens an HTML document uses that no source defines', () => {
    const html =
      '<p style="color: var(--pv-ink); fill: var(--pv-probe-missing)">';

    expect(findUndefinedTokenRefs(html, ['pv-ink', 'pv-accent'])).toEqual([
      '--pv-probe-missing',
    ]);
  });
});
