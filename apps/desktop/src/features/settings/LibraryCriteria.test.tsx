// Copyright (C) 2024-2026 Sjors Robroek
// SPDX-License-Identifier: AGPL-3.0-only

/// <reference types="@testing-library/jest-dom" />
import { render, screen, fireEvent, waitFor } from '@testing-library/react';
import { describe, it, expect, vi, beforeEach } from 'vitest';

const { load, save, reset } = vi.hoisted(() => ({
  load: vi.fn(),
  save: vi.fn(),
  reset: vi.fn(),
}));
vi.mock('@/bindings/library-index', () => ({
  commands: {
    planningLibraryCriteria: load,
    planningSaveLibraryCriteria: save,
    planningResetLibraryCriteria: reset,
  },
}));
vi.mock('@/api/ipc', () => ({ unwrap: (v: unknown) => v }));

import { LibraryCriteria } from './LibraryCriteria';

const curve = { distanceDeg: 60, widthDays: 7 };
const stored = (revision: number, minAltitudeDeg = 30) => ({
  revision,
  criteria: {
    minAltitudeDeg,
    darkness: 'astronomical',
    minDurationMinutes: 60,
    moon: {
      L: curve,
      R: curve,
      G: curve,
      B: curve,
      Ha: curve,
      SII: curve,
      OIII: curve,
    },
  },
});

beforeEach(() => {
  vi.clearAllMocks();
  load.mockResolvedValue(stored(3));
});

describe('LibraryCriteria', () => {
  it('shows the stored library criteria under literal labels', async () => {
    render(<LibraryCriteria />);
    expect(await screen.findByText('Planning criteria')).toBeInTheDocument();
    expect(screen.getByTestId('criteria-minAltitudeDeg')).toHaveValue(30);
    expect(screen.getByTestId('criteria-darkness')).toHaveValue('astronomical');
    expect(screen.getByTestId('criteria-minDurationMinutes')).toHaveValue(60);
    expect(screen.getByTestId('criteria-moon-distanceDeg-OIII')).toHaveValue(
      60,
    );
    expect(screen.getByLabelText('Minimum time (min)')).toBeInTheDocument();
  });

  it('saves an edited altitude with the revision read', async () => {
    save.mockResolvedValue(stored(4, 40));
    render(<LibraryCriteria />);
    const input = await screen.findByTestId('criteria-minAltitudeDeg');
    fireEvent.change(input, { target: { value: '40' } });
    fireEvent.blur(input);
    await waitFor(() => expect(save).toHaveBeenCalledTimes(1));
    expect(save.mock.calls[0][0].minAltitudeDeg).toBe(40);
    expect(save.mock.calls[0][1]).toBe(3);
    await waitFor(() => expect(input).toHaveValue(40));
  });

  it('saves a changed darkness and a Moon curve value', async () => {
    save.mockResolvedValue(stored(4));
    render(<LibraryCriteria />);
    fireEvent.change(await screen.findByTestId('criteria-darkness'), {
      target: { value: 'nautical' },
    });
    await waitFor(() => expect(save).toHaveBeenCalledTimes(1));
    expect(save.mock.calls[0][0].darkness).toBe('nautical');
    const w = screen.getByTestId('criteria-moon-widthDays-Ha');
    fireEvent.change(w, { target: { value: '9' } });
    fireEvent.blur(w);
    await waitFor(() => expect(save).toHaveBeenCalledTimes(2));
    expect(save.mock.calls[1][0].moon.Ha).toEqual({
      distanceDeg: 60,
      widthDays: 9,
    });
  });

  it('reloads the stored value after a refused save', async () => {
    save.mockRejectedValue({ code: 'Conflict', message: 'x' });
    load.mockResolvedValueOnce(stored(3)).mockResolvedValueOnce(stored(5, 35));
    render(<LibraryCriteria />);
    const input = await screen.findByTestId('criteria-minAltitudeDeg');
    fireEvent.change(input, { target: { value: '50' } });
    fireEvent.blur(input);
    await waitFor(() => expect(input).toHaveValue(35));
  });
});
