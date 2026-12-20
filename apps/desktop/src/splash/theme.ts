// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only
//
// Boot-time theme resolution for the splash window. Deliberately NOT an
// import of '@/data/theme': that module pulls in React, preferences and the
// i18n catalogue, which the splash must not load. It reads the same
// synchronous boot cache (`pv.theme`) the app's initAppearance() reads.
// theme.test.ts asserts this stays in step with resolveTheme().

const THEME_KEY = 'pv.theme';
export const SPLASH_LIGHT_DEFAULT = 'warm-slate';
export const SPLASH_DARK_DEFAULT = 'observatory-cool';

const CONCRETE_THEMES = new Set([
  'warm-clay',
  'warm-slate',
  'observatory-dark',
  'espresso-dark',
  'observatory-cool-light',
  'observatory-cool',
]);

export function resolveSplashTheme(): string {
  let stored: string | null = null;
  try {
    stored = window.localStorage.getItem(THEME_KEY);
  } catch {
    // Storage unavailable: fall through to the OS preference.
  }
  if (stored && CONCRETE_THEMES.has(stored)) return stored;
  const dark = window.matchMedia?.('(prefers-color-scheme: dark)').matches;
  return dark ? SPLASH_DARK_DEFAULT : SPLASH_LIGHT_DEFAULT;
}
