// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

/**
 * The six orientation-walk stops (spec 056, T012; FR-002/FR-006).
 *
 * Five workflow stops, each spotlighting its sidebar nav item in workflow
 * order, then a final stop anchored on the sidebar Getting started section — the L1→L2 bridge
 * that introduces the checklists (FR-002). Data only; `OrientationWalk` maps
 * these onto the library-agnostic joyride adapter.
 *
 * Copy is read through Paraglide thunks so each stop re-reads the active locale
 * on render (the sidebar-label convention, spec 046 #8).
 *
 * INTER-NODE CONTRACT: the final stop's target
 * `[data-guide-anchor="onboarding.getting-started"]` MUST be present on the
 * Getting started section root built by T018 — a mismatch is silent
 * (TARGET_NOT_FOUND at runtime, no compile error).
 */

import { m } from '@/lib/i18n';

export interface OrientationStop {
  /** CSS selector for the sidebar element the stop spotlights. */
  target: string;
  /** Route to navigate to before showing the stop; absent = stay put. */
  route?: string;
  /** Localized stop title (announced + heading). */
  title: () => string;
  /** Localized one/two-sentence "this is where X happens" body. */
  body: () => string;
  /**
   * Tooltip placement. REQUIRED and never undefined: react-joyride's
   * `getFallbackPlacements` calls `placement.startsWith(...)` and the adapter
   * forwards the key verbatim, so an undefined placement throws in a render
   * loop. Every stop anchors to the `right` of a sidebar element.
   */
  placement: 'right';
}

/**
 * Selector for a sidebar nav item (`data-guide-anchor="nav.<id>"` in Sidebar).
 *
 * Each stop highlights its own nav item and puts the tooltip to its right with
 * an arrow. A whole-page (`frame-main`) target forced `center` placement: no
 * arrow, and the card sat over the page's own controls (rc.4 walk F-6).
 */
const navAnchor = (id: string) => `[data-guide-anchor="nav.${id}"]`;

export const ORIENTATION_STOPS: OrientationStop[] = [
  {
    route: '/inbox',
    target: navAnchor('inbox'),
    title: () => m.onboarding_walk_stop_inbox_title(),
    body: () => m.onboarding_walk_stop_inbox_body(),
    placement: 'right',
  },
  {
    route: '/sessions',
    target: navAnchor('sessions'),
    title: () => m.onboarding_walk_stop_sessions_title(),
    body: () => m.onboarding_walk_stop_sessions_body(),
    placement: 'right',
  },
  {
    route: '/calibration',
    target: navAnchor('calibration'),
    title: () => m.onboarding_walk_stop_calibration_title(),
    body: () => m.onboarding_walk_stop_calibration_body(),
    placement: 'right',
  },
  {
    route: '/targets',
    target: navAnchor('targets'),
    title: () => m.onboarding_walk_stop_targets_title(),
    body: () => m.onboarding_walk_stop_targets_body(),
    placement: 'right',
  },
  {
    route: '/projects',
    target: navAnchor('projects'),
    title: () => m.onboarding_walk_stop_projects_title(),
    body: () => m.onboarding_walk_stop_projects_body(),
    placement: 'right',
  },
  {
    // No route: the final stop stays on /projects and spotlights the sidebar
    // Getting started section (FR-002 bridge). See INTER-NODE CONTRACT above.
    target: '[data-guide-anchor="onboarding.getting-started"]',
    title: () => m.onboarding_walk_stop_getting_started_title(),
    body: () => m.onboarding_walk_stop_getting_started_body(),
    placement: 'right',
  },
];
