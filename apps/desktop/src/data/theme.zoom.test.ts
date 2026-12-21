// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

/**
 * theme.zoom.test.ts — whole-app engine zoom (spec 055 FR-006, T030).
 *
 * Mirrors theme.persistence.test.ts's mock shape: `getCurrentWebview().setZoom`
 * is the WebView2/WKWebView/WebKitGTK write path (never read back — the app
 * owns the value), persistence mirrors `setThemeChoice`/`setFontSizeChoice`
 * (localStorage boot cache + best-effort settings-DB write-through), and the
 * whole call chain must no-op outside Tauri (browser dev server, vitest,
 * Playwright mock mode) without throwing.
 */

import { act, renderHook } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';

type IpcOutcome =
  | { status: 'ok'; data: unknown }
  | { status: 'error'; error: unknown };

const isTauriMock = vi.fn<() => boolean>();
const settingsGetMock = vi.fn<(scope: string) => Promise<IpcOutcome>>();
const settingsUpdateMock =
  vi.fn<(scope: string, values: unknown) => Promise<IpcOutcome>>();
const setZoomMock = vi.fn<(factor: number) => Promise<void>>();

vi.mock('@tauri-apps/api/core', () => ({
  isTauri: () => isTauriMock(),
}));

vi.mock('@tauri-apps/api/window', () => ({
  getCurrentWindow: () => ({ setTheme: vi.fn().mockResolvedValue(undefined) }),
}));

vi.mock('@tauri-apps/api/webview', () => ({
  getCurrentWebview: () => ({
    setZoom: (factor: number) => setZoomMock(factor),
  }),
}));

vi.mock('@/bindings/index', () => ({
  commands: {
    settingsGet: (scope: string) => settingsGetMock(scope),
    settingsUpdate: (scope: string, values: unknown) =>
      settingsUpdateMock(scope, values),
  },
}));

/**
 * Wait for an async mock to have been called (mirrors theme.test.ts). Bounded by
 * time, not by a count of zero-delay ticks: a cold `await import('./theme')` on a
 * loaded CI runner can outlast 50 ticks, and a call that lands after the test
 * ends leaks into the next test's `not.toHaveBeenCalled()`.
 */
async function waitForCall(fn: ReturnType<typeof vi.fn>): Promise<void> {
  await vi.waitFor(() => expect(fn).toHaveBeenCalled(), { timeout: 5000 });
}

function resetMocks(): void {
  vi.resetModules();
  isTauriMock.mockReset();
  settingsGetMock.mockReset();
  settingsUpdateMock.mockReset();
  setZoomMock.mockReset();
  settingsUpdateMock.mockResolvedValue({ status: 'ok', data: null });
  setZoomMock.mockResolvedValue(undefined);
  localStorage.clear();
}

/**
 * Replaces `localStorage` with a counting fake, so a test can tell "wrote the
 * same value again" from "wrote nothing" (the value alone cannot).
 */
function stubStorage(): { setItem: ReturnType<typeof vi.fn> } {
  const items = new Map<string, string>();
  const setItem = vi.fn((key: string, value: string) => {
    items.set(key, value);
  });
  vi.stubGlobal('localStorage', {
    getItem: (key: string) => items.get(key) ?? null,
    setItem,
    removeItem: (key: string) => items.delete(key),
    clear: () => items.clear(),
  });
  return { setItem };
}

describe('ZOOM_STEPS', () => {
  it('is the spec-mandated 90/100/110/125/150 envelope, default 100', async () => {
    resetMocks();
    const { ZOOM_STEPS, getZoomChoice } = await import('./theme');
    expect(ZOOM_STEPS).toEqual([90, 100, 110, 125, 150]);
    expect(getZoomChoice()).toBe(100);
  });
});

describe('stepZoomIn / stepZoomOut / resetZoom', () => {
  beforeEach(resetMocks);
  afterEach(() => {
    vi.restoreAllMocks();
    vi.unstubAllGlobals();
  });

  it('steps up through the envelope and clamps at the top', async () => {
    isTauriMock.mockReturnValue(false);
    const { stepZoomIn, getZoomChoice } = await import('./theme');
    const { setItem } = stubStorage();

    stepZoomIn();
    expect(getZoomChoice()).toBe(110);
    expect(setItem).toHaveBeenLastCalledWith('pv.zoom', '110'); // a real step writes
    stepZoomIn();
    stepZoomIn();
    expect(getZoomChoice()).toBe(150);
    setItem.mockClear();
    stepZoomIn(); // already at max — no-op, no throw
    expect(getZoomChoice()).toBe(150);
    expect(setItem).not.toHaveBeenCalled(); // and no write-through either
  });

  it('steps down through the envelope and clamps at the bottom', async () => {
    isTauriMock.mockReturnValue(false);
    const { stepZoomOut, getZoomChoice } = await import('./theme');
    const { setItem } = stubStorage();

    stepZoomOut();
    expect(getZoomChoice()).toBe(90);
    expect(setItem).toHaveBeenLastCalledWith('pv.zoom', '90');
    setItem.mockClear();
    stepZoomOut(); // already at min — no-op
    expect(getZoomChoice()).toBe(90);
    expect(setItem).not.toHaveBeenCalled();
  });

  it('resetZoom returns to 100 (Ctrl+0)', async () => {
    isTauriMock.mockReturnValue(false);
    const { stepZoomIn, resetZoom, getZoomChoice } = await import('./theme');

    stepZoomIn();
    stepZoomIn();
    expect(getZoomChoice()).toBe(125);
    resetZoom();
    expect(getZoomChoice()).toBe(100);
  });

  it('resetZoom at 100 writes nothing, a real reset does', async () => {
    isTauriMock.mockReturnValue(false);
    const { stepZoomIn, resetZoom, getZoomChoice } = await import('./theme');
    const { setItem } = stubStorage();

    stepZoomIn();
    resetZoom();
    expect(setItem).toHaveBeenLastCalledWith('pv.zoom', '100'); // a real reset writes
    setItem.mockClear();
    resetZoom(); // already 100
    expect(getZoomChoice()).toBe(100);
    expect(setItem).not.toHaveBeenCalled();
  });
});

