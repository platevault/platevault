// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

export type VerticalSide = 'top' | 'bottom';

/** Height the tooltip card needs, in CSS px, including the arrow gap. */
export const TOOLTIP_NEED_PX = 280;

/**
 * Pick the tooltip side once from the anchor's rect. Below wins when it fits;
 * otherwise above when it fits; otherwise the roomier side. Pure, so the side
 * is fixed before the first paint and never re-decided by the floater.
 */
export function pickVerticalSide(
  anchor: { top: number; bottom: number },
  viewportHeight: number,
  need: number = TOOLTIP_NEED_PX,
): VerticalSide {
  const below = viewportHeight - anchor.bottom;
  const above = anchor.top;
  if (below >= need) return 'bottom';
  if (above >= need) return 'top';
  return below >= above ? 'bottom' : 'top';
}

/**
 * Bring `el` into view, then call `done` with its rect once two consecutive
 * animation frames report the same rect. Returns a cancel function.
 */
export function settleIntoView(
  el: Element,
  done: (rect: DOMRect) => void,
): () => void {
  el.scrollIntoView({ block: 'center', inline: 'nearest' });
  let prev: DOMRect | null = null;
  let frame = requestAnimationFrame(function check() {
    const rect = el.getBoundingClientRect();
    if (
      prev &&
      prev.top === rect.top &&
      prev.left === rect.left &&
      prev.width === rect.width &&
      prev.height === rect.height
    ) {
      done(rect);
      return;
    }
    prev = rect;
    frame = requestAnimationFrame(check);
  });
  return () => cancelAnimationFrame(frame);
}
