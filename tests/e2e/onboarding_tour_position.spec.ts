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

type Frame = { x: number; y: number; title: string };

async function record(page: Page): Promise<void> {
  await page.addInitScript(() => {
    const frames: { x: number; y: number; title: string }[] = [];
    (window as unknown as { __frames: typeof frames }).__frames = frames;
    const tick = () => {
      const el = document.querySelector('.react-joyride__floater');
      if (el) {
        const r = el.getBoundingClientRect();
        frames.push({
          x: Math.round(r.left),
          y: Math.round(r.top),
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

const SETTLED_FRAMES = 30;

// Reads the sample without draining it, so `frames` still returns every frame.
const hasHeldPosition = (page: Page, count: number) =>
  page.evaluate((n) => {
    const all = (window as unknown as { __frames: Frame[] }).__frames;
    const tail = all.slice(-n);
    const end = tail[tail.length - 1];
    return (
      tail.length === n &&
      tail.every((f) => f.x === end.x && f.y === end.y && f.title === end.title)
    );
  }, count);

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
    // The popover has settled once it has held one position for 30 frames.
    // Every frame since it mounted is still in the sample, so a jump on the
    // way to that position (the bug this guards) fails the check below.
    await expect.poll(() => hasHeldPosition(page, SETTLED_FRAMES)).toBe(true);
    expectOnePositionPerStep(await frames(page));
  });
});
