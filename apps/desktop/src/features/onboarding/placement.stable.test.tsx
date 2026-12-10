// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

import { describe, it, expect, vi, beforeEach } from 'vitest';
import { render } from '@testing-library/react';
import type { Step } from 'react-joyride';

// Every Joyride render's steps, in order: the floater reads these, so a side
// that never changes here cannot flip.
const renders: Step[][] = [];
vi.mock('react-joyride', () => ({
  Joyride: ({ steps }: { steps: Step[] }) => {
    renders.push(steps);
    return null;
  },
}));

import { OnboardingJoyride, type OnboardingStep } from './joyrideAdapter';

const steps: OnboardingStep[] = [
  { target: '#a', title: 'a', content: 'a', placement: 'center' },
  { target: '#b', title: 'b', content: 'b', placement: 'right' },
  { target: '#c', title: 'c', content: 'c', placement: 'bottom' },
];

beforeEach(() => {
  renders.length = 0;
});

describe('joyride adapter placement', () => {
  it('pins every step: flipping is off and placement is never auto', () => {
    const { rerender } = render(
      <OnboardingJoyride steps={steps} stepIndex={0} />,
    );
    rerender(<OnboardingJoyride steps={steps} stepIndex={1} />);
    rerender(<OnboardingJoyride steps={steps} stepIndex={2} />);
    expect(renders).toHaveLength(3);
    for (const r of renders) {
      expect(r.map((s) => s.placement)).toEqual(['center', 'right', 'bottom']);
      for (const s of r) {
        expect(s.floatingOptions?.flipOptions).toBe(false);
        expect(s.placement).not.toBe('auto');
      }
    }
  });
});
