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

  it('keeps the error and drafts after a refused reset', async () => {
    reset.mockRejectedValue({ code: 'Conflict', message: 'stale revision' });
    load.mockResolvedValueOnce(stored(3)).mockResolvedValueOnce(stored(5));
    render(<LibraryCriteria />);
    const input = await screen.findByTestId('criteria-minDurationMinutes');
    fireEvent.change(input, { target: { value: '75' } });
    fireEvent.click(screen.getByTestId('restore-defaults-btn'));
    expect(await screen.findByRole('alert')).toBeInTheDocument();
    expect(input).toHaveValue(75);
    expect(screen.getByTestId('restore-defaults-btn')).not.toHaveTextContent(
      /restored/i,
    );
  });

  it('applies a successful reset with the returned seed and clears drafts', async () => {
    reset.mockResolvedValue(stored(6, 20));
    render(<LibraryCriteria />);
    const input = await screen.findByTestId('criteria-minAltitudeDeg');
    fireEvent.change(input, { target: { value: '55' } });
    fireEvent.click(screen.getByTestId('restore-defaults-btn'));
    await waitFor(() => expect(input).toHaveValue(20));
    expect(reset).toHaveBeenCalledWith(3);
  });

  it('keeps typing made after a slow restore started', async () => {
    let release: (v: unknown) => void = () => {};
    reset.mockImplementationOnce(() => new Promise((r) => (release = r)));
    render(<LibraryCriteria />);
    const input = await screen.findByTestId('criteria-minAltitudeDeg');
    fireEvent.change(input, { target: { value: '55' } });
    fireEvent.click(screen.getByTestId('restore-defaults-btn'));
    await waitFor(() => expect(reset).toHaveBeenCalledTimes(1));
    fireEvent.change(input, { target: { value: '45' } });
    release(stored(6, 20));
    await new Promise((r) => setTimeout(r, 20));
    expect(input).toHaveValue(45);
  });

  it('serializes two quick edits against the returned revision', async () => {
    let release: (v: unknown) => void = () => {};
    save
      .mockImplementationOnce(() => new Promise((r) => (release = r)))
      .mockResolvedValueOnce(stored(5, 40));
    render(<LibraryCriteria />);
    const alt = await screen.findByTestId('criteria-minAltitudeDeg');
    fireEvent.change(alt, { target: { value: '40' } });
    fireEvent.blur(alt);
    fireEvent.change(screen.getByTestId('criteria-darkness'), {
      target: { value: 'nautical' },
    });
    await waitFor(() => expect(save).toHaveBeenCalledTimes(1));
    expect(save).toHaveBeenCalledTimes(1);
    release(stored(4, 40));
    await waitFor(() => expect(save).toHaveBeenCalledTimes(2));
    expect(save.mock.calls[1][1]).toBe(4);
    expect(save.mock.calls[1][0].minAltitudeDeg).toBe(40);
    expect(save.mock.calls[1][0].darkness).toBe('nautical');
  });

  it('does not save on blur without a change and keeps 89.5', async () => {
    load.mockResolvedValue(stored(3, 89.5));
    render(<LibraryCriteria />);
    const input = await screen.findByTestId('criteria-minAltitudeDeg');
    fireEvent.focus(input);
    fireEvent.blur(input);
    await new Promise((r) => setTimeout(r, 20));
    expect(save).not.toHaveBeenCalled();
    expect(input).toHaveValue(89.5);
  });

  it('keeps newer typing when an earlier save returns late', async () => {
    let release: (v: unknown) => void = () => {};
    save.mockImplementationOnce(() => new Promise((r) => (release = r)));
    render(<LibraryCriteria />);
    const input = await screen.findByTestId('criteria-minAltitudeDeg');
    fireEvent.change(input, { target: { value: '40' } });
    fireEvent.keyDown(input, { key: 'Enter' });
    await waitFor(() => expect(save).toHaveBeenCalledTimes(1));
    fireEvent.change(input, { target: { value: '45' } });
    release(stored(4, 40));
    await new Promise((r) => setTimeout(r, 20));
    expect(input).toHaveValue(45);
  });

  it.each([
    ['criteria-minAltitudeDeg', '90', 89.99],
    ['criteria-minDurationMinutes', '75', 75],
    ['criteria-moon-widthDays-Ha', '99', 30],
  ])(
    'keeps %s retyped to the submitted text while its save waits',
    async (testId, text, savedValue) => {
      let release: (v: unknown) => void = () => {};
      save.mockImplementationOnce(() => new Promise((r) => (release = r)));
      render(<LibraryCriteria />);
      const input = await screen.findByTestId(testId);
      fireEvent.change(input, { target: { value: text } });
      fireEvent.keyDown(input, { key: 'Enter' });
      await waitFor(() => expect(save).toHaveBeenCalledTimes(1));
      fireEvent.change(input, { target: { value: text.slice(0, 1) } });
      fireEvent.change(input, { target: { value: text } });
      const s = stored(4);
      s.criteria.minAltitudeDeg = testId.endsWith('AltitudeDeg')
        ? savedValue
        : 30;
      release(s);
      await new Promise((r) => setTimeout(r, 20));
      expect(input).toHaveValue(Number(text));
    },
  );

  it.each(['criteria-minAltitudeDeg', 'criteria-moon-distanceDeg-OIII'])(
    'keeps %s retyped to its old text while a restore waits',
    async (testId) => {
      let releaseSave: (v: unknown) => void = () => {};
      let releaseReset: (v: unknown) => void = () => {};
      save.mockImplementationOnce(() => new Promise((r) => (releaseSave = r)));
      reset.mockImplementationOnce(
        () => new Promise((r) => (releaseReset = r)),
      );
      render(<LibraryCriteria />);
      const input = await screen.findByTestId(testId);
      fireEvent.change(input, { target: { value: '55' } });
      fireEvent.blur(input);
      await waitFor(() => expect(save).toHaveBeenCalledTimes(1));
      fireEvent.click(screen.getByTestId('restore-defaults-btn'));
      releaseSave(stored(4, 55));
      await waitFor(() => expect(reset).toHaveBeenCalledTimes(1));
      fireEvent.change(input, { target: { value: '5' } });
      fireEvent.change(input, { target: { value: '55' } });
      releaseReset(stored(6, 20));
      await new Promise((r) => setTimeout(r, 20));
      expect(input).toHaveValue(55);
    },
  );

  it.each([false, true])(
    'keeps 89.995 exactly (edited: %s)',
    async (edited) => {
      load.mockResolvedValue(stored(3, edited ? 30 : 89.995));
      save.mockResolvedValue(stored(4, 89.995));
      render(<LibraryCriteria />);
      const input = await screen.findByTestId('criteria-minAltitudeDeg');
      if (edited) fireEvent.change(input, { target: { value: '89.995' } });
      else fireEvent.focus(input);
      fireEvent.blur(input);
      await new Promise((r) => setTimeout(r, 20));
      if (edited) expect(save.mock.calls[0][0].minAltitudeDeg).toBe(89.995);
      else expect(save).not.toHaveBeenCalled();
      expect(input).toHaveValue(89.995);
    },
  );
});