describe('setZoomChoice — write-through to the settings DB + engine zoom', () => {
  beforeEach(resetMocks);
  afterEach(() => {
    vi.restoreAllMocks();
    vi.unstubAllGlobals();
  });

  it('persists to localStorage synchronously and calls settings.update + setZoom inside Tauri', async () => {
    isTauriMock.mockReturnValue(true);
    const { setZoomChoice } = await import('./theme');

    setZoomChoice(125);

    expect(localStorage.getItem('pv.zoom')).toBe('125');
    await waitForCall(settingsUpdateMock);
    expect(settingsUpdateMock).toHaveBeenCalledWith('general', { zoom: 125 });
    await waitForCall(setZoomMock);
    expect(setZoomMock).toHaveBeenCalledWith(1.25);
  });

  it('still persists to localStorage but the engine call and settings.update no-op outside Tauri (mock mode)', async () => {
    isTauriMock.mockReturnValue(false);
    const { setZoomChoice } = await import('./theme');

    expect(() => setZoomChoice(90)).not.toThrow();
    expect(localStorage.getItem('pv.zoom')).toBe('90');

    await new Promise((resolve) => setTimeout(resolve, 10));
    expect(settingsUpdateMock).not.toHaveBeenCalled();
    expect(setZoomMock).not.toHaveBeenCalled();
  });

  it('degrades silently when setZoom rejects (WebView2 has no zoom-change event to reconcile against) — never throws', async () => {
    isTauriMock.mockReturnValue(true);
    setZoomMock.mockRejectedValue(new Error('webview unavailable'));
    const { setZoomChoice } = await import('./theme');

    expect(() => setZoomChoice(150)).not.toThrow();
    await waitForCall(setZoomMock);
    // The persisted choice survives even though the engine-side call failed.
    expect(localStorage.getItem('pv.zoom')).toBe('150');
  });
});

describe('useZoomChoice', () => {
  beforeEach(resetMocks);
  afterEach(() => {
    vi.restoreAllMocks();
    vi.unstubAllGlobals();
  });

  it('re-renders subscribers when the zoom changes', async () => {
    isTauriMock.mockReturnValue(false);
    const { useZoomChoice, setZoomChoice } = await import('./theme');

    const { result } = renderHook(() => useZoomChoice());
    expect(result.current[0]).toBe(100);
    act(() => setZoomChoice(125));
    expect(result.current[0]).toBe(125);
  });
});

describe('hydrateThemeFromSettings — reconciles zoom from the settings DB too', () => {
  beforeEach(resetMocks);
  afterEach(() => {
    vi.restoreAllMocks();
    vi.unstubAllGlobals();
  });

  it('overwrites a stale localStorage cache with the DB zoom value', async () => {
    isTauriMock.mockReturnValue(true);
    localStorage.setItem('pv.zoom', '90');
    settingsGetMock.mockResolvedValue({
      status: 'ok',
      data: { scope: 'general', values: { zoom: 125 } },
    });

    const { hydrateThemeFromSettings, getZoomChoice } = await import('./theme');
    await hydrateThemeFromSettings();

    expect(getZoomChoice()).toBe(125);
  });

  it('ignores a malformed/out-of-envelope DB zoom value and keeps the localStorage cache', async () => {
    isTauriMock.mockReturnValue(true);
    localStorage.setItem('pv.zoom', '110');
    settingsGetMock.mockResolvedValue({
      status: 'ok',
      data: { scope: 'general', values: { zoom: 999 } },
    });

    const { hydrateThemeFromSettings, getZoomChoice } = await import('./theme');
    await hydrateThemeFromSettings();

    expect(getZoomChoice()).toBe(110);
  });
});

describe('applyZoom — the app owns the write, never reads the engine back', () => {
  beforeEach(resetMocks);
  afterEach(() => {
    vi.restoreAllMocks();
    vi.unstubAllGlobals();
  });

  it('initAppearance() applies the persisted zoom at boot alongside theme/density/fontSize', async () => {
    isTauriMock.mockReturnValue(true);
    localStorage.setItem('pv.zoom', '150');
    const { initAppearance } = await import('./theme');

    initAppearance();

    await waitForCall(setZoomMock);
    expect(setZoomMock).toHaveBeenCalledWith(1.5);
  });
});
