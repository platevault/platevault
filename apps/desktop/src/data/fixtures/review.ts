// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

// Static mock fixture data for the review queue — session-centric.
// Matches design V3 mock data.

import type { ReviewItem } from '@/bindings/types';

// ─── Design V3 flat fixture shape (Inbox) ───────────────────────────────────

// ─── Queue items (rich review shape, retained) ───────────────────────────────

export const reviewItems: ReviewItem[] = [
  {
    id: 'sess-7',
    kind: 'session',
    sessionId: 'sess-7',
    confidence: 'low',
    blockingReasons: [
      'observer_location needs reviewed provenance before this session can be marked confirmed. Currently inferred from FITS sitelong/sitelat headers.',
    ],
    evidence: {
      target: {
        value: 'NGC 7000',
        origin: 'reviewed',
        confidence: 'confirmed',
      },
      filter: {
        value: 'SII (Optolong 7nm)',
        origin: 'observed',
        confidence: 'high',
      },
      binning: { value: '1×1', origin: 'observed', confidence: 'high' },
      gain: { value: '100', origin: 'observed', confidence: 'high' },
      night: {
        value: '2024-12-01 (local solar noon)',
        origin: 'inferred',
        confidence: 'medium',
      },
      optical_train: {
        value: 'AT130-EDT + 2600MM',
        origin: 'reviewed',
        confidence: 'confirmed',
      },
      camera: {
        value: 'ZWO ASI2600MM Pro',
        origin: 'observed',
        confidence: 'high',
      },
      telescope: { value: 'AT130-EDT', origin: 'observed', confidence: 'high' },
      focal_length: {
        value: '910 mm',
        origin: 'reviewed',
        confidence: 'confirmed',
      },
      observer_location: {
        value: 'Truckee, CA (inferred from SITELAT/SITELONG)',
        origin: 'inferred',
        confidence: 'medium',
      },
      timezone: {
        value: 'America/Los_Angeles',
        origin: 'inferred',
        confidence: 'medium',
      },
    },
    suggestedTarget: 'NGC 7000',
    suggestedFilter: 'SII',
  },
  {
    id: 'sess-12',
    kind: 'session',
    sessionId: 'sess-12',
    confidence: 'low',
    blockingReasons: ['OBJECT keyword missing on all 22 frames'],
    evidence: {
      target: { value: '(unresolved)', origin: 'inferred', confidence: 'low' },
      filter: { value: 'Unknown', origin: 'inferred', confidence: 'low' },
      night: { value: '2024-12-08', origin: 'observed', confidence: 'high' },
      frame_count: { value: '22', origin: 'observed', confidence: 'high' },
    },
    suggestedTarget: undefined,
    suggestedFilter: undefined,
  },
  {
    id: 'sess-14',
    kind: 'session',
    sessionId: 'sess-14',
    confidence: 'medium',
    blockingReasons: ['new night — confirm equipment train'],
    evidence: {
      target: {
        value: 'NGC 7000',
        origin: 'reviewed',
        confidence: 'confirmed',
      },
      filter: { value: 'Ha', origin: 'observed', confidence: 'high' },
      night: { value: '2024-12-15', origin: 'observed', confidence: 'high' },
    },
    suggestedTarget: 'NGC 7000',
    suggestedFilter: 'Ha',
  },
  {
    id: 'sess-15',
    kind: 'session',
    sessionId: 'sess-15',
    confidence: 'medium',
    blockingReasons: ['new night — confirm equipment train'],
    evidence: {
      target: {
        value: 'NGC 7000',
        origin: 'reviewed',
        confidence: 'confirmed',
      },
      filter: { value: 'OIII', origin: 'observed', confidence: 'high' },
      night: { value: '2024-12-15', origin: 'observed', confidence: 'high' },
    },
    suggestedTarget: 'NGC 7000',
    suggestedFilter: 'OIII',
  },
  {
    id: 'cal-22',
    kind: 'session',
    sessionId: 'cal-22',
    confidence: 'medium',
    blockingReasons: ['temperature drift across frames'],
    evidence: {
      target: {
        value: 'Calibration: Flats Ha',
        origin: 'observed',
        confidence: 'high',
      },
      night: { value: '2024-12-14', origin: 'observed', confidence: 'high' },
    },
    suggestedTarget: 'Calibration: Flats Ha',
    suggestedFilter: 'Ha',
  },
  {
    id: 'sess-31',
    kind: 'session',
    sessionId: 'sess-31',
    confidence: 'medium',
    blockingReasons: ['session spans two nights — split?'],
    evidence: {
      target: { value: 'M42', origin: 'reviewed', confidence: 'confirmed' },
      filter: { value: 'Ha', origin: 'observed', confidence: 'high' },
      night: { value: '2024-12-10', origin: 'observed', confidence: 'high' },
    },
    suggestedTarget: 'M42',
    suggestedFilter: 'Ha',
  },
];

// ─── Detail data for the focused session (sess-7) ───────────────────────────

// ─── Queue progress ─────────────────────────────────────────────────────────
