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
