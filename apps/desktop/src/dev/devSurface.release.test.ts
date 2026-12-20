// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

/**
 * T072 — Release build has NO reachable developer route or commands (FR-031, SC-009).
 *
 * Verifies that when VITE_DEV_TOOLS is not "true":
 * 1. The dev routes are never added to the route tree.
 * 2. Clearing the invoke override stops routing commands through it.
 *
 * The `wrap(…, false)` identity case lives in `recorder.test.ts`, and the
 * release bundle is checked by `scripts/check-dev-surface-absent.sh`.
 *
 * This is a static/unit check — the build-time constant is what matters for
 * tree-shaking. We verify the runtime guard here.
 */

import { describe, it, expect, vi } from 'vitest';

describe('T072: release build dev surface gate', () => {
  it('setInvokeOverride(null) stops routing generated commands through the override', async () => {
    const { setInvokeOverride } = await import('@/api/ipc');
    const { commands } = await import('@/bindings');
    const seen: string[] = [];
    const overrideCall = vi.fn((cmd: string) => {
      seen.push(cmd);
      return Promise.resolve([]);
    });

    // While an override is installed, a generated command dispatches through it
    // — the bindings route via the IPC switcher, not @tauri-apps/api/core.
    setInvokeOverride(overrideCall);
    await commands.sessionsList(null, null);
    expect(seen).toContain('sessions_list');

    // Clearing it (release-build state) must stop dispatching through the
    // override. There's no real Tauri runtime in jsdom, so the real invoke
    // rejects here — the assertion is that it did NOT go through the override.
    setInvokeOverride(null);
    overrideCall.mockClear();
    await commands.sessionsList(null, null).catch(() => {});
    expect(overrideCall).not.toHaveBeenCalled();
  });

  it('dev route is not registered in the real router when DEV_TOOLS_ENABLED=false', async () => {
    // VITE_DEV_TOOLS is "false" in tests (default vite.config.ts), so
    // router.tsx's DEV_TOOLS_ENABLED gate evaluates false and devContractsRoute
    // is never added to routeTree — verified here against the actual built
    // `router` export, not just the env var the gate reads.
    expect(import.meta.env.VITE_DEV_TOOLS).not.toBe('true');
    const { router } = await import('@/app/router');
    // The dev routes hang off the `shell` parent route, so their ids carry
    // the `/shell` prefix (router.tsx:42, :228-246).
    const ids = Object.keys(router.routesById);
    expect(ids).not.toContain('/shell/dev/contracts');
    expect(ids).not.toContain('/shell/dev/settings');
    expect(ids.filter((id) => id.includes('/dev/'))).toEqual([]);
  });
});
