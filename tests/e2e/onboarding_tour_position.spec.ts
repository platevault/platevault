// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

/**
 * Tour popover position, sampled on every animation frame (bead
 * astro_plan-oittk). Once the floater is in the DOM it must sit where it ends
 * up: any other frame position counts, even at opacity 0, because when the
 * fade-in starts relative to the position commit differs between engines.
 */

import {
  test,
  expect,
  landOnMockRoute,
  openChecklist,
  seedPopulatedInventory,
} from './support/harness';
import type { Page } from '@playwright/test';

type Frame = { x: number; y: number; title: string; t: number };

async function record(page: Page): Promise<void> {
  await page.addInitScript(() => {
    const frames: { x: number; y: number; title: string; t: number }[] = [];
    (window as unknown as { __frames: typeof frames }).__frames = frames;
    const tick = () => {
      const el = document.querySelector('.react-joyride__floater');
      if (el) {
        const r = el.getBoundingClientRect();
        frames.push({
          x: Math.round(r.left),
          y: Math.round(r.top),
          t: performance.now(),
          title:
            el.querySelector('[data-testid="onboarding-tooltip-title"]')
              ?.textContent ?? '',
        });
      }
      requestAnimationFrame(tick);
    };
    requestAnimationFrame(tick);
  });
}

const frames = (page: Page) =>
  page.evaluate(() =>
    (window as unknown as { __frames: Frame[] }).__frames.splice(0),
  );

// How long the floater is watched after it first mounts: the span the former
// fixed 1.5 s sleep covered. Measured on frame timestamps, not frame counts,
// so a stalled runner cannot end the watch early.
const WATCH_MS = 1500;

// Reads the sample without draining it, so `frames` still returns every frame.
const watchedFor = (page: Page, ms: number) =>
  page.evaluate((span) => {
    const all = (window as unknown as { __frames: Frame[] }).__frames;
    return all.length > 0 && all[all.length - 1].t - all[0].t >= span;
  }, ms);

function expectOnePositionPerStep(all: Frame[]): void {
  expect(all.length).toBeGreaterThan(0);
  const last = new Map<string, Frame>();
  for (const f of all) last.set(f.title, f);
  const off = all.filter((f) => {
    const end = last.get(f.title) as Frame;
    return f.x !== end.x || f.y !== end.y;
  });
  expect(off).toEqual([]);
}

test.describe('tour popover never moves once mounted', () => {
  test.beforeEach(async ({ page }) => {
    await page.setViewportSize({ width: 1024, height: 700 });
  });

  test('find spotlight on a target below the fold, from another route', async ({
    page,
  }) => {
    seedPopulatedInventory(page);
    await record(page);
    await landOnMockRoute(page, '/#/');
    await openChecklist(page);
    await frames(page);
    await page
      .locator('[data-item-id="sessions.add_note"]')
      .getByRole('button', { name: /Show me where/ })
      .click();
    await expect(
      page.locator('[data-testid="onboarding-tooltip"]'),
    ).toBeVisible();
    // Keep sampling until frames span WATCH_MS from the first mounted frame,
    // then require every frame to sit at the final position: a jump at any
    // point inside that window (the bug this guards) fails the check below.
    await expect.poll(() => watchedFor(page, WATCH_MS)).toBe(true);
    expectOnePositionPerStep(await frames(page));
  });
});
