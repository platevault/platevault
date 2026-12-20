// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

import { readFileSync } from 'node:fs';
import { resolve } from 'node:path';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { THEMES, resolveTheme } from '@/data/theme';
import { resolveSplashTheme } from './theme';

function mockOsDark(dark: boolean) {
  vi.stubGlobal(
    'matchMedia',
    vi.fn(() => ({ matches: dark })),
  );
}

afterEach(() => {
  localStorage.clear();
  vi.unstubAllGlobals();
});

describe('resolveSplashTheme', () => {
  it.each(THEMES.map((t) => t.id))('uses the persisted theme %s', (id) => {
    localStorage.setItem('pv.theme', id);
    expect(resolveSplashTheme()).toBe(id);
  });

  it.each([true, false])(
    'matches the app for system/unset, OS dark=%s',
    (dark) => {
      mockOsDark(dark);
      expect(resolveSplashTheme()).toBe(resolveTheme('system'));
      localStorage.setItem('pv.theme', 'system');
      expect(resolveSplashTheme()).toBe(resolveTheme('system'));
    },
  );

  it('ignores an unknown stored value', () => {
    mockOsDark(true);
    localStorage.setItem('pv.theme', 'nonsense');
    expect(resolveSplashTheme()).toBe('observatory-cool');
  });
});

describe('splash.html colours', () => {
  const html = readFileSync(resolve(__dirname, '../../splash.html'), 'utf8');

  it('has no hex or rgb()/rgba() literals', () => {
    expect(html.match(/#[0-9a-fA-F]{3,8}\b|rgba?\(/g)).toBeNull();
  });

  it('references theme tokens', () => {
    expect(html).toContain('var(--pv-ink)');
    expect(html).toContain('var(--pv-accent)');
  });

  it('every var(--pv-*) it uses is defined by tokens.css in each theme', () => {
    const css = readFileSync(
      resolve(__dirname, '../styles/tokens.css'),
      'utf8',
    );
    const used = new Set(html.match(/--pv-[a-z0-9-]+/g));
    for (const name of used) expect(css).toContain(`${name}:`);
  });
});
