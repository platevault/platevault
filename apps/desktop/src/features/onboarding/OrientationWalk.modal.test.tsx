// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

/**
 * The orientation walk must not start, show or navigate while a modal dialog or
 * sheet is open (astro_plan-qa82y): it stole focus from the Apply sheet and its
 * step navigation closed the sheet.
 */

import { describe, it, expect, vi, beforeEach } from 'vitest';
import { act, render, screen } from '@testing-library/react';
import { OrientationWalk } from './OrientationWalk';

const navigate = vi.fn();
vi.mock('@tanstack/react-router', () => ({ useNavigate: () => navigate }));
vi.mock('@/data/preferences', () => ({ usePreference: () => [true] }));
vi.mock('./joyrideAdapter', () => ({
  OnboardingJoyride: () => <div data-testid="tour" />,
}));
vi.mock('./store', () => ({
  useOnboardingState: () => ({ flags: { orientationDone: false } }),
  isOnboardingSuppressed: () => false,
  completeOrientation: vi.fn(),
  startOnboardingStateSync: vi.fn(async () => {}),
  consumeOrientationReplay: () => false,
  setWalkActive: vi.fn(),
}));

function addModal(): HTMLElement {
  const el = document.createElement('div');
  el.setAttribute('role', 'dialog');
  el.setAttribute('aria-modal', 'true');
  document.body.appendChild(el);
  return el;
}

beforeEach(() => {
  navigate.mockClear();
  document.body.innerHTML = '';
});

describe('OrientationWalk with a modal open', () => {
  it('does not start or navigate while a modal is already open', async () => {
    addModal();
    render(<OrientationWalk />);
    await act(async () => {});
    expect(screen.queryByTestId('tour')).toBeNull();
    expect(navigate).not.toHaveBeenCalled();
  });

  it('starts once the modal closes', async () => {
    const modal = addModal();
    render(<OrientationWalk />);
    await act(async () => {});
    await act(async () => {
      modal.remove();
    });
    expect(await screen.findByTestId('tour')).toBeTruthy();
    expect(navigate).toHaveBeenCalled();
  });

  it('holds while the real Modal is open and starts after it closes', async () => {
    // The app's Modal is a bare Base UI popup: role=dialog, no aria-modal.
    const { Modal } = await import('@/components/Modal');
    const view = render(
      <Modal open onClose={() => {}} title="Apply">
        body
      </Modal>,
    );
    await screen.findByRole('dialog');
    view.rerender(
      <>
        <Modal open onClose={() => {}} title="Apply">
          body
        </Modal>
        <OrientationWalk />
      </>,
    );
    await act(async () => {});
    expect(screen.queryByTestId('tour')).toBeNull();
    expect(navigate).not.toHaveBeenCalled();
    view.rerender(
      <>
        <Modal open={false} onClose={() => {}} title="Apply">
          body
        </Modal>
        <OrientationWalk />
      </>,
    );
    expect(await screen.findByTestId('tour')).toBeTruthy();
  });

  it('hides a running tour and stops navigating when a modal opens', async () => {
    render(<OrientationWalk />);
    expect(await screen.findByTestId('tour')).toBeTruthy();
    navigate.mockClear();
    await act(async () => {
      addModal();
    });
    expect(screen.queryByTestId('tour')).toBeNull();
    expect(navigate).not.toHaveBeenCalled();
  });
});
