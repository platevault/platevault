// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

/// <reference types="@testing-library/jest-dom" />
/**
 * InfoTip accessibility tests (WCAG 1.4.13 / 2.1.1), mirroring `Lock.test.tsx`.
 *
 * The two components are deliberately separate and their contracts differ; the
 * assertions here pin the half that is InfoTip's. See
 * `docs/adr/0002-lock-and-infotip-stay-separate.md`.
 */

import { render, screen } from '@testing-library/react';
import { describe, it, expect } from 'vitest';

import { InfoTip } from './InfoTip';

describe('InfoTip accessibility', () => {
  it('carries the tip text in the accessible name without opening the popup', () => {
    render(<InfoTip tip="Applies to newly scanned files only" />);

    expect(
      screen.getByRole('note', {
        name: 'More information: Applies to newly scanned files only',
      }),
    ).toBeInTheDocument();
  });

  it('is keyboard focusable so the tip is not pointer-only', () => {
    render(<InfoTip tip="Applies to newly scanned files only" />);

    const trigger = screen.getByRole('note');
    expect(trigger).toHaveAttribute('tabindex', '0');

    trigger.focus();
    expect(trigger).toHaveFocus();
  });

  it('honours a caller-supplied label prefix', () => {
    render(<InfoTip label="Help" tip="Matching runs per optical train" />);

    expect(
      screen.getByRole('note', {
        name: 'Help: Matching runs per optical train',
      }),
    ).toBeInTheDocument();
  });
});
