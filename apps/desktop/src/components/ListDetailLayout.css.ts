// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

// ListDetailLayout.tsx — two-pane and three-pane layout containers.

import { style } from '@vanilla-extract/css';
import { vars } from '@/styles/themes.css';

export const twoPane = style({
  display: 'flex',
  flex: 1,
  minHeight: 0,
  overflow: 'hidden',
});
export const twoPaneDetail = style({ flex: 1, overflowY: 'auto', minWidth: 0 });

export const threePane = style({
  display: 'flex',
  flex: 1,
  minHeight: 0,
  overflow: 'hidden',
});
export const threePaneContent = style({
  flex: 1,
  overflowY: 'auto',
  minWidth: 0,
});
export const threePaneSidebar = style({
  width: 'var(--pv-action-sidebar-width)',
  flexShrink: 0,
  overflowY: 'auto',
  borderLeft: `1px solid ${vars.border}`,
  background: vars.surface,
  padding: 'var(--pv-sp-4)',
});
